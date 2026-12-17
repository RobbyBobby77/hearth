use crate::{DownloadEvent, DownloadManager, DownloadRequest, DownloadState, choose_filename};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, watch};
use tokio::task::JoinHandle;

const BODY: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
const BODY_MD5: &str = "c3fcd3d76192e4007dfb496cca67e13b";

#[tokio::test]
async fn terminal_results_survive_a_lagged_subscriber() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let manager = DownloadManager::with_limits(reqwest::Client::new(), 1, 1024, 1);
    let mut events = manager.subscribe();

    let complete = manager.enqueue(DownloadRequest::new(vec![server.url("/archive.zip")], dir.path()));
    wait_info(&manager, complete, |info| info.state == DownloadState::Completed).await;
    let failed = manager.enqueue(DownloadRequest::new(vec![], dir.path()));
    wait_info(&manager, failed, |info| info.state == DownloadState::Failed).await;
    let cancelled = manager.enqueue(DownloadRequest::new(vec![server.url("/unused.zip")], dir.path()));
    manager.cancel(cancelled);
    wait_info(&manager, cancelled, |info| info.state == DownloadState::Cancelled).await;

    assert!(matches!(events.recv().await, Err(tokio::sync::broadcast::error::RecvError::Lagged(_))));
    assert_eq!(manager.terminal_event(complete), Some(DownloadEvent::Completed {
        id: complete,
        path: dir.path().join("archive.zip"),
        md5: BODY_MD5.into(),
        bytes: BODY.len() as u64,
    }));
    assert!(matches!(manager.terminal_event(failed), Some(DownloadEvent::Failed { id, .. }) if id == failed));
    assert_eq!(manager.terminal_event(cancelled), Some(DownloadEvent::Cancelled { id: cancelled }));
}

struct Hit {
    path: String,
    range: Option<String>,
    accept_encoding: Option<String>,
}

#[derive(Clone, Copy)]
struct RangeReply {
    content_range: Option<&'static str>,
    body: &'static [u8],
    chunked: bool,
}

struct Cfg {
    body: Vec<u8>,
    honor_range: AtomicBool,
    range_reply: Mutex<Option<RangeReply>>,
    /// Send this many bytes of a non-range response, then wait.
    stall_after: AtomicUsize,
    disposition: Mutex<Option<String>>,
    hits: Mutex<Vec<Hit>>,
    release: Notify,
    shutdown: watch::Sender<bool>,
}

struct TestServer {
    base: String,
    cfg: Arc<Cfg>,
    accept: JoinHandle<()>,
}

impl TestServer {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (shutdown, _) = watch::channel(false);
        let cfg = Arc::new(Cfg {
            body: BODY.to_vec(),
            honor_range: AtomicBool::new(true),
            range_reply: Mutex::new(None),
            stall_after: AtomicUsize::new(usize::MAX),
            disposition: Mutex::new(None),
            hits: Mutex::new(Vec::new()),
            release: Notify::new(),
            shutdown,
        });
        let cfg_task = Arc::clone(&cfg);
        let accept = tokio::spawn(async move {
            let mut shutdown = cfg_task.shutdown.subscribe();
            loop {
                tokio::select! {
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() {
                            break;
                        }
                    }
                    accepted = listener.accept() => {
                        let Ok((sock, _)) = accepted else { break };
                        let cfg = Arc::clone(&cfg_task);
                        tokio::spawn(async move {
                            if let Err(err) = handle(sock, cfg).await {
                                tracing::debug!(%err, "test connection closed");
                            }
                        });
                    }
                }
            }
        });
        Self {
            base: format!("http://{addr}"),
            cfg,
            accept,
        }
    }

    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    fn hits(&self) -> Vec<Hit> {
        self.cfg.hits.lock().unwrap().drain(..).collect()
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.cfg.shutdown.send(true);
        self.accept.abort();
    }
}

