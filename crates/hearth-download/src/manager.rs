use crate::error::DownloadError;
use crate::filename::choose_filename;
use md5::{Digest, Md5};
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast, watch};

const PROGRESS_INTERVAL: Duration = Duration::from_millis(200);
const EVENT_BUFFER: usize = 256;
const MAX_DOWNLOAD_BYTES: u64 = 128 << 30;
/// How long a mirror may go without sending headers or body bytes before the
/// next mirror takes over. A busy CDN can pause for many seconds and a slow
/// connection still delivers something each minute; a full minute of silence
/// means the mirror has stopped. No total limit applies: large archives take
/// as long as they take.
const STALL_TIMEOUT: Duration = Duration::from_secs(60);

/// Handle returned by [`DownloadManager::enqueue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DownloadId(pub u64);

impl std::fmt::Display for DownloadId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// What to fetch. `urls` are tried in order; later entries are mirrors.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DownloadRequest {
    pub urls: Vec<String>,
    pub dest_dir: PathBuf,
    /// Used when the response has no `Content-Disposition` and the URL has no file name.
    pub filename_hint: Option<String>,
    /// Opaque metadata forwarded on [`DownloadInfo`] for the UI.
    pub meta: serde_json::Value,
}

impl DownloadRequest {
    pub fn new(urls: impl Into<Vec<String>>, dest_dir: impl Into<PathBuf>) -> Self {
        Self {
            urls: urls.into(),
            dest_dir: dest_dir.into(),
            filename_hint: None,
            meta: serde_json::Value::Null,
        }
    }

    pub fn hint(mut self, hint: impl Into<String>) -> Self {
        self.filename_hint = Some(hint.into());
        self
    }

    pub fn meta(mut self, meta: serde_json::Value) -> Self {
        self.meta = meta;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Queued,
    Running,
    Paused,
    Completed,
    Cancelled,
    Failed,
}

/// Snapshot returned by [`DownloadManager::list`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DownloadInfo {
    pub id: DownloadId,
    pub urls: Vec<String>,
    pub dest_dir: PathBuf,
    pub filename: Option<String>,
    pub state: DownloadState,
    pub bytes_downloaded: u64,
    pub total_bytes: Option<u64>,
    /// Lowercase hex MD5 of the completed file. `None` until it finishes.
    pub md5: Option<String>,
    pub error: Option<String>,
    pub meta: serde_json::Value,
}

/// Broadcast while a download moves. Progress is limited to about 5 events
/// per second per download; the other variants are sent as they happen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DownloadEvent {
    Queued {
        id: DownloadId,
    },
    Started {
        id: DownloadId,
        filename: String,
        total_bytes: Option<u64>,
    },
    PartialChanged {
        id: DownloadId,
        path: Option<PathBuf>,
    },
    Progress {
        id: DownloadId,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
    },
    Paused {
        id: DownloadId,
        bytes_downloaded: u64,
    },
    Resumed {
        id: DownloadId,
        bytes_downloaded: u64,
        total_bytes: Option<u64>,
    },
    Completed {
        id: DownloadId,
        path: PathBuf,
        md5: String,
        bytes: u64,
    },
    Failed {
        id: DownloadId,
        error: String,
    },
    Cancelled {
        id: DownloadId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Run,
    Pause,
    Cancel,
}

struct Item {
    info: DownloadInfo,
    command: watch::Sender<Command>,
    published_path: Option<PathBuf>,
}

struct Inner {
    max_bytes: u64,
    stall_timeout: Duration,
    client: reqwest::Client,
    sem: Arc<Semaphore>,
    next_id: AtomicU64,
    items: Mutex<HashMap<DownloadId, Item>>,
    events: broadcast::Sender<DownloadEvent>,
}

/// Concurrent HTTP downloader.
///
/// `enqueue` returns immediately and runs on the current tokio runtime.
/// Each job owns a unique `.part` file, published when the body is complete.
/// Pause keeps the partial file. Resume sends `Range` and checks the returned
/// range and any remembered total before appending. A `206` is accepted only
/// when the file's full length is known (from `Content-Range` or remembered).
/// A server that answers `200` instead of `206` is treated as ignoring
/// `Range`: the partial file is discarded and the body is written from the
/// start. Cancel deletes the partial file. The MD5 is hashed as bytes are
/// written (and the existing partial is hashed again on resume).
///
/// `max_concurrent` of `0` is treated as `1`.
#[derive(Clone)]
pub struct DownloadManager {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for DownloadManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = lock(&self.inner.items).len();
        f.debug_struct("DownloadManager")
            .field("downloads", &count)
            .finish()
    }
}

impl DownloadManager {
    pub fn new(client: reqwest::Client, max_concurrent: usize) -> Self {
        Self::with_size_limit(client, max_concurrent, MAX_DOWNLOAD_BYTES)
    }

    pub(crate) fn with_size_limit(
        client: reqwest::Client,
        max_concurrent: usize,
        max_bytes: u64,
    ) -> Self {
        Self::with_limits(client, max_concurrent, max_bytes, EVENT_BUFFER)
    }

    pub(crate) fn with_limits(
        client: reqwest::Client,
        max_concurrent: usize,
        max_bytes: u64,
        event_buffer: usize,
    ) -> Self {
        Self::build(client, max_concurrent, max_bytes, event_buffer, STALL_TIMEOUT)
    }

