//! The user's key or token must only ever reach the Nexus API it was meant
//! for, and signing out must stop the session for good.

use crate::oauth::{OAuthTokens, unix_now};
use crate::{NexusClient, NexusError};
use serde_json::json;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn key_client(api: &MockServer) -> NexusClient {
    NexusClient::with_base_url("secret-key".into(), "Hearth", "1", &format!("{}/v1", api.uri())).unwrap()
}

fn oauth_client(api: &MockServer, issuer: &MockServer, expires_in: i64) -> NexusClient {
    NexusClient::with_oauth_base(
        OAuthTokens {
            access_token: "access-old".into(),
            refresh_token: "refresh-old".into(),
            expires_at: unix_now() + expires_in,
        },
        "hearth-test",
        "Hearth",
        "1",
        &format!("{}/v1", api.uri()),
        &issuer.uri(),
    )
    .unwrap()
}

fn user() -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(json!({
        "user_id": 1, "name": "Tester", "is_premium": false, "profile_url": ""
    }))
}

#[tokio::test]
async fn collection_links_off_the_api_are_refused_before_anything_is_sent() {
    let api = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET")).respond_with(ResponseTemplate::new(200)).expect(0).mount(&elsewhere).await;

    let err = key_client(&api)
        .collection_download_links(&format!("{}/v1/collections/x/download", elsewhere.uri()))
        .await
        .unwrap_err();
    assert!(matches!(err, NexusError::Invalid(_)), "{err:?}");
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn an_absolute_collection_link_on_the_api_still_works() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/collections/rev/download"))
        .and(header("apikey", "secret-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "download_links": [{ "URI": "https://cdn.example/c.7z", "name": "CDN", "short_name": "CDN" }]
        })))
        .expect(1)
        .mount(&api)
        .await;
    let links = key_client(&api)
        .collection_download_links(&format!("{}/v1/collections/rev/download", api.uri()))
        .await
        .unwrap();
    assert_eq!(links.len(), 1);
}

#[tokio::test]
async fn a_redirect_to_another_host_is_not_followed() {
    let api = MockServer::start().await;
    let elsewhere = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(
            ResponseTemplate::new(302)
                .insert_header("location", format!("{}/steal", elsewhere.uri()).as_str()),
        )
        .mount(&api)
        .await;
    Mock::given(method("GET")).respond_with(user()).expect(0).mount(&elsewhere).await;

    assert!(key_client(&api).validate().await.is_err());
    assert!(
        elsewhere.received_requests().await.unwrap().is_empty(),
        "the API key must not follow a cross-host redirect"
    );

    // The same holds for an OAuth bearer token.
    let issuer = MockServer::start().await;
    assert!(oauth_client(&api, &issuer, 3600).validate().await.is_err());
    assert!(elsewhere.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn a_redirect_within_the_api_is_followed_with_the_key() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(ResponseTemplate::new(301).insert_header("location", "/v1/users/validate2.json"))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate2.json"))
        .and(header("apikey", "secret-key"))
        .respond_with(user())
        .expect(1)
        .mount(&api)
        .await;
    assert_eq!(key_client(&api).validate().await.unwrap().name, "Tester");
}

#[tokio::test]
async fn the_api_key_is_sent_on_ordinary_requests_and_only_as_apikey() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(user())
        .mount(&api)
        .await;
    key_client(&api).validate().await.unwrap();
    let request = &api.received_requests().await.unwrap()[0];
    assert_eq!(request.headers.get("apikey").unwrap(), "secret-key");
    assert!(request.headers.get("authorization").is_none());
}