async fn handle(mut sock: TcpStream, cfg: Arc<Cfg>) -> std::io::Result<()> {
    let _ = sock.set_nodelay(true);
    let Some((path, headers)) = read_request(&mut sock).await else {
        return Ok(());
    };
    let range = headers
        .iter()
        .find(|(name, _)| name == "range")
        .map(|(_, value)| value.clone());
    cfg.hits.lock().unwrap().push(Hit {
        path: path.clone(),
        range: range.clone(),
        accept_encoding: headers
            .iter()
            .find(|(name, _)| name == "accept-encoding")
            .map(|(_, value)| value.clone()),
    });

    if path.starts_with("/silent/") {
        // Accept the request and never answer, until the client hangs up.
        let mut shutdown = cfg.shutdown.subscribe();
        let mut buf = [0_u8; 8];
        tokio::select! {
            _ = sock.read(&mut buf) => {}
            _ = shutdown.changed() => {}
        }
        return Ok(());
    }

    if path.starts_with("/bare206/") && range.is_none() {
        let head = format!(
            "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            cfg.body.len()
        );
        sock.write_all(head.as_bytes()).await?;
        sock.write_all(&cfg.body).await?;
        return Ok(());
    }

    if path.starts_with("/open206/") && range.is_none() {
        // The first kilobyte of a larger file, with its length left unknown.
        let head = "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-9/*\r\nContent-Length: 10\r\nConnection: close\r\n\r\n";
        sock.write_all(head.as_bytes()).await?;
        sock.write_all(&cfg.body[..10]).await?;
        return Ok(());
    }

    if path.starts_with("/nolength/") && range.is_none() {
        // A whole file with no Content-Length, so its size is never known.
        sock.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").await?;
        let stall = cfg.stall_after.load(Ordering::SeqCst).min(cfg.body.len());
        sock.write_all(&cfg.body[..stall]).await?;
        sock.flush().await?;
        if stall < cfg.body.len() {
            let mut shutdown = cfg.shutdown.subscribe();
            let mut buf = [0_u8; 8];
            tokio::select! {
                _ = sock.read(&mut buf) => {}
                _ = shutdown.changed() => {}
            }
            return Ok(());
        }
        let _ = sock.shutdown().await;
        return Ok(());
    }

    if path.contains("/fail") {
        let body = b"nope";
        let head = format!(
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        sock.write_all(head.as_bytes()).await?;
        sock.write_all(body).await?;
        return Ok(());
    }

    if path == "/chunked.zip" || path.starts_with("/chunked/") {
        sock.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n")
            .await?;
        sock.write_all(b"4\r\nabcd\r\n4\r\nefgh\r\n0\r\n\r\n").await?;
        return Ok(());
    }

    if let Some(rest) = path.strip_prefix("/redirect/") {
        let head = format!(
            "HTTP/1.1 302 Found\r\nLocation: /files/{rest}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        sock.write_all(head.as_bytes()).await?;
        return Ok(());
    }

    if path.starts_with("/small/") {
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await?;
        return Ok(());
    }
    if path.starts_with("/oversized/") {
        sock.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\n")
            .await?;
        return Ok(());
    }

    let full = cfg.body.clone();
    let (status, slice_start, honor) = if let Some(header) = &range {
        if cfg.honor_range.load(Ordering::SeqCst) {
            let start = range_start(header).unwrap_or(0);
            let start_at = usize::try_from(start).unwrap_or(usize::MAX);
            if start_at >= full.len() {
                let head = format!(
                    "HTTP/1.1 416 Range Not Satisfiable\r\nContent-Range: bytes */{}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    full.len()
                );
                sock.write_all(head.as_bytes()).await?;
                return Ok(());
            }
            (206, start_at, true)
        } else {
            (200, 0, false)
        }
    } else {
        (200, 0, false)
    };
    let range_reply = if honor {
        *cfg.range_reply.lock().unwrap()
    } else {
        None
    };
    let slice = range_reply.map_or(&full[slice_start..], |reply| reply.body);
    let reason = if status == 206 {
        "Partial Content"
    } else {
        "OK"
    };
    let mut head = format!("HTTP/1.1 {status} {reason}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n");
    let chunked = range_reply.is_some_and(|reply| reply.chunked);
    if chunked {
        head.push_str("Transfer-Encoding: chunked\r\n");
    } else {
        head.push_str(&format!("Content-Length: {}\r\n", slice.len()));
    }
    if let Some(reply) = range_reply {
        if let Some(value) = reply.content_range {
            head.push_str(&format!("Content-Range: {value}\r\n"));
        }
    } else if honor {
        head.push_str(&format!(
            "Content-Range: bytes {}-{}/{}\r\n",
            slice_start,
            full.len().saturating_sub(1),
            full.len()
        ));
    }
    if let Some(disposition) = cfg.disposition.lock().unwrap().clone() {
        head.push_str(&format!("Content-Disposition: {disposition}\r\n"));
    }
    head.push_str("\r\n");
    sock.write_all(head.as_bytes()).await?;

    let stall = cfg.stall_after.load(Ordering::SeqCst);
    if chunked {
        sock.write_all(format!("{:x}\r\n", slice.len()).as_bytes())
            .await?;
        sock.write_all(slice).await?;
        sock.write_all(b"\r\n0\r\n\r\n").await?;
    } else if path.starts_with("/interrupted/") {
        sock.write_all(&slice[..slice.len().min(10)]).await?;
    } else if range.is_none() && stall < slice.len() {
        sock.write_all(&slice[..stall]).await?;
        sock.flush().await?;
        let mut shutdown = cfg.shutdown.subscribe();
        let release = cfg.release.notified();
        tokio::pin!(release);
        let mut buf = [0_u8; 8];
        tokio::select! {
            _ = &mut release => {
                sock.write_all(&slice[stall..]).await?;
            }
            _ = sock.read(&mut buf) => {}
            _ = shutdown.changed() => {}
        }
    } else {
        sock.write_all(slice).await?;
    }
    let _ = sock.shutdown().await;
    Ok(())
}

async fn read_request(sock: &mut TcpStream) -> Option<(String, Vec<(String, String)>)> {
    let mut buf = Vec::new();
    let mut tmp = [0_u8; 1024];
    let header_end = loop {
        if buf.len() > 64 * 1024 {
            return None;
        }
        let read = sock.read(&mut tmp).await.ok()?;
        if read == 0 {
            return None;
        }
        buf.extend_from_slice(&tmp[..read]);
        if let Some(pos) = buf.windows(4).position(|window| window == b"\r\n\r\n") {
            break pos + 4;
        }
    };
    let text = String::from_utf8_lossy(&buf[..header_end]);
    let mut lines = text.split("\r\n");
    let request = lines.next()?.to_owned();
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_owned()));
        }
    }
    let path = request
        .split_whitespace()
        .nth(1)?
        .split('?')
        .next()?
        .to_owned();
    Some((path, headers))
}