    /// A manager that gives up on a silent mirror after `stall_timeout`.
    #[cfg(test)]
    pub(crate) fn with_stall_timeout(
        client: reqwest::Client,
        max_concurrent: usize,
        stall_timeout: Duration,
    ) -> Self {
        Self::build(client, max_concurrent, MAX_DOWNLOAD_BYTES, EVENT_BUFFER, stall_timeout)
    }

    fn build(
        client: reqwest::Client,
        max_concurrent: usize,
        max_bytes: u64,
        event_buffer: usize,
        stall_timeout: Duration,
    ) -> Self {
        let slots = max_concurrent.max(1);
        let (events, _) = broadcast::channel(event_buffer);
        Self {
            inner: Arc::new(Inner {
                max_bytes,
                stall_timeout,
                client,
                sem: Arc::new(Semaphore::new(slots)),
                next_id: AtomicU64::new(1),
                items: Mutex::new(HashMap::new()),
                events,
            }),
        }
    }

    /// Queue a download. Subscribe first if the `queued` event must be seen.
    pub fn enqueue(&self, req: DownloadRequest) -> DownloadId {
        let id = DownloadId(self.inner.next_id.fetch_add(1, Ordering::Relaxed));
        let (command, watch_rx) = watch::channel(Command::Run);
        let info = DownloadInfo {
            id,
            urls: req.urls.clone(),
            dest_dir: req.dest_dir.clone(),
            filename: None,
            state: DownloadState::Queued,
            bytes_downloaded: 0,
            total_bytes: None,
            md5: None,
            error: None,
            meta: req.meta.clone(),
        };
        lock(&self.inner.items).insert(
            id,
            Item {
                info,
                command,
                published_path: None,
            },
        );
        self.inner.emit(DownloadEvent::Queued { id });
        let inner = Arc::clone(&self.inner);
        tokio::spawn(async move {
            worker(inner, id, req, watch_rx).await;
        });
        id
    }

    pub fn pause(&self, id: DownloadId) {
        self.set_command(id, Command::Pause);
    }

    pub fn resume(&self, id: DownloadId) {
        self.set_command(id, Command::Run);
    }

    pub fn cancel(&self, id: DownloadId) {
        self.set_command(id, Command::Cancel);
    }

    pub fn subscribe(&self) -> broadcast::Receiver<DownloadEvent> {
        self.inner.events.subscribe()
    }

    /// Recover the current terminal event after a subscriber misses it.
    /// A failed job can be retried, so this only reports its current state.
    pub fn terminal_event(&self, id: DownloadId) -> Option<DownloadEvent> {
        let items = lock(&self.inner.items);
        let item = items.get(&id)?;
        match item.info.state {
            DownloadState::Completed => Some(DownloadEvent::Completed {
                id,
                path: item.published_path.clone()?,
                md5: item.info.md5.clone()?,
                bytes: item.info.bytes_downloaded,
            }),
            DownloadState::Failed => Some(DownloadEvent::Failed { id, error: item.info.error.clone()? }),
            DownloadState::Cancelled => Some(DownloadEvent::Cancelled { id }),
            _ => None,
        }
    }

    pub fn list(&self) -> Vec<DownloadInfo> {
        let map = lock(&self.inner.items);
        let mut infos: Vec<_> = map.values().map(|item| item.info.clone()).collect();
        infos.sort_by_key(|info| info.id.0);
        infos
    }

    fn set_command(&self, id: DownloadId, command: Command) {
        let map = lock(&self.inner.items);
        match map.get(&id) {
            Some(item) => {
                let _ = item.command.send_if_modified(|current| {
                    if *current == command {
                        false
                    } else {
                        *current = command;
                        true
                    }
                });
            }
            None => tracing::debug!(%id, "download id not found"),
        }
    }
}

impl Inner {
    fn emit(&self, event: DownloadEvent) {
        if let Err(err) = self.events.send(event) {
            tracing::trace!(%err, "download event had no listeners");
        }
    }

    fn update(&self, id: DownloadId, f: impl FnOnce(&mut Item)) {
        if let Some(item) = lock(&self.items).get_mut(&id) {
            f(item);
        }
    }

    fn bytes(&self, id: DownloadId) -> (u64, Option<u64>) {
        lock(&self.items)
            .get(&id)
            .map(|item| (item.info.bytes_downloaded, item.info.total_bytes))
            .unwrap_or((0, None))
    }
}

