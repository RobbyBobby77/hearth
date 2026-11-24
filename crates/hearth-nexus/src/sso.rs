use crate::error::NexusError;
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;
use uuid::Uuid;

/// Production Nexus single-sign-on socket.
pub const NEXUS_SSO_URL: &str = "wss://sso.nexusmods.com";

const MAX_ATTEMPTS: u32 = 4;
const PING_EVERY: Duration = Duration::from_secs(30);

/// Sign in through Nexus SSO and return the API key.
///
/// Opens `wss://sso.nexusmods.com`, sends
/// `{"id":"<uuid>","token":null,"protocol":2}`, then calls `open_url` with
/// `https://www.nexusmods.com/sso?id=<uuid>&application=<slug>`. The returned
/// string is `data.api_key` from the websocket.
///
/// `open_url` runs on the calling task and should hand the page to a browser.
/// The future waits until the user approves the login or the socket fails.
/// A dropped connection after `connection_token` is retried with that token;
/// the browser page is not opened again.
///
/// The closure must be `Send` so the future can run on a tokio worker.
pub async fn login<F>(app_slug: &str, open_url: F) -> Result<String, NexusError>
where
    F: Fn(&str) + Send,
{
    login_at(NEXUS_SSO_URL, app_slug, open_url).await
}

/// [`login`] against an explicit websocket URL.
///
/// The browser page is still the production Nexus SSO URL. Tests pass a local
/// `ws://127.0.0.1` server here.
pub async fn login_at<F>(ws_url: &str, app_slug: &str, open_url: F) -> Result<String, NexusError>
where
    F: Fn(&str) + Send,
{
    if app_slug.is_empty() {
        return Err(NexusError::Sso("application slug is empty".into()));
    }
    let id = Uuid::new_v4().to_string();
    let page = sso_browser_url(&id, app_slug);
    let mut token: Option<String> = None;
    let mut opened = false;

    for attempt in 1..=MAX_ATTEMPTS {
        let resume = token.clone();
        match run_session(
            ws_url,
            &id,
            resume.as_deref(),
            &page,
            &open_url,
            &mut opened,
            &mut token,
        )
        .await
        {
            Ok(key) => return Ok(key),
            Err(SessionEnd::Retry) if attempt < MAX_ATTEMPTS && token.is_some() => {
                tracing::debug!(attempt, "nexus sso connection dropped; reconnecting");
            }
            Err(SessionEnd::Retry) => {
                return Err(NexusError::Sso(
                    "sign-in connection closed before an API key arrived".into(),
                ));
            }
            Err(SessionEnd::Fatal(err)) => return Err(err),
        }
    }
    Err(NexusError::Sso(
        "sign-in connection closed before an API key arrived".into(),
    ))
}

/// `https://www.nexusmods.com/sso?id=<uuid>&application=<slug>`.
pub fn sso_browser_url(id: &str, app_slug: &str) -> String {
    format!(
        "https://www.nexusmods.com/sso?id={}&application={}",
        urlencoding::encode(id),
        urlencoding::encode(app_slug)
    )
}

enum SessionEnd {
    Retry,
    Fatal(NexusError),
}

async fn run_session<F>(
    ws_url: &str,
    id: &str,
    token: Option<&str>,
    page: &str,
    open_url: &F,
    opened: &mut bool,
    token_slot: &mut Option<String>,
) -> Result<String, SessionEnd>
where
    F: Fn(&str),
{
    let (socket, _response) = tokio_tungstenite::connect_async(ws_url)
        .await
        .map_err(|err| SessionEnd::Fatal(NexusError::Sso(format!("connect {ws_url}: {err}"))))?;
    let (mut write, mut read) = socket.split();
    let hello = serde_json::json!({
        "id": id,
        "token": token,
        "protocol": 2,
    })
    .to_string();
    write
        .send(Message::Text(hello.into()))
        .await
        .map_err(|err| SessionEnd::Fatal(NexusError::Sso(format!("send: {err}"))))?;

    if !*opened && token.is_none() {
        open_url(page);
        *opened = true;
    }

    let mut ping = tokio::time::interval(PING_EVERY);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    ping.tick().await;

    loop {
        tokio::select! {
            incoming = read.next() => {
                match incoming {
                    None => return close_result(token_slot),
                    Some(Err(err)) => {
                        if token_slot.is_some() {
                            return Err(SessionEnd::Retry);
                        }
                        return Err(SessionEnd::Fatal(NexusError::Sso(err.to_string())));
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        write.send(Message::Pong(payload)).await.map_err(|err| {
                            SessionEnd::Fatal(NexusError::Sso(format!("pong: {err}")))
                        })?;
                    }
                    Some(Ok(Message::Pong(_) | Message::Frame(_))) => {}
                    Some(Ok(Message::Close(_))) => return close_result(token_slot),
                    Some(Ok(Message::Text(text))) => {
                        if let Some(key) = handle_text(text.as_str(), token_slot)? {
                            let _ = write.send(Message::Close(None)).await;
                            return Ok(key);
                        }
                    }
                    Some(Ok(Message::Binary(bytes))) => {
                        let text = std::str::from_utf8(&bytes).map_err(|_| {
                            SessionEnd::Fatal(NexusError::Sso(
                                "binary sign-in message is not utf-8".into(),
                            ))
                        })?;
                        if let Some(key) = handle_text(text, token_slot)? {
                            let _ = write.send(Message::Close(None)).await;
                            return Ok(key);
                        }
                    }
                }
            }
            _ = ping.tick() => {
                write.send(Message::Ping(Vec::<u8>::new().into())).await.map_err(|err| {
                    SessionEnd::Fatal(NexusError::Sso(format!("ping: {err}")))
                })?;
            }
        }
    }
}