fn range_start(value: &str) -> Option<u64> {
    let value = value.trim().strip_prefix("bytes=")?;
    let start = value.split('-').next()?;
    if start.is_empty() {
        None
    } else {
        start.parse().ok()
    }
}

fn temp_dir() -> PathBuf {
    static N: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "hearth-dl-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn partials(dir: &std::path::Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "part"))
        .collect()
}

fn only_partial(dir: &std::path::Path) -> PathBuf {
    let mut paths = partials(dir);
    assert_eq!(paths.len(), 1);
    paths.pop().unwrap()
}

fn manager() -> DownloadManager {
    let client = reqwest::Client::builder().build().unwrap();
    DownloadManager::new(client, 2)
}

async fn wait_info(
    mgr: &DownloadManager,
    id: crate::DownloadId,
    pred: impl Fn(&crate::DownloadInfo) -> bool,
) -> crate::DownloadInfo {
    let start = Instant::now();
    loop {
        if let Some(info) = mgr.list().into_iter().find(|info| info.id == id) {
            if pred(&info) {
                return info;
            }
            if start.elapsed() > Duration::from_secs(5) {
                panic!("timed out: {info:?}");
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_redirect_policy_still_follows_ordinary_redirects() {
    let server = TestServer::start().await;
    let dir = temp_dir();
    let client = reqwest::Client::builder()
        .redirect(crate::redirect_policy())
        .build()
        .unwrap();
    let mgr = DownloadManager::new(client, 2);
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/redirect/moved.bin")], &dir));
    let info = wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    assert_eq!(info.bytes_downloaded, BODY.len() as u64);
    assert!(server.hits().iter().any(|hit| hit.path == "/files/moved.bin"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn full_download_uses_content_disposition_and_md5() {
    let server = TestServer::start().await;
    *server.cfg.disposition.lock().unwrap() =
        Some("attachment; filename=\"naive.zip\"; filename*=UTF-8''na%C3%AFve.zip".into());
    let dir = temp_dir();
    let mgr = manager();
    let mut events = mgr.subscribe();
    let id = mgr.enqueue(
        DownloadRequest::new(vec![server.url("/files/ignored.bin")], &dir).hint("hint.zip"),
    );
    let info = wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    assert_eq!(info.filename.as_deref(), Some("naïve.zip"));
    assert_eq!(info.md5.as_deref(), Some(BODY_MD5));
    assert_eq!(info.bytes_downloaded, BODY.len() as u64);
    let saved = std::fs::read(dir.join("naïve.zip")).unwrap();
    assert_eq!(saved, BODY);
    assert!(!dir.join("naïve.zip.part").exists());

    let mut saw_completed = false;
    let deadline = Instant::now() + Duration::from_secs(1);
    while Instant::now() < deadline {
        match events.try_recv() {
            Ok(DownloadEvent::Completed {
                id: event_id,
                md5,
                bytes,
                ..
            }) => {
                assert_eq!(event_id, id);
                assert_eq!(md5, BODY_MD5);
                assert_eq!(bytes, BODY.len() as u64);
                saw_completed = true;
                break;
            }
            Ok(_) => {}
            Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
        }
    }
    assert!(saw_completed);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_request_accepts_a_206_without_a_range() {
    let server = TestServer::start().await;
    let dir = temp_dir();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/bare206/mod.zip")], &dir));
    let info = wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    assert_eq!(info.md5.as_deref(), Some(BODY_MD5));
    assert_eq!(std::fs::read(dir.join("mod.zip")).unwrap(), BODY);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_plain_request_rejects_a_partial_range_of_unknown_length() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(
        vec![server.url("/open206/mod.zip"), server.url("/files/mod.zip")],
        dir.path(),
    ));
    let info = wait_info(&mgr, id, |info| {
        matches!(info.state, DownloadState::Failed | DownloadState::Completed)
    })
    .await;
    assert_eq!(info.state, DownloadState::Completed);
    assert_eq!(info.md5.as_deref(), Some(BODY_MD5));
    assert_eq!(std::fs::read(dir.path().join("mod.zip")).unwrap(), BODY);
    let paths: Vec<_> = server.hits().into_iter().map(|hit| hit.path).collect();
    assert_eq!(paths, ["/open206/mod.zip", "/files/mod.zip"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lone_partial_range_of_unknown_length_is_never_published() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/open206/mod.zip")], dir.path()));
    let info = wait_info(&mgr, id, |info| {
        matches!(info.state, DownloadState::Failed | DownloadState::Completed)
    })
    .await;
    assert_eq!(info.state, DownloadState::Failed);
    assert!(!dir.path().join("mod.zip").exists());
}

#[tokio::test]
async fn resume_without_a_known_total_restarts_on_an_open_ended_range() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/nolength/resume.bin")], dir.path()));
    let running = wait_info(&mgr, id, |info| info.bytes_downloaded == 10).await;
    assert_eq!(running.total_bytes, None);
    mgr.pause(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Paused).await;
    server.cfg.stall_after.store(usize::MAX, Ordering::SeqCst);
    // Ten more bytes, but nothing says whether the file ends there.
    *server.cfg.range_reply.lock().unwrap() = Some(RangeReply {
        content_range: Some("bytes 10-19/*"),
        body: &BODY[10..20],
        chunked: false,
    });

    mgr.resume(id);
    let done = wait_info(&mgr, id, |info| {
        matches!(info.state, DownloadState::Failed | DownloadState::Completed)
    })
    .await;
    assert_eq!(done.state, DownloadState::Completed);
    let ranges: Vec<_> = server.hits().iter().map(|hit| hit.range.clone()).collect();
    assert_eq!(ranges, [None, Some("bytes=10-".into()), None]);
    assert_eq!(std::fs::read(dir.path().join("resume.bin")).unwrap(), BODY);
    assert_eq!(done.md5.as_deref(), Some(BODY_MD5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_ask_for_uncompressed_bytes() {
    let server = TestServer::start().await;
    let dir = temp_dir();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/files/mod.zip")], &dir));
    wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    let hits = server.hits();
    assert!(!hits.is_empty());
    for hit in hits {
        assert_eq!(hit.accept_encoding.as_deref(), Some("identity"), "{}", hit.path);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pause_then_resume_continues_with_range() {
    let server = TestServer::start().await;
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let dir = temp_dir();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/alpha.bin")], &dir));
    let running = wait_info(&mgr, id, |info| info.bytes_downloaded >= 10).await;
    assert_eq!(running.state, DownloadState::Running);
    mgr.pause(id);
    let paused = wait_info(&mgr, id, |info| info.state == DownloadState::Paused).await;
    let part = only_partial(&dir);
    let on_disk = std::fs::read(&part).unwrap();
    assert_eq!(on_disk.len() as u64, paused.bytes_downloaded);
    assert_eq!(on_disk, &BODY[..on_disk.len()]);

    mgr.resume(id);
    let done = wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    assert_eq!(std::fs::read(dir.join("alpha.bin")).unwrap(), BODY);
    assert_eq!(done.md5.as_deref(), Some(BODY_MD5));
    assert!(!part.exists());
    let hits = server.hits();
    assert!(hits.iter().all(|hit| hit.path == "/alpha.bin"));
    let ranges: Vec<_> = hits.iter().map(|hit| hit.range.as_deref()).collect();
    assert_eq!(ranges, [None, Some("bytes=10-")]);
    let _ = std::fs::remove_dir_all(&dir);
}

async fn assert_resume_restarts(content_range: Option<&'static str>, body: &'static [u8]) {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    let id = pause_after_ten_bytes(&server, &mgr, dir.path()).await;
    *server.cfg.range_reply.lock().unwrap() = Some(RangeReply {
        content_range,
        body,
        chunked: false,
    });

    mgr.resume(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    let hits = server.hits();
    let ranges: Vec<_> = hits.iter().map(|hit| hit.range.as_deref()).collect();
    assert_eq!(ranges, [None, Some("bytes=10-"), None]);
    assert_eq!(std::fs::read(dir.path().join("resume.bin")).unwrap(), BODY);
}

async fn pause_after_ten_bytes(
    server: &TestServer,
    mgr: &DownloadManager,
    dir: &std::path::Path,
) -> crate::DownloadId {
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/resume.bin")], dir));
    wait_info(mgr, id, |info| info.bytes_downloaded == 10).await;
    mgr.pause(id);
    wait_info(mgr, id, |info| info.state == DownloadState::Paused).await;
    server.cfg.stall_after.store(usize::MAX, Ordering::SeqCst);
    id
}

#[tokio::test]
async fn resume_restarts_without_content_range() {
    assert_resume_restarts(None, &[b'x'; 16]).await;
}

#[tokio::test]
async fn resume_restarts_at_the_wrong_offset() {
    assert_resume_restarts(Some("bytes 9-25/26"), &[b'x'; 17]).await;
}

#[tokio::test]
async fn resume_restarts_when_total_changes() {
    assert_resume_restarts(Some("bytes 10-29/30"), &[b'x'; 20]).await;
}

#[tokio::test]
async fn resume_restarts_when_range_and_content_length_disagree() {
    assert_resume_restarts(Some("bytes 10-24/26"), &[b'x'; 16]).await;
}

#[tokio::test]
async fn resume_restarts_a_fallback_mirror_when_total_changes() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    *server.cfg.range_reply.lock().unwrap() = Some(RangeReply {
        content_range: Some("bytes 10-29/30"),
        body: &[b'x'; 20],
        chunked: false,
    });
    let id = mgr.enqueue(DownloadRequest::new(
        vec![server.url("/interrupted/mirror.bin"), server.url("/mirror.bin")],
        dir.path(),
    ));

    wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    let hits = server.hits();
    let requests: Vec<_> = hits
        .iter()
        .map(|hit| (hit.path.as_str(), hit.range.as_deref()))
        .collect();
    assert_eq!(
        requests,
        [
            ("/interrupted/mirror.bin", None),
            ("/mirror.bin", Some("bytes=10-")),
            ("/mirror.bin", None),
        ]
    );
    assert_eq!(std::fs::read(dir.path().join("mirror.bin")).unwrap(), BODY);
}

#[tokio::test]
async fn resume_rejects_a_chunked_body_that_exceeds_the_declared_range() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    let id = pause_after_ten_bytes(&server, &mgr, dir.path()).await;
    *server.cfg.range_reply.lock().unwrap() = Some(RangeReply {
        content_range: Some("bytes 10-25/26"),
        body: &[b'x'; 17],
        chunked: true,
    });

    mgr.resume(id);
    let result = wait_info(&mgr, id, |info| {
        matches!(info.state, DownloadState::Failed | DownloadState::Completed)
    })
    .await;
    assert_eq!(result.state, DownloadState::Failed);
    assert!(!dir.path().join("resume.bin").exists());
    assert_eq!(std::fs::metadata(only_partial(dir.path())).unwrap().len(), 0);
}

#[tokio::test]
async fn resume_starts_fresh_when_partial_exceeds_remembered_total() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    let id = pause_after_ten_bytes(&server, &mgr, dir.path()).await;
    std::fs::write(only_partial(dir.path()), [b'x'; 27]).unwrap();

    mgr.resume(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    let hits = server.hits();
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().all(|hit| hit.range.is_none()));
    assert_eq!(std::fs::read(dir.path().join("resume.bin")).unwrap(), BODY);
}

#[tokio::test]
async fn resume_finishes_a_complete_partial_on_416() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = manager();
    let id = pause_after_ten_bytes(&server, &mgr, dir.path()).await;
    std::fs::write(only_partial(dir.path()), BODY).unwrap();

    mgr.resume(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    let hits = server.hits();
    let ranges: Vec<_> = hits.iter().map(|hit| hit.range.as_deref()).collect();
    assert_eq!(ranges, [None, Some("bytes=26-")]);
    assert_eq!(std::fs::read(dir.path().join("resume.bin")).unwrap(), BODY);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn range_ignored_restarts_from_zero() {
    let server = TestServer::start().await;
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let dir = temp_dir();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/alpha.bin")], &dir));
    wait_info(&mgr, id, |info| info.bytes_downloaded >= 10).await;
    server.cfg.honor_range.store(false, Ordering::SeqCst);
    mgr.pause(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Paused).await;
    mgr.resume(id);
    let done = wait_info(&mgr, id, |info| info.state == DownloadState::Completed).await;
    let saved = std::fs::read(dir.join("alpha.bin")).unwrap();
    assert_eq!(
        saved, BODY,
        "ignored range must not append the full body onto the partial"
    );
    assert_eq!(done.md5.as_deref(), Some(BODY_MD5));
    assert_eq!(done.bytes_downloaded, BODY.len() as u64);
    let hits = server.hits();
    assert!(
        hits.iter().any(|hit| hit.range.is_some()),
        "client should still have asked for a range"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_deletes_the_partial_file() {
    let server = TestServer::start().await;
    server.cfg.stall_after.store(8, Ordering::SeqCst);
    let dir = temp_dir();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/alpha.bin")], &dir));
    wait_info(&mgr, id, |info| info.bytes_downloaded >= 8).await;
    let part = only_partial(&dir);
    assert!(part.exists());
    mgr.cancel(id);
    let info = wait_info(&mgr, id, |info| info.state == DownloadState::Cancelled).await;
    assert!(info.md5.is_none());
    assert!(!part.exists());
    assert!(!dir.join("alpha.bin").exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn falls_back_to_the_next_mirror() {
    let server = TestServer::start().await;
    let dir = temp_dir();
    let mgr = manager();
    let id = mgr.enqueue(DownloadRequest::new(
        vec![server.url("/fail"), server.url("/ok.bin")],
        &dir,
    ));
    let done = wait_info(&mgr, id, |info| {
        matches!(info.state, DownloadState::Completed | DownloadState::Failed)
    })
    .await;
    assert_eq!(done.state, DownloadState::Completed, "{done:?}");
    assert_eq!(std::fs::read(dir.join("ok.bin")).unwrap(), BODY);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Waits until the test server has received `count` requests in total.
async fn wait_hits(server: &TestServer, count: usize) {
    let start = Instant::now();
    while server.cfg.hits.lock().unwrap().len() < count {
        assert!(start.elapsed() < Duration::from_secs(5), "the server never saw request {count}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

const SHORT_STALL: Duration = Duration::from_millis(300);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_never_answers_can_be_cancelled() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    // The default stall timeout is far longer than `wait_info` waits.
    let mgr = DownloadManager::new(reqwest::Client::new(), 1);
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/silent/mod.zip")], dir.path()));
    wait_hits(&server, 1).await;
    mgr.cancel(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Cancelled).await;
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pausing_a_mirror_that_never_answers_frees_its_slot() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    // One slot: if the paused job kept it, the next job could never start.
    let mgr = DownloadManager::new(reqwest::Client::new(), 1);
    let silent = mgr.enqueue(DownloadRequest::new(vec![server.url("/silent/mod.zip")], dir.path()));
    wait_hits(&server, 1).await;
    mgr.pause(silent);
    wait_info(&mgr, silent, |info| info.state == DownloadState::Paused).await;

    let next = mgr.enqueue(DownloadRequest::new(vec![server.url("/next.zip")], dir.path()));
    let done = wait_info(&mgr, next, |info| info.state == DownloadState::Completed).await;
    assert_eq!(done.md5.as_deref(), Some(BODY_MD5));

    let mut events = mgr.subscribe();
    mgr.resume(silent);
    wait_hits(&server, 3).await;
    // No headers have arrived to trigger Started. The UI still needs to
    // know the worker has left the paused state.
    let resumed = std::iter::from_fn(|| events.try_recv().ok())
        .find(|event| matches!(event, DownloadEvent::Resumed { id, .. } if *id == silent));
    assert_eq!(resumed, Some(DownloadEvent::Resumed {
        id: silent, bytes_downloaded: 0, total_bytes: None,
    }));
    mgr.cancel(silent);
    wait_info(&mgr, silent, |info| info.state == DownloadState::Cancelled).await;
    assert!(partials(dir.path()).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mirror_that_sends_no_headers_falls_back_to_the_next() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = DownloadManager::with_stall_timeout(reqwest::Client::new(), 1, SHORT_STALL);
    let finished =
        |info: &crate::DownloadInfo| matches!(info.state, DownloadState::Completed | DownloadState::Failed);
    let start = Instant::now();
    let id = mgr.enqueue(DownloadRequest::new(
        vec![server.url("/silent/mirror.zip"), server.url("/ok/mirror.zip")],
        dir.path(),
    ));
    let done = wait_info(&mgr, id, finished).await;
    assert_eq!(done.state, DownloadState::Completed, "{done:?}");
    assert!(start.elapsed() >= SHORT_STALL);
    assert_eq!(std::fs::read(dir.path().join("mirror.zip")).unwrap(), BODY);
    let hits = server.hits();
    let requests: Vec<_> = hits.iter().map(|hit| (hit.path.as_str(), hit.range.as_deref())).collect();
    assert_eq!(requests, [("/silent/mirror.zip", None), ("/ok/mirror.zip", None)]);

    // With no mirror left the download fails and says why.
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/silent/alone.zip")], dir.path()));
    let failed = wait_info(&mgr, id, finished).await;
    assert_eq!(failed.state, DownloadState::Failed);
    assert!(failed.error.unwrap().contains("sent nothing for 300 ms"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_body_that_stalls_resumes_from_the_next_mirror() {
    let server = TestServer::start().await;
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let mgr = DownloadManager::with_stall_timeout(reqwest::Client::new(), 1, SHORT_STALL);
    let id = mgr.enqueue(DownloadRequest::new(
        vec![server.url("/one/mirror.zip"), server.url("/two/mirror.zip")],
        dir.path(),
    ));
    let done = wait_info(&mgr, id, |info| {
        matches!(info.state, DownloadState::Completed | DownloadState::Failed)
    })
    .await;
    assert_eq!(done.state, DownloadState::Completed, "{done:?}");
    assert_eq!(done.md5.as_deref(), Some(BODY_MD5));
    assert_eq!(std::fs::read(dir.path().join("mirror.zip")).unwrap(), BODY);
    assert!(partials(dir.path()).is_empty());
    let hits = server.hits();
    let requests: Vec<_> = hits.iter().map(|hit| (hit.path.as_str(), hit.range.as_deref())).collect();
    assert_eq!(requests, [("/one/mirror.zip", None), ("/two/mirror.zip", Some("bytes=10-"))]);
}

#[test]
fn content_disposition_parsing_prefers_filename_star() {
    let header = "attachment; filename=\"naive.zip\"; filename*=UTF-8''na%C3%AFve.zip";
    assert_eq!(
        choose_filename(
            Some(header),
            "http://cdn.example/other.zip",
            Some("hint.zip")
        ),
        "naïve.zip"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_mirrors_are_reported_by_host_without_signed_urls() {
    let server = TestServer::start().await;
    let dir = temp_dir();
    let mgr = manager();
    // Signed CDN links carry their signature in the query; neither the HTTP
    // failure nor the connection failure may repeat it.
    let id = mgr.enqueue(DownloadRequest::new(
        vec![
            server.url("/fail?md5=signature-one&expires=1"),
            "http://127.0.0.1:9/mod.zip?md5=signature-two&expires=1".to_owned(),
        ],
        &dir,
    ));
    let done = wait_info(&mgr, id, |info| info.state == DownloadState::Failed).await;
    let error = done.error.expect("a failure message");
    assert!(error.contains("127.0.0.1"), "{error}");
    assert!(!error.contains("signature"), "{error}");
    assert!(!error.contains("/fail") && !error.contains("mod.zip"), "{error}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn oversized_downloads_fail_and_remove_owned_partials() {
    let server = TestServer::start().await;
    let dir = temp_dir();
    let mgr = DownloadManager::with_size_limit(reqwest::Client::new(), 1, 6);
    for name in ["declared.zip", "chunked.zip"] {
        let id = mgr.enqueue(DownloadRequest::new(
            vec![server.url(&format!("/{name}"))],
            &dir,
        ));
        let failed = wait_info(&mgr, id, |info| info.state == DownloadState::Failed).await;
        assert!(failed.error.unwrap().contains("6-byte size limit"));
        assert!(!dir.join(name).exists());
        assert!(partials(&dir).is_empty());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn resume_removes_a_partial_already_over_the_limit() {
    let server = TestServer::start().await;
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let dir = temp_dir();
    let mgr = DownloadManager::with_size_limit(reqwest::Client::new(), 1, BODY.len() as u64);
    let id = mgr.enqueue(DownloadRequest::new(vec![server.url("/resume.zip")], &dir));
    wait_info(&mgr, id, |info| info.bytes_downloaded >= 10).await;
    mgr.pause(id);
    wait_info(&mgr, id, |info| info.state == DownloadState::Paused).await;
    let part = only_partial(&dir);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&part)
        .unwrap()
        .set_len(BODY.len() as u64 + 1)
        .unwrap();
    mgr.resume(id);
    let failed = wait_info(&mgr, id, |info| info.state == DownloadState::Failed).await;
    assert!(failed.error.unwrap().contains("26-byte size limit"));
    assert!(!part.exists());
    assert_eq!(server.hits().len(), 1);
    std::fs::remove_dir_all(&dir).unwrap();
}


#[tokio::test]
async fn oversized_mirrors_are_skipped_and_the_next_mirror_starts_fresh() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = DownloadManager::with_size_limit(reqwest::Client::new(), 1, 6);
    let id = mgr.enqueue(DownloadRequest::new(
        vec![
            server.url("/oversized/mirror.zip"),
            server.url("/chunked/mirror.zip"),
            server.url("/small/mirror.zip"),
        ],
        dir.path(),
    ));
    let result = wait_info(&mgr, id, |info| matches!(info.state, DownloadState::Completed | DownloadState::Failed)).await;
    assert_eq!(result.state, DownloadState::Completed, "{result:?}");
    assert_eq!(std::fs::read(dir.path().join("mirror.zip")).unwrap(), b"ok");
    assert!(partials(dir.path()).is_empty());
    let hits = server.hits();
    assert_eq!(hits.len(), 3);
    assert!(hits.iter().all(|hit| hit.range.is_none()));
}

#[tokio::test]
async fn same_named_jobs_never_remove_each_others_partials() {
    let server = TestServer::start().await;
    server.cfg.stall_after.store(10, Ordering::SeqCst);
    let dir = tempfile::tempdir().unwrap();
    let mgr = DownloadManager::with_size_limit(reqwest::Client::new(), 3, BODY.len() as u64);
    let first = mgr.enqueue(DownloadRequest::new(vec![server.url("/first/shared.zip")], dir.path()));
    wait_info(&mgr, first, |info| info.bytes_downloaded >= 10).await;
    mgr.pause(first);
    wait_info(&mgr, first, |info| info.state == DownloadState::Paused).await;
    let first_part = only_partial(dir.path());

    let second = mgr.enqueue(DownloadRequest::new(vec![server.url("/second/shared.zip")], dir.path()));
    wait_info(&mgr, second, |info| info.bytes_downloaded >= 10).await;
    mgr.pause(second);
    wait_info(&mgr, second, |info| info.state == DownloadState::Paused).await;
    assert_eq!(partials(dir.path()).len(), 2);

    let rejected = mgr.enqueue(DownloadRequest::new(vec![server.url("/oversized/shared.zip")], dir.path()));
    wait_info(&mgr, rejected, |info| info.state == DownloadState::Failed).await;
    mgr.cancel(rejected);
    wait_info(&mgr, rejected, |info| info.state == DownloadState::Cancelled).await;
    assert_eq!(partials(dir.path()).len(), 2);

    mgr.cancel(second);
    wait_info(&mgr, second, |info| info.state == DownloadState::Cancelled).await;
    assert_eq!(only_partial(dir.path()), first_part);
    mgr.resume(first);
    wait_info(&mgr, first, |info| info.state == DownloadState::Completed).await;
    assert_eq!(std::fs::read(dir.path().join("shared.zip")).unwrap(), BODY);
    assert!(partials(dir.path()).is_empty());
}

#[tokio::test]
async fn same_named_downloads_with_different_bytes_keep_their_own_files() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = DownloadManager::with_size_limit(reqwest::Client::new(), 1, BODY.len() as u64);
    let done = |info: &crate::DownloadInfo| matches!(info.state, DownloadState::Completed | DownloadState::Failed);

    let first = mgr.enqueue(DownloadRequest::new(vec![server.url("/small/shared.zip")], dir.path()));
    let first = wait_info(&mgr, first, done).await;
    let second = mgr.enqueue(DownloadRequest::new(vec![server.url("/second/shared.zip")], dir.path()));
    let second = wait_info(&mgr, second, done).await;
    assert_eq!(first.state, DownloadState::Completed, "{first:?}");
    assert_eq!(second.state, DownloadState::Completed, "{second:?}");
    assert_eq!(first.filename.as_deref(), Some("shared.zip"));
    assert_eq!(second.filename.as_deref(), Some("shared (2).zip"));
    assert_eq!(std::fs::read(dir.path().join("shared.zip")).unwrap(), b"ok");
    assert_eq!(std::fs::read(dir.path().join("shared (2).zip")).unwrap(), BODY);

    // Identical bytes still get their own file, so removing one record's
    // archive never removes another's.
    let again = mgr.enqueue(DownloadRequest::new(vec![server.url("/third/shared.zip")], dir.path()));
    let again = wait_info(&mgr, again, done).await;
    assert_eq!(again.state, DownloadState::Completed, "{again:?}");
    assert_eq!(again.filename.as_deref(), Some("shared (3).zip"));
    assert_eq!(again.md5.as_deref(), Some(BODY_MD5));
    assert_eq!(std::fs::read(dir.path().join("shared (3).zip")).unwrap(), BODY);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[tokio::test]
async fn simultaneous_same_named_downloads_each_publish_their_own_file() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let mgr = DownloadManager::with_size_limit(reqwest::Client::new(), 4, BODY.len() as u64);
    let done = |info: &crate::DownloadInfo| matches!(info.state, DownloadState::Completed | DownloadState::Failed);
    let ids: Vec<_> = (0..4)
        .map(|n| mgr.enqueue(DownloadRequest::new(vec![server.url(&format!("/job{n}/same.zip"))], dir.path())))
        .collect();
    let mut names = Vec::new();
    for id in ids {
        let info = wait_info(&mgr, id, done).await;
        assert_eq!(info.state, DownloadState::Completed, "{info:?}");
        names.push(info.filename.unwrap());
    }
    names.sort();
    assert_eq!(names, ["same (2).zip", "same (3).zip", "same (4).zip", "same.zip"]);
    for name in &names {
        assert_eq!(std::fs::read(dir.path().join(name)).unwrap(), BODY);
    }
    assert!(partials(dir.path()).is_empty());
}