async fn worker(
    inner: Arc<Inner>,
    id: DownloadId,
    req: DownloadRequest,
    mut cmd: watch::Receiver<Command>,
) {
    let mut part = None;
    let mut announced = false;
    loop {
        if wait_until_run(&mut cmd).await.is_err() {
            finish_cancel(&inner, id, &mut part).await;
            return;
        }

        let permit = match acquire_or_interrupt(&inner.sem, &mut cmd).await {
            Err(()) => {
                finish_cancel(&inner, id, &mut part).await;
                return;
            }
            Ok(None) => {
                mark_paused(&inner, id);
                continue;
            }
            Ok(Some(permit)) => permit,
        };

        let command = *cmd.borrow();
        match command {
            Command::Cancel => {
                drop(permit);
                finish_cancel(&inner, id, &mut part).await;
                return;
            }
            Command::Pause => {
                drop(permit);
                mark_paused(&inner, id);
                continue;
            }
            Command::Run => {}
        }

        let outcome = {
            let _permit: OwnedSemaphorePermit = permit;
            drive(&inner, id, &req, &mut cmd, &mut part, &mut announced).await
        };

        match outcome {
            Outcome::Completed { path, md5, bytes } => {
                if let Some(mut partial) = part.take() {
                    partial.disable_cleanup(true);
                }
                inner.update(id, |item| {
                    item.info.state = DownloadState::Completed;
                    item.published_path = Some(path.clone());
                    item.info.bytes_downloaded = bytes;
                    item.info.md5 = Some(md5.clone());
                    item.info.error = None;
                    // Publishing may have numbered the name to avoid a clash.
                    if let Some(name) = path.file_name() {
                        item.info.filename = Some(name.to_string_lossy().into_owned());
                    }
                });
                inner.emit(DownloadEvent::Completed {
                    id,
                    path,
                    md5,
                    bytes,
                });
                return;
            }
            Outcome::Paused { bytes } => {
                inner.update(id, |item| {
                    item.info.bytes_downloaded = bytes;
                    if matches!(
                        item.info.state,
                        DownloadState::Queued | DownloadState::Running
                    ) {
                        item.info.state = DownloadState::Paused;
                    }
                });
                inner.emit(DownloadEvent::Paused {
                    id,
                    bytes_downloaded: bytes,
                });
            }
            Outcome::Cancelled => {
                finish_cancel(&inner, id, &mut part).await;
                return;
            }
            Outcome::Failed(error) => {
                tracing::warn!(%id, %error, "download failed");
                inner.update(id, |item| {
                    item.info.state = DownloadState::Failed;
                    item.info.error = Some(error.clone());
                    // Park the command on Pause so a later resume() changes it
                    // and wakes us. The visible state stays Failed.
                    let _ = item.command.send_if_modified(|current| {
                        if *current == Command::Run {
                            *current = Command::Pause;
                            true
                        } else {
                            false
                        }
                    });
                });
                inner.emit(DownloadEvent::Failed { id, error });
            }
        }
    }
}

async fn wait_until_run(cmd: &mut watch::Receiver<Command>) -> Result<(), ()> {
    loop {
        let command = *cmd.borrow_and_update();
        match command {
            Command::Run => return Ok(()),
            Command::Cancel => return Err(()),
            Command::Pause => {
                if cmd.changed().await.is_err() {
                    return Err(());
                }
            }
        }
    }
}

async fn acquire_or_interrupt(
    sem: &Arc<Semaphore>,
    cmd: &mut watch::Receiver<Command>,
) -> Result<Option<OwnedSemaphorePermit>, ()> {
    loop {
        match *cmd.borrow() {
            Command::Cancel => return Err(()),
            Command::Pause => return Ok(None),
            Command::Run => {}
        }
        let sem = Arc::clone(sem);
        tokio::select! {
            biased;
            changed = cmd.changed() => {
                if changed.is_err() {
                    return Err(());
                }
            }
            permit = sem.acquire_owned() => {
                return Ok(permit.ok());
            }
        }
    }
}

fn mark_paused(inner: &Inner, id: DownloadId) {
    let mut bytes = 0;
    let mut emit = false;
    inner.update(id, |item| {
        bytes = item.info.bytes_downloaded;
        if matches!(
            item.info.state,
            DownloadState::Queued | DownloadState::Running
        ) {
            item.info.state = DownloadState::Paused;
            emit = true;
        }
    });
    if emit {
        inner.emit(DownloadEvent::Paused {
            id,
            bytes_downloaded: bytes,
        });
    }
}

async fn finish_cancel(inner: &Inner, id: DownloadId, part: &mut Option<tempfile::TempPath>) {
    if let Err(err) = remove_part(part).await {
        tracing::warn!(%id, %err, "could not delete partial download");
    }
    inner.update(id, |item| item.info.state = DownloadState::Cancelled);
    inner.emit(DownloadEvent::Cancelled { id });
}

async fn remove_part(part: &mut Option<tempfile::TempPath>) -> std::io::Result<()> {
    if let Some(mut path) = part.take() {
        // The TempPath retries cleanup on drop if explicit removal fails.
        match tokio::fs::remove_file(&*path).await {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => path.disable_cleanup(true),
        }
    }
    Ok(())
}

enum Outcome {
    Completed {
        path: PathBuf,
        md5: String,
        bytes: u64,
    },
    Paused {
        bytes: u64,
    },
    Cancelled,
    Failed(String),
}

enum Step {
    Completed {
        path: PathBuf,
        md5: String,
        bytes: u64,
    },
    Paused {
        bytes: u64,
    },
    Cancelled,
    MirrorFailed(String),
    Fatal(String),
}