fn close_result(token_slot: &Option<String>) -> Result<String, SessionEnd> {
    if token_slot.is_some() {
        Err(SessionEnd::Retry)
    } else {
        Err(SessionEnd::Fatal(NexusError::Sso(
            "sign-in connection closed before an API key arrived".into(),
        )))
    }
}

#[derive(Debug, Deserialize)]
struct SsoEnvelope {
    #[serde(default)]
    success: bool,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    data: Option<SsoData>,
}

#[derive(Debug, Deserialize)]
struct SsoData {
    #[serde(default)]
    connection_token: Option<String>,
    #[serde(default)]
    api_key: Option<String>,
}

/// Returns the API key when this message carries one.
fn handle_text(text: &str, token_slot: &mut Option<String>) -> Result<Option<String>, SessionEnd> {
    let envelope: SsoEnvelope = serde_json::from_str(text).map_err(|err| {
        SessionEnd::Fatal(NexusError::Sso(format!(
            "could not parse sign-in message: {err}"
        )))
    })?;
    if !envelope.success {
        let detail = envelope
            .error
            .unwrap_or_else(|| "the site rejected sign-in".into());
        return Err(SessionEnd::Fatal(NexusError::Sso(detail)));
    }
    if let Some(data) = envelope.data {
        if let Some(token) = data.connection_token.filter(|t| !t.is_empty()) {
            *token_slot = Some(token);
        }
        if let Some(key) = data.api_key.filter(|k| !k.is_empty()) {
            return Ok(Some(key));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn browser_url_matches_the_sso_page() {
        assert_eq!(
            sso_browser_url("6f1b7c3e-1a2b-4c3d-9e8f-001122334455", "hearth"),
            "https://www.nexusmods.com/sso?id=6f1b7c3e-1a2b-4c3d-9e8f-001122334455&application=hearth"
        );
    }

    #[test]
    fn browser_url_encodes_the_slug() {
        assert!(sso_browser_url("id", "my app").contains("application=my%20app"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn login_reads_the_connection_token_then_the_api_key() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let hello = next_text(&mut socket).await;
            let value: serde_json::Value = serde_json::from_str(&hello).unwrap();
            assert!(value["token"].is_null(), "{hello}");
            assert_eq!(value["protocol"], 2);
            let id = value["id"].as_str().unwrap().to_owned();
            send_json(
                &mut socket,
                &serde_json::json!({"success": true, "data": {"connection_token": "conn-tok"}}),
            )
            .await;
            send_json(
                &mut socket,
                &serde_json::json!({"success": true, "data": {"api_key": "the-api-key"}}),
            )
            .await;
            id
        });

        let opened = Arc::new(std::sync::Mutex::new(None));
        let opened_cb = Arc::clone(&opened);
        let key = tokio::time::timeout(
            Duration::from_secs(5),
            login_at(&format!("ws://{addr}"), "hearth", move |url| {
                *opened_cb.lock().unwrap() = Some(url.to_owned());
            }),
        )
        .await
        .expect("sso timed out")
        .unwrap();
        let sent_id = server.await.unwrap();
        assert_eq!(key, "the-api-key");
        let url = opened.lock().unwrap().clone().unwrap();
        assert_eq!(url, sso_browser_url(&sent_id, "hearth"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconnects_with_the_connection_token_without_reopening_the_page() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (first, _) = listener.accept().await.unwrap();
            let mut first = tokio_tungstenite::accept_async(first).await.unwrap();
            let hello: serde_json::Value =
                serde_json::from_str(&next_text(&mut first).await).unwrap();
            assert!(hello["token"].is_null());
            let id = hello["id"].as_str().unwrap().to_owned();
            send_json(
                &mut first,
                &serde_json::json!({"success": true, "data": {"connection_token": "again"}}),
            )
            .await;
            let _ = first.send(Message::Close(None)).await;

            let (second, _) = listener.accept().await.unwrap();
            let mut second = tokio_tungstenite::accept_async(second).await.unwrap();
            let hello: serde_json::Value =
                serde_json::from_str(&next_text(&mut second).await).unwrap();
            assert_eq!(hello["id"], id);
            assert_eq!(hello["token"], "again");
            assert_eq!(hello["protocol"], 2);
            send_json(
                &mut second,
                &serde_json::json!({"success": true, "data": {"api_key": "key-2"}}),
            )
            .await;
        });

        let opens = Arc::new(AtomicUsize::new(0));
        let opens_cb = Arc::clone(&opens);
        let key = tokio::time::timeout(
            Duration::from_secs(5),
            login_at(&format!("ws://{addr}"), "hearth", move |_| {
                opens_cb.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .await
        .expect("sso timed out")
        .unwrap();
        server.await.unwrap();
        assert_eq!(key, "key-2");
        assert_eq!(opens.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn site_error_is_returned() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _ = next_text(&mut socket).await;
            send_json(
                &mut socket,
                &serde_json::json!({"success": false, "error": "denied by user"}),
            )
            .await;
        });

        let err = login_at(&format!("ws://{addr}"), "hearth", |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("denied by user"), "{err}");
    }

    async fn next_text<S>(socket: &mut S) -> String
    where
        S: StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin,
    {
        loop {
            match socket.next().await.unwrap().unwrap() {
                Message::Text(text) => return text.to_string(),
                Message::Ping(_) | Message::Pong(_) => {}
                other => panic!("unexpected message {other:?}"),
            }
        }
    }

    async fn send_json<S>(socket: &mut S, value: &serde_json::Value)
    where
        S: SinkExt<Message> + Unpin,
        <S as futures_util::Sink<Message>>::Error: std::fmt::Debug,
    {
        socket
            .send(Message::Text(value.to_string().into()))
            .await
            .unwrap();
    }
}