#[tokio::test]
async fn signing_out_waits_for_a_running_refresh_and_stops_the_session() {
    let api = MockServer::start().await;
    let issuer = MockServer::start().await;
    // A slow refresh, so sign-out arrives while it is under way.
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({
                    "access_token": "access-new",
                    "refresh_token": "refresh-new",
                    "expires_in": 3600,
                    "token_type": "Bearer"
                }))
                .set_delay(Duration::from_millis(400)),
        )
        .mount(&issuer)
        .await;
    let client = oauth_client(&api, &issuer, 30);
    let saved = Arc::new(AtomicUsize::new(0));
    let counter = saved.clone();
    client.set_token_sink(move |_| {
        counter.fetch_add(1, Ordering::SeqCst);
    });

    let refreshing = {
        let client = client.clone();
        tokio::spawn(async move { client.refresh_oauth_if_needed().await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    let ended = client.end_session().await.expect("tokens to revoke");

    // The refresh finished (and saved) before sign-out returned, so the
    // caller's credential deletion comes after it, never before.
    assert_eq!(saved.load(Ordering::SeqCst), 1);
    assert_eq!(ended.refresh_token, "refresh-new");
    assert!(refreshing.await.unwrap().unwrap());

    // Nothing uses or stores the session afterwards, and the error is not
    // the "log in again" signal.
    assert_eq!(client.validate().await.unwrap_err(), NexusError::SignedOut);
    assert_eq!(client.refresh_oauth_if_needed().await.unwrap_err(), NexusError::SignedOut);
    assert!(client.oauth_tokens().await.is_none());
    assert_eq!(saved.load(Ordering::SeqCst), 1);
    assert!(api.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn signed_out_tokens_can_still_be_revoked() {
    let api = MockServer::start().await;
    let issuer = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/oauth/revoke"))
        .respond_with(ResponseTemplate::new(200))
        .expect(1)
        .mount(&issuer)
        .await;
    let client = oauth_client(&api, &issuer, 3600);
    let tokens = client.end_session().await.unwrap();
    client.revoke_oauth_tokens(&tokens).await.unwrap();
    let body = String::from_utf8(issuer.received_requests().await.unwrap()[0].body.clone()).unwrap();
    assert!(body.contains("refresh-old"), "{body}");
}

#[tokio::test]
async fn signing_out_an_api_key_stops_every_copy() {
    let api = MockServer::start().await;
    Mock::given(method("GET")).and(path("/v1/users/validate.json")).respond_with(user()).mount(&api).await;
    let client = key_client(&api);
    let background_copy = client.clone();
    assert!(client.end_session().await.is_none());
    assert!(background_copy.is_signed_out());
    assert_eq!(background_copy.validate().await.unwrap_err(), NexusError::SignedOut);
    assert!(api.received_requests().await.unwrap().is_empty(), "no request after sign-out");
}

#[tokio::test]
async fn an_answer_that_arrives_after_sign_out_is_discarded() {
    let api = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .respond_with(user().set_delay(Duration::from_millis(400)))
        .mount(&api)
        .await;
    let client = key_client(&api);
    let pending = {
        let client = client.clone();
        tokio::spawn(async move { client.validate().await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    client.end_session().await;
    // The request reached the server, but its answer must not change anything.
    assert_eq!(pending.await.unwrap().unwrap_err(), NexusError::SignedOut);
}

#[tokio::test]
async fn a_late_second_401_from_a_signed_out_login_is_not_an_expiry() {
    let api = MockServer::start().await;
    let issuer = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .and(header("authorization", "Bearer access-old"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&api)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1/users/validate.json"))
        .and(header("authorization", "Bearer access-new"))
        .respond_with(ResponseTemplate::new(401).set_delay(Duration::from_millis(400)))
        .mount(&api)
        .await;
    Mock::given(method("POST"))
        .and(path("/oauth/token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": "access-new", "refresh_token": "refresh-new",
            "expires_in": 3600, "token_type": "Bearer"
        })))
        .mount(&issuer)
        .await;
    let client = oauth_client(&api, &issuer, 3600);
    let pending = {
        let client = client.clone();
        tokio::spawn(async move { client.validate().await })
    };
    // Sign out while the retry is waiting for its (failing) answer.
    tokio::time::sleep(Duration::from_millis(200)).await;
    client.end_session().await;
    assert_eq!(pending.await.unwrap().unwrap_err(), NexusError::SignedOut);
    assert!(!client.login_expired(), "a signed-out login never reads as expired");
}

#[tokio::test]
async fn copies_know_they_are_the_same_login() {
    let api = MockServer::start().await;
    let one = key_client(&api);
    let copy = one.clone();
    let other = key_client(&api);
    assert!(one.same_session(&copy));
    assert!(!one.same_session(&other));
}

/// Hands out `access-1`, `access-2`, … on each refresh.
struct NextToken(AtomicUsize);

impl wiremock::Respond for NextToken {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        let n = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        ResponseTemplate::new(200).set_body_json(json!({
            "access_token": format!("access-{n}"), "refresh_token": format!("refresh-{n}"),
            "expires_in": 3600, "token_type": "Bearer"
        }))
    }
}

/// A 401 that is slow the first time (request A's retry) and quick after
/// (request B), so B refreshes the login while A is still waiting.
struct SlowFirst(Arc<AtomicUsize>);

impl wiremock::Respond for SlowFirst {
    fn respond(&self, _: &wiremock::Request) -> ResponseTemplate {
        let first = self.0.fetch_add(1, Ordering::SeqCst) == 0;
        ResponseTemplate::new(401).set_delay(Duration::from_millis(if first { 600 } else { 0 }))
    }
}

#[tokio::test]
async fn a_401_for_a_token_already_replaced_is_not_an_expiry() {
    let api = MockServer::start().await;
    let issuer = MockServer::start().await;
    let retries = Arc::new(AtomicUsize::new(0));
    Mock::given(method("POST")).and(path("/oauth/token")).respond_with(NextToken(AtomicUsize::new(0))).mount(&issuer).await;
    // The old token fails at once. Request A's retry with access-1 fails
    // slowly, giving request B time to replace access-1 with access-2.
    Mock::given(method("GET")).and(path("/v1/users/validate.json")).and(header("authorization", "Bearer access-old"))
        .respond_with(ResponseTemplate::new(401)).mount(&api).await;
    Mock::given(method("GET")).and(path("/v1/users/validate.json")).and(header("authorization", "Bearer access-1"))
        .respond_with(SlowFirst(retries.clone())).mount(&api).await;
    Mock::given(method("GET")).and(path("/v1/users/validate.json")).and(header("authorization", "Bearer access-2"))
        .respond_with(user()).mount(&api).await;

    let client = oauth_client(&api, &issuer, 3600);
    let a = {
        let client = client.clone();
        tokio::spawn(async move { client.validate().await })
    };
    // Start B only once A's retry has reached the server.
    for _ in 0..200 {
        if retries.load(Ordering::SeqCst) > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(retries.load(Ordering::SeqCst), 1);
    // B starts with access-1, gets a quick 401, refreshes to access-2 and succeeds.
    let b = {
        let client = client.clone();
        tokio::spawn(async move { client.validate().await })
    };
    assert_eq!(b.await.unwrap().unwrap().name, "Tester");
    // A's late 401 was for access-1, which is no longer the login's token:
    // a retryable failure, never "your key was rejected".
    let err = a.await.unwrap().unwrap_err();
    assert!(matches!(err, NexusError::Status { status: 401, .. }), "{err:?}");
    assert!(!client.login_expired(), "the login is fine");
    assert_eq!(client.oauth_tokens().await.unwrap().access_token, "access-2");
}