async fn drive(
    inner: &Inner,
    id: DownloadId,
    req: &DownloadRequest,
    cmd: &mut watch::Receiver<Command>,
    part: &mut Option<tempfile::TempPath>,
    announced: &mut bool,
) -> Outcome {
    if req.urls.iter().all(|url| url.trim().is_empty()) {
        return Outcome::Failed(DownloadError::NoUrl.to_string());
    }
    if req.dest_dir.as_os_str().is_empty() {
        return Outcome::Failed("destination directory is empty".into());
    }
    if let Err(err) = tokio::fs::create_dir_all(&req.dest_dir).await {
        return Outcome::Failed(DownloadError::io(&req.dest_dir, err).to_string());
    }

    // A pause can happen before the server sends the first headers. There
    // is no Started event yet, but the UI still needs to clear Paused.
    let mut resuming = false;
    inner.update(id, |item| {
        resuming = matches!(item.info.state, DownloadState::Paused | DownloadState::Failed);
        item.info.state = DownloadState::Running;
        item.info.error = None;
    });
    if resuming {
        let (bytes, total) = inner.bytes(id);
        inner.emit(DownloadEvent::Resumed {
            id,
            bytes_downloaded: bytes,
            total_bytes: total,
        });
    }

    let mut errors = Vec::new();
    for url in req.urls.iter().filter(|url| !url.trim().is_empty()) {
        let command = *cmd.borrow();
        match command {
            Command::Cancel => return Outcome::Cancelled,
            Command::Pause => {
                return Outcome::Paused {
                    bytes: inner.bytes(id).0,
                };
            }
            Command::Run => {}
        }
        match attempt(inner, id, req, url, cmd, part, announced).await {
            Step::Completed { path, md5, bytes } => {
                return Outcome::Completed { path, md5, bytes };
            }
            Step::Paused { bytes } => return Outcome::Paused { bytes },
            Step::Cancelled => return Outcome::Cancelled,
            Step::Fatal(error) => return Outcome::Failed(error),
            Step::MirrorFailed(error) => {
                // Signed download URLs work for anyone until they expire, so
                // logs and saved errors only name the mirror's host.
                let host = mirror_host(url);
                tracing::warn!(%id, %host, %error, "mirror failed");
                errors.push(format!("{host}: {error}"));
            }
        }
    }
    let error = if errors.is_empty() {
        DownloadError::NoUrl.to_string()
    } else {
        errors.join("; ")
    };
    Outcome::Failed(error)
}

/// The host of a mirror URL, safe to log. Never the path or query, which can
/// carry a download signature.
fn mirror_host(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_else(|| "download mirror".to_owned())
}

struct ContentRange {
    span: Option<Range<u64>>,
    total: Option<u64>,
}

async fn attempt(
    inner: &Inner,
    id: DownloadId,
    req: &DownloadRequest,
    url: &str,
    cmd: &mut watch::Receiver<Command>,
    part: &mut Option<tempfile::TempPath>,
    announced: &mut bool,
) -> Step {
    let mut existing = match part.as_deref() {
        Some(path) => file_len(path).await.unwrap_or(0),
        None => 0,
    };
    if existing > inner.max_bytes {
        return size_limit_failure(inner, id, part).await;
    }
    if inner.bytes(id).1.is_some_and(|total| existing > total) {
        if let Err(error) = reset_partial(inner, id, part.as_deref()).await {
            return Step::Fatal(error.to_string());
        }
        existing = 0;
    }
    let response = match send_watched(inner, id, url, existing, cmd).await {
        Ok(response) => response,
        Err(step) => return step,
    };
    consume_response(
        inner, id, req, url, cmd, part, announced, response, existing,
    )
    .await
}

async fn send(inner: &Inner, url: &str, existing: u64) -> Result<reqwest::Response, String> {
    // Mod archives are already compressed. A compressed transfer would make
    // Content-Length and Content-Range count encoded bytes, not file bytes.
    let mut request = inner
        .client
        .get(url)
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    if existing > 0 {
        request = request.header(reqwest::header::RANGE, format!("bytes={existing}-"));
    }
    request.send().await.map_err(|err| err.without_url().to_string())
}

/// Sends the request while still obeying Pause and Cancel, and gives up on a
/// mirror that accepts the connection but sends no headers. Without this a
/// silent mirror would hold the download's slot for good.
async fn send_watched(
    inner: &Inner,
    id: DownloadId,
    url: &str,
    existing: u64,
    cmd: &mut watch::Receiver<Command>,
) -> Result<reqwest::Response, Step> {
    let request = tokio::time::timeout(inner.stall_timeout, send(inner, url, existing));
    tokio::pin!(request);
    loop {
        // `changed()` borrows `cmd` for its whole life, so the command is
        // copied only after that future has been dropped.
        enum Wake {
            Command,
            Closed,
            Sent(Result<Result<reqwest::Response, String>, tokio::time::error::Elapsed>),
        }
        let wake = tokio::select! {
            biased;
            changed = cmd.changed() => {
                if changed.is_err() { Wake::Closed } else { Wake::Command }
            }
            sent = &mut request => Wake::Sent(sent),
        };
        match wake {
            Wake::Closed => return Err(Step::Cancelled),
            Wake::Command => {
                let command = *cmd.borrow();
                match command {
                    Command::Pause => {
                        return Err(Step::Paused {
                            bytes: inner.bytes(id).0,
                        });
                    }
                    Command::Cancel => return Err(Step::Cancelled),
                    Command::Run => {}
                }
            }
            Wake::Sent(Ok(Ok(response))) => return Ok(response),
            Wake::Sent(Ok(Err(error))) => return Err(Step::MirrorFailed(error)),
            Wake::Sent(Err(_)) => return Err(Step::MirrorFailed(stalled(inner.stall_timeout))),
        }
    }
}

/// The failure recorded when a mirror goes quiet. The next mirror, or a
/// retry, carries on from the bytes already saved.
fn stalled(timeout: Duration) -> String {
    let wait = if timeout.subsec_millis() == 0 {
        format!("{} seconds", timeout.as_secs())
    } else {
        format!("{} ms", timeout.as_millis())
    };
    format!("The mirror sent nothing for {wait}. Retry the download to try again.")
}

#[allow(clippy::too_many_arguments)]
async fn consume_response(
    inner: &Inner,
    id: DownloadId,
    req: &DownloadRequest,
    url: &str,
    cmd: &mut watch::Receiver<Command>,
    part: &mut Option<tempfile::TempPath>,
    announced: &mut bool,
    mut response: reqwest::Response,
    mut existing: u64,
) -> Step {
    let (range_end, total) = loop {
        let status = response.status();
        let len =
            header_str(&response, "content-length").and_then(|value| value.parse::<u64>().ok());
        let remembered = if existing > 0 { inner.bytes(id).1 } else { None };
        match status {
            StatusCode::OK => break (None, len),
            // A request without Range wants the whole file. Some servers
            // still answer 206; without a range, that is the full body.
            StatusCode::PARTIAL_CONTENT
                if existing == 0 && header_str(&response, "content-range").is_none() =>
            {
                break (None, len);
            }
            StatusCode::PARTIAL_CONTENT => {
                // A partial body is only usable when the file's full length
                // is known: otherwise the end of this range would be taken
                // for the end of the file and a truncated archive published.
                // A plain request must get the whole file in one range.
                if let Some(range) = content_range(header_str(&response, "content-range").as_deref())
                    && let Some(span) = range.span
                    && span.start == existing
                    && len.is_none_or(|len| len == span.end - span.start)
                    && let Some(total) = range.total.or(remembered)
                    && remembered.is_none_or(|size| size == total)
                    && span.end <= total
                    && (existing > 0 || span.end == total)
                {
                    break (Some(span.end), Some(total));
                }
                if existing == 0 {
                    return Step::MirrorFailed(DownloadError::InvalidContentRange.to_string());
                }
            }
            StatusCode::RANGE_NOT_SATISFIABLE if existing > 0 => {
                if let Some(range) = content_range(header_str(&response, "content-range").as_deref())
                    && range.span.is_none()
                    && range.total == Some(existing)
                    && remembered.is_none_or(|size| size == existing)
                {
                    return finish_existing(inner, id, req, part).await;
                }
            }
            _ => return Step::MirrorFailed(format!("HTTP {status}")),
        }

        // Discard the old bytes even if the clean request fails and another
        // mirror has to take over.
        drop(response);
        if let Err(error) = reset_partial(inner, id, part.as_deref()).await {
            return Step::Fatal(error.to_string());
        }
        existing = 0;
        response = match send_watched(inner, id, url, existing, cmd).await {
            Ok(response) => response,
            Err(step) => return step,
        };
    };

    let restart = existing == 0 || range_end.is_none();
    if total.or(range_end).is_some_and(|end| end > inner.max_bytes) {
        return size_limit_failure(inner, id, part).await;
    }
    let filename = stored_filename(inner, id).unwrap_or_else(|| {
        choose_filename(
            header_str(&response, "content-disposition").as_deref(),
            url,
            req.filename_hint.as_deref(),
        )
    });
    let final_path = req.dest_dir.join(&filename);
    let (mut file, mut hasher, mut bytes) = match part.as_deref() {
        None => {
            let file = match create_part(req.dest_dir.clone()).await {
                Ok(file) => file,
                Err(error) => return Step::Fatal(DownloadError::io(&req.dest_dir, error).to_string()),
            };
            let (file, path) = file.into_parts();
            inner.emit(DownloadEvent::PartialChanged {
                id,
                path: Some(path.to_path_buf()),
            });
            *part = Some(path);
            (tokio::fs::File::from_std(file), Md5::new(), 0)
        }
        Some(path) if restart => {
            let file = match open_truncated(path).await {
                Ok(file) => file,
                Err(error) => return Step::Fatal(DownloadError::io(path, error).to_string()),
            };
            (file, Md5::new(), 0)
        }
        Some(path) => {
            let (hasher, len) = match hash_file(path, inner.max_bytes).await {
                Ok(pair) => pair,
                Err(error) => return Step::Fatal(DownloadError::io(path, error).to_string()),
            };
            if len > inner.max_bytes {
                return size_limit_failure(inner, id, part).await;
            }
            let file = match open_append(path).await {
                Ok(file) => file,
                Err(error) => return Step::Fatal(DownloadError::io(path, error).to_string()),
            };
            (file, hasher, len)
        }
    };
    let part_path = part.as_deref().expect("opened partial has an owner");

    inner.update(id, |item| {
        item.info.filename = Some(filename.clone());
        item.info.bytes_downloaded = bytes;
        item.info.total_bytes = total;
    });
    if !*announced {
        inner.emit(DownloadEvent::Started {
            id,
            filename: filename.clone(),
            total_bytes: total,
        });
        *announced = true;
    }

    let mut gate = EmitGate::new(PROGRESS_INTERVAL);
    let mut last_emitted = None;
    // Only arriving bytes push the deadline back, so a mirror that holds the
    // connection open without sending anything hands over to the next one.
    let mut deadline = tokio::time::Instant::now() + inner.stall_timeout;
    loop {
        // `changed()` borrows `cmd` for its whole life, so the command is
        // copied only after that future has been dropped.
        enum Wake<C> {
            Command,
            Closed,
            Chunk(C),
            Stalled,
        }
        let wake = tokio::select! {
            biased;
            changed = cmd.changed() => {
                if changed.is_err() { Wake::Closed } else { Wake::Command }
            }
            chunk = response.chunk() => Wake::Chunk(chunk),
            () = tokio::time::sleep_until(deadline) => Wake::Stalled,
        };
        match wake {
            Wake::Stalled => {
                let _ = file.flush().await;
                inner.update(id, |item| item.info.bytes_downloaded = bytes);
                return Step::MirrorFailed(stalled(inner.stall_timeout));
            }
            Wake::Closed => {
                let _ = file.flush().await;
                return Step::Cancelled;
            }
            Wake::Command => {
                let command = *cmd.borrow();
                match command {
                    Command::Pause => {
                        if let Err(err) = file.flush().await {
                            return Step::Fatal(DownloadError::io(part_path, err).to_string());
                        }
                        inner.update(id, |item| item.info.bytes_downloaded = bytes);
                        return Step::Paused { bytes };
                    }
                    Command::Cancel => {
                        let _ = file.flush().await;
                        return Step::Cancelled;
                    }
                    Command::Run => {}
                }
            }
            Wake::Chunk(Ok(Some(chunk))) => {
                deadline = tokio::time::Instant::now() + inner.stall_timeout;
                if chunk.len() as u64 > inner.max_bytes - bytes {
                    // Flush earlier writes before closing so the file can be
                    // removed even if Tokio has a write in flight on Windows.
                    let _ = file.flush().await;
                    drop(file);
                    return size_limit_failure(inner, id, part).await;
                }
                if range_end.is_some_and(|end| bytes + chunk.len() as u64 > end) {
                    let _ = file.flush().await;
                    drop(file);
                    if let Err(error) = reset_partial(inner, id, part.as_deref()).await {
                        return Step::Fatal(error.to_string());
                    }
                    return Step::MirrorFailed(DownloadError::InvalidContentRange.to_string());
                }
                if let Err(err) = file.write_all(&chunk).await {
                    return Step::Fatal(DownloadError::io(part_path, err).to_string());
                }
                hasher.update(&chunk);
                bytes += chunk.len() as u64;
                inner.update(id, |item| item.info.bytes_downloaded = bytes);
                if gate.allow(Instant::now()) {
                    inner.emit(DownloadEvent::Progress {
                        id,
                        bytes_downloaded: bytes,
                        total_bytes: total,
                    });
                    last_emitted = Some(bytes);
                }
            }
            Wake::Chunk(Ok(None)) => {
                if let Some(total) = total.or(range_end)
                    && bytes < total
                {
                    let _ = file.flush().await;
                    return Step::MirrorFailed(format!(
                        "connection closed at {bytes} of {total} bytes"
                    ));
                }
                if last_emitted != Some(bytes) {
                    inner.emit(DownloadEvent::Progress {
                        id,
                        bytes_downloaded: bytes,
                        total_bytes: total,
                    });
                }
                return seal(file, hasher, bytes, part_path, &final_path).await;
            }
            Wake::Chunk(Err(err)) => {
                let _ = file.flush().await;
                inner.update(id, |item| item.info.bytes_downloaded = bytes);
                return Step::MirrorFailed(err.without_url().to_string());
            }
        }
    }
}

async fn reset_partial(
    inner: &Inner,
    id: DownloadId,
    path: Option<&Path>,
) -> Result<(), DownloadError> {
    if let Some(path) = path {
        open_truncated(path).await.map_err(|error| DownloadError::io(path, error))?;
    }
    inner.update(id, |item| {
        item.info.bytes_downloaded = 0;
        item.info.total_bytes = None;
    });
    Ok(())
}

async fn finish_existing(
    inner: &Inner,
    id: DownloadId,
    req: &DownloadRequest,
    part: &mut Option<tempfile::TempPath>,
) -> Step {
    let (Some(filename), Some(part_path)) = (stored_filename(inner, id), part.as_deref()) else {
        return Step::MirrorFailed("range was rejected before a partial download existed".into());
    };
    let final_path = req.dest_dir.join(&filename);
    let (hasher, bytes) = match hash_file(part_path, inner.max_bytes).await {
        Ok(pair) => pair,
        Err(err) => return Step::Fatal(DownloadError::io(part_path, err).to_string()),
    };
    if bytes > inner.max_bytes {
        return size_limit_failure(inner, id, part).await;
    }
    seal_hashed(hasher, bytes, part_path, &final_path).await
}

async fn size_limit_failure(
    inner: &Inner,
    id: DownloadId,
    part: &mut Option<tempfile::TempPath>,
) -> Step {
    let mut error = format!("Download exceeds the {}-byte size limit.", inner.max_bytes);
    if part.is_some() {
        if let Err(cleanup) = remove_part(part).await {
            error.push_str(&format!(" Couldn't remove the partial download: {cleanup}"));
        }
        inner.emit(DownloadEvent::PartialChanged { id, path: None });
    }
    inner.update(id, |item| {
        item.info.bytes_downloaded = 0;
        item.info.total_bytes = None;
    });
    Step::MirrorFailed(error)
}

async fn create_part(dir: PathBuf) -> std::io::Result<tempfile::NamedTempFile> {
    tokio::task::spawn_blocking(move || {
        tempfile::Builder::new().prefix(".hearth-").suffix(".part").rand_bytes(16).tempfile_in(dir)
    })
    .await?
}

async fn seal(
    mut file: tokio::fs::File,
    hasher: Md5,
    bytes: u64,
    part_path: &Path,
    final_path: &Path,
) -> Step {
    if let Err(err) = file.flush().await {
        return Step::Fatal(DownloadError::io(part_path, err).to_string());
    }
    if let Err(err) = retry_io(&PUBLISH_BACKOFF, || file.sync_all()).await {
        return Step::Fatal(DownloadError::io(part_path, err).to_string());
    }
    drop(file);
    seal_hashed(hasher, bytes, part_path, final_path).await
}

/// Publishes the finished partial without ever replacing another file. Each
/// record owns its own archive, even when two downloads hold identical bytes.
/// A hard link makes the complete file visible in one step. If Hearth exits
/// before unlinking the partial, startup can reclaim it later.
async fn seal_hashed(hasher: Md5, bytes: u64, part_path: &Path, final_path: &Path) -> Step {
    let md5 = hex_encode(&hasher.finalize());
    let mut use_links = true;
    for attempt in 1..=MAX_NAME_ATTEMPTS {
        let candidate = numbered(final_path, attempt);
        if use_links {
            match retry_io(&PUBLISH_BACKOFF, || tokio::fs::hard_link(part_path, &candidate)).await {
                Ok(()) => {
                    remove_after_publish(part_path).await;
                    return Step::Completed { path: candidate, md5, bytes };
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
                // FAT and exFAT drives, some network shares and Linux's
                // protected links refuse hard links in different ways
                // (EPERM, ERROR_INVALID_FUNCTION...). Any other failure
                // falls back to reserving the name and renaming into it.
                Err(error) => {
                    tracing::debug!(%error, "hard link refused; publishing by rename");
                    use_links = false;
                }
            }
        }
        match reserve_and_rename(part_path, &candidate).await {
            Ok(true) => return Step::Completed { path: candidate, md5, bytes },
            Ok(false) => continue,
            Err(err) => return Step::Fatal(err.to_string()),
        }
    }
    Step::Fatal(format!(
        "Couldn't find a free file name for {} after {MAX_NAME_ATTEMPTS} tries.",
        final_path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned())
    ))
}

/// For filesystems without hard links, reserve the name before replacing it.
/// Returns false if the name is already taken.
async fn reserve_and_rename(part: &Path, candidate: &Path) -> Result<bool, DownloadError> {
    match retry_io(&PUBLISH_BACKOFF, || async {
        tokio::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(candidate)
            .await
    }).await {
        Ok(reservation) => drop(reservation),
        Err(err) if err.kind() == ErrorKind::AlreadyExists => return Ok(false),
        Err(err) => return Err(DownloadError::io(candidate, err)),
    }
    if let Err(err) = retry_io(&PUBLISH_BACKOFF, || tokio::fs::rename(part, candidate)).await {
        remove_after_publish(candidate).await;
        return Err(DownloadError::io(part, err));
    }
    Ok(true)
}

async fn remove_after_publish(path: &Path) {
    if let Err(error) = retry_io(&PUBLISH_BACKOFF, || tokio::fs::remove_file(path)).await
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!(%error, "couldn't remove leftover download file");
    }
}

const PUBLISH_BACKOFF: [Duration; 6] = [
    Duration::from_millis(50),
    Duration::from_millis(100),
    Duration::from_millis(200),
    Duration::from_millis(400),
    Duration::from_millis(800),
    Duration::from_secs(1),
];

async fn retry_io<T, F: Future<Output = io::Result<T>>>(
    backoff: &[Duration],
    mut operation: impl FnMut() -> F,
) -> io::Result<T> {
    for &delay in backoff {
        match operation().await {
            Err(error) if transient_publish_error(&error) => tokio::time::sleep(delay).await,
            result => return result,
        }
    }
    operation().await
}

/// Virus scanners and indexers briefly hold new files open on Windows
/// (access denied, sharing violation). Elsewhere a permission error is real.
fn transient_publish_error(error: &io::Error) -> bool {
    cfg!(windows)
        && (error.kind() == ErrorKind::PermissionDenied || matches!(error.raw_os_error(), Some(5 | 32)))
}

const MAX_NAME_ATTEMPTS: u32 = 1000;

/// `name.ext` for the first attempt, then `name (2).ext`, `name (3).ext`...
fn numbered(path: &Path, attempt: u32) -> PathBuf {
    if attempt == 1 {
        return path.to_path_buf();
    }
    let stem = path.file_stem().map_or_else(String::new, |stem| stem.to_string_lossy().into_owned());
    let name = match path.extension() {
        Some(ext) => format!("{stem} ({attempt}).{}", ext.to_string_lossy()),
        None => format!("{stem} ({attempt})"),
    };
    path.with_file_name(name)
}

fn stored_filename(inner: &Inner, id: DownloadId) -> Option<String> {
    lock(&inner.items)
        .get(&id)
        .and_then(|item| item.info.filename.clone())
}

fn content_range(value: Option<&str>) -> Option<ContentRange> {
    let (unit, value) = value?.split_once(' ')?;
    if !unit.eq_ignore_ascii_case("bytes") {
        return None;
    }
    let (range, total) = value.split_once('/')?;
    let total = match total {
        "*" => None,
        text => Some(range_number(text)?),
    };
    if range == "*" {
        return Some(ContentRange {
            span: None,
            total: Some(total?),
        });
    }
    let (first, last) = range.split_once('-')?;
    let start = range_number(first)?;
    let end = range_number(last)?.checked_add(1)?;
    if start >= end || total.is_some_and(|total| end > total) {
        return None;
    }
    Some(ContentRange {
        span: Some(start..end),
        total,
    })
}

fn range_number(value: &str) -> Option<u64> {
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

fn header_str(response: &reqwest::Response, name: &str) -> Option<String> {
    let value = response.headers().get(name)?;
    let text = String::from_utf8_lossy(value.as_bytes());
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

async fn hash_file(path: &Path, limit: u64) -> std::io::Result<(Md5, u64)> {
    let mut file = tokio::fs::File::open(path).await?.take(limit.saturating_add(1));
    let mut hasher = Md5::new();
    let mut buf = vec![0_u8; 64 * 1024];
    let mut total = 0_u64;
    loop {
        let read = file.read(&mut buf).await?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
        total += read as u64;
    }
    Ok((hasher, total))
}

async fn file_len(path: &Path) -> Option<u64> {
    tokio::fs::metadata(path).await.ok().map(|meta| meta.len())
}

async fn open_truncated(path: &Path) -> std::io::Result<tokio::fs::File> {
    tokio::fs::OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(path)
        .await
}

async fn open_append(path: &Path) -> std::io::Result<tokio::fs::File> {
    tokio::fs::OpenOptions::new()
        .append(true)
        .open(path)
        .await
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

struct EmitGate {
    last: Option<Instant>,
    interval: Duration,
}

impl EmitGate {
    fn new(interval: Duration) -> Self {
        Self {
            last: None,
            interval,
        }
    }

    fn allow(&mut self, now: Instant) -> bool {
        match self.last {
            Some(previous) if now.saturating_duration_since(previous) < self.interval => false,
            _ => {
                self.last = Some(now);
                true
            }
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|err| err.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn publication_retries_transient_errors_and_stops_at_the_limit() {
        use std::future::ready;

        let delays = [Duration::ZERO; 2];
        // Windows-only: scanners hold files open there. Elsewhere a permission
        // error is real and must surface at once.
        let held = if cfg!(windows) { 3 } else { 1 };
        let mut calls = 0;
        let result = retry_io(&delays, || {
            calls += 1;
            ready(match calls {
                1 => Err(ErrorKind::PermissionDenied.into()),
                2 if cfg!(windows) => Err(io::Error::from_raw_os_error(32)),
                _ => Ok("published"),
            })
        }).await;
        if cfg!(windows) {
            assert_eq!(result.unwrap(), "published");
        } else {
            assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
        }
        assert_eq!(calls, held);

        for (kind, expected_calls) in [(ErrorKind::PermissionDenied, held), (ErrorKind::NotFound, 1)] {
            let mut calls = 0;
            let result = retry_io(&delays, || {
                calls += 1;
                ready(Err::<(), _>(kind.into()))
            }).await;
            assert_eq!(result.unwrap_err().kind(), kind);
            assert_eq!(calls, expected_calls);
        }
    }

    #[tokio::test]
    async fn reservation_fallback_keeps_existing_files_and_moves_the_complete_partial() {
        let dir = tempfile::tempdir().unwrap();
        let partial = dir.path().join(".hearth-AbC123dEf456GhI7.part");
        let taken = dir.path().join("archive.zip");
        let candidate = numbered(&taken, 2);
        std::fs::write(&partial, b"complete archive").unwrap();
        std::fs::write(&taken, b"existing archive").unwrap();

        assert!(!reserve_and_rename(&partial, &taken).await.unwrap());
        assert!(reserve_and_rename(&partial, &candidate).await.unwrap());
        assert_eq!(std::fs::read(taken).unwrap(), b"existing archive");
        assert_eq!(std::fs::read(candidate).unwrap(), b"complete archive");
        assert!(!partial.exists());
    }

    #[test]
    fn parses_content_range() {
        let range = content_range(Some("bytes 10-25/26")).unwrap();
        assert_eq!(range.span, Some(10..26));
        assert_eq!(range.total, Some(26));
        let unknown = content_range(Some("bytes 0-9/*")).unwrap();
        assert_eq!(unknown.span, Some(0..10));
        assert_eq!(unknown.total, None);
        let size_only = content_range(Some("bytes */100")).unwrap();
        assert_eq!(size_only.span, None);
        assert_eq!(size_only.total, Some(100));
        for malformed in [
            "not-a-range",
            "bytes 10-/26",
            "bytes 10-abc/26",
            "bytes 10-9/26",
            "bytes 10-26/26",
            "bytes 0-18446744073709551615/*",
        ] {
            assert!(content_range(Some(malformed)).is_none(), "{malformed}");
        }
    }

    #[test]
    fn stall_message_names_the_wait() {
        assert!(stalled(STALL_TIMEOUT).contains("sent nothing for 60 seconds"));
        assert!(stalled(Duration::from_millis(300)).contains("sent nothing for 300 ms"));
    }

    #[test]
    fn progress_gate_allows_about_five_per_second() {
        let start = Instant::now();
        let mut gate = EmitGate::new(PROGRESS_INTERVAL);
        assert!(gate.allow(start));
        assert!(!gate.allow(start + Duration::from_millis(199)));
        assert!(gate.allow(start + Duration::from_millis(200)));
    }

    #[test]
    fn md5_of_the_alphabet() {
        let mut hasher = Md5::new();
        hasher.update(b"abcdefghijklmnopqrstuvwxyz");
        assert_eq!(
            hex_encode(&hasher.finalize()),
            "c3fcd3d76192e4007dfb496cca67e13b"
        );
    }
}
