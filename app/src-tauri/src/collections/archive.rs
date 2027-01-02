//! Rebuilds a collection's extracted archive from its cached copy or Nexus.

use crate::ctx::{Ctx, blocking, lock};
use crate::error::{CmdError, CmdResult};
use hearth_collections::Manifest;
use hearth_core::ProgressSink;
use hearth_install::{ExtractCancel, ExtractLimits, InstallError};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::Manager;
use tokio::io::AsyncWriteExt;

// The checked-in collection manifests are about 2 and 5 KiB. Allow 32 MiB
// for much larger lists, install instructions and FOMOD choices. Collection
// archives reference the Nexus-hosted mods in the manifest. Allow 2 GiB
// downloaded and 8 GiB expanded for tools and files bundled with the list,
// with room for 100,000 loose files and folders.
const DOWNLOAD_LIMIT: u64 = 2 << 30;
const MANIFEST_LIMIT: u64 = 32 << 20;
const COLLECTION_LIMITS: ExtractLimits = ExtractLimits {
    expanded_bytes: 8 << 30,
    entries: 100_000,
    root_file: Some(("collection.json", MANIFEST_LIMIT)),
};
// Local exports can bundle more data than a CDN download. Allow the expanded
// budget plus space for archive headers when copying them into the cache.
const LOCAL_ARCHIVE_LIMIT: u64 = COLLECTION_LIMITS.expanded_bytes + (256 << 20);
pub(crate) const GENERATION_PREFIX: &str = ".hearth-collection-";
pub(crate) const POINTER_PREFIX: &str = ".hearth-current-";

#[derive(Default)]
pub(super) struct SessionCancel {
    pub(super) flag: Arc<AtomicBool>,
    cache_swap: Mutex<()>,
}

impl SessionCancel {
    pub(super) fn request(&self) {
        let _guard = lock(&self.cache_swap);
        self.flag.store(true, Ordering::Relaxed);
    }
}

fn extraction_cancel<'a>(
    shutdown: &'a AtomicBool,
    session: Option<&'a SessionCancel>,
) -> ExtractCancel<'a> {
    ExtractCancel::new(shutdown, session.map(|session| session.flag.as_ref()))
}

pub(crate) fn generation_name(name: &str) -> bool {
    name.strip_prefix(GENERATION_PREFIX).is_some_and(|suffix| {
        suffix.len() == 16 && suffix.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

pub(crate) fn current_generation(cache: &Path) -> io::Result<Option<PathBuf>> {
    let file = match File::open(cache.join("current")) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut name = String::new();
    file.take(128).read_to_string(&mut name)?;
    if !generation_name(&name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Invalid collection cache pointer",
        ));
    }
    Ok(Some(cache.join(name)))
}

fn cache_dir(extracted: &Path) -> CmdResult<&Path> {
    extracted
        .parent()
        .ok_or_else(|| CmdError::user("Invalid collection cache path."))
}

fn cached_tree(extracted: &Path) -> PathBuf {
    extracted
        .parent()
        .and_then(|cache| current_generation(cache).ok().flatten())
        .map_or_else(|| extracted.to_owned(), |generation| generation.join("x"))
}

/// Finds `collection.json` at the root of the extracted archive (any case).
pub(super) fn find_manifest(extracted: &Path) -> Option<PathBuf> {
    manifest_path(&cached_tree(extracted)).ok()
}

fn manifest_path(dir: &Path) -> CmdResult<PathBuf> {
    fs::read_dir(dir)?
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("collection.json")
        })
        .map(|e| e.path())
        .ok_or_else(|| CmdError::user("This collection's archive has no collection.json."))
}

pub(super) async fn read_manifest(extracted: &Path) -> CmdResult<Manifest> {
    let extracted = extracted.to_owned();
    blocking(move || parse_manifest(&cached_tree(&extracted))).await
}

fn parse_manifest(tree: &Path) -> CmdResult<Manifest> {
    let mut bytes = Vec::new();
    File::open(manifest_path(tree)?)?
        .take(MANIFEST_LIMIT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MANIFEST_LIMIT {
        return Err(CmdError::CollectionManifestTooLarge);
    }
    Ok(hearth_collections::parse_manifest(&bytes)?)
}

pub(super) fn bundle_paths(extracted: &Path, path: &str) -> [PathBuf; 2] {
    let tree = cached_tree(extracted);
    [tree.join(path), tree.join("bundled").join(path)]
}

pub(super) fn bundled_archive(extracted: &Path, path: &str) -> Option<PathBuf> {
    bundle_paths(extracted, path)
        .into_iter()
        .find(|p| p.is_file())
}

pub(super) async fn restore_archive(
    ctx: &Ctx,
    extracted: &Path,
    slug: &str,
    revision: u64,
    link: Option<String>,
    session_cancel: Option<Arc<SessionCancel>>,
) -> CmdResult<Manifest> {
    let cancel = extraction_cancel(&ctx.extraction_cancelled, session_cancel.as_deref());
    check_cancel(cancel)?;
    let dir = cache_dir(extracted)?;
    let archive = current_generation(dir)?
        .as_deref()
        .unwrap_or(dir)
        .join("collection.archive");
    if archive.is_file() {
        match cache_local_archive(ctx, &archive, extracted, true, session_cancel.clone()).await {
            Ok(manifest) => return Ok(manifest),
            Err(
                error @ (CmdError::CollectionManifestTooLarge
                | CmdError::Install(
                    InstallError::Cancelled
                    | InstallError::ArchiveExpandedLimit { .. }
                    | InstallError::ArchiveEntryLimit { .. }
                    | InstallError::ArchiveNameLimit
                    | InstallError::ArchiveMemoryLimit,
                )),
            ) => return Err(error),
            Err(e) => tracing::warn!(error = %e, "couldn't extract the cached collection archive"),
        }
    }
    check_cancel(cancel)?;
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    let link = match link {
        Some(link) => Some(link),
        None => {
            cancellable_request(cancel, async {
                client
                    .collection_revision(slug, Some(revision), true)
                    .await
                    .map_err(|error| crate::nexus::map_nexus(ctx, error))
            })
            .await?
            .download_link
        }
    }
    .ok_or_else(|| CmdError::user("Nexus Mods didn't provide a download for this collection."))?;
    let links = cancellable_request(cancel, async {
        client
            .collection_download_links(&link)
            .await
            .map_err(|error| crate::nexus::map_nexus(ctx, error))
    })
    .await?;
    let url = links
        .first()
        .ok_or_else(|| CmdError::user("No download servers for this collection."))?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
        .redirect(hearth_download::redirect_policy())
        .build()
        .map_err(|e| CmdError::user(e.to_string()))?;
    let response = cancellable_request(cancel, download_response(&http, &url.uri)).await?;
    let cache = dir.to_owned();
    let work = blocking({
        let cache = cache.clone();
        move || new_generation(&cache)
    })
    .await?;
    let temporary = download_archive(response, work.path(), DOWNLOAD_LIMIT, cancel).await?;
    let (state, sink) = (ctx.clone(), ctx.progress_sink());
    blocking(move || {
        let cancel = extraction_cancel(&state.extraction_cancelled, session_cancel.as_deref());
        check_cancel(cancel)?;
        temporary
            .persist(work.path().join("collection.archive"))
            .map_err(|e| e.error)?;
        publish_generation(work, &cache, sink, &state.extraction_cancelled, session_cancel.as_deref(), COLLECTION_LIMITS)
    })
    .await
}

fn check_cancel(cancel: ExtractCancel<'_>) -> CmdResult<()> {
    if cancel.is_cancelled() {
        return Err(InstallError::Cancelled.into());
    }
    Ok(())
}

async fn cancellable_request<T>(
    cancel: ExtractCancel<'_>,
    request: impl Future<Output = CmdResult<T>>,
) -> CmdResult<T> {
    // Blocking extraction uses the same flags. Poll them while a request is
    // idle so cancellation also interrupts a server that stops sending data.
    tokio::select! {
        biased;
        () = async {
            while !cancel.is_cancelled() {
                tokio::time::sleep(Duration::from_millis(75)).await;
            }
        } => Err(InstallError::Cancelled.into()),
        result = request => result,
    }
}

async fn download_response(http: &reqwest::Client, uri: &str) -> CmdResult<reqwest::Response> {
    let url = reqwest::Url::parse(uri).map_err(|_| {
        CmdError::user("Nexus Mods provided an invalid collection download address.")
    })?;
    let host = url.host_str().map(str::to_owned);
    http.get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|error| download_error(error, host.as_deref()))
}

fn download_error(error: reqwest::Error, fallback_host: Option<&str>) -> CmdError {
    let host = error
        .url()
        .and_then(reqwest::Url::host_str)
        .or(fallback_host)
        .unwrap_or("the download server")
        .to_owned();
    // CDN links contain signatures. Display only the host and the error kind.
    let error = error.without_url();
    if let Some(status) = error.status() {
        return CmdError::user(format!(
            "{host} refused the collection download (HTTP {}).",
            status.as_u16()
        ));
    }
    CmdError::user(format!(
        "Couldn't download the collection from {host}: {error}"
    ))
}

fn check_download_size(bytes: u64, limit: u64) -> CmdResult<()> {
    if bytes > limit {
        return Err(CmdError::user(format!(
            "This collection's download is larger than the allowed {limit} bytes."
        )));
    }
    Ok(())
}

async fn download_archive(
    mut response: reqwest::Response,
    dir: &Path,
    limit: u64,
    cancel: ExtractCancel<'_>,
) -> CmdResult<tempfile::TempPath> {
    check_cancel(cancel)?;
    if let Some(size) = response.content_length() {
        check_download_size(size, limit)?;
    }
    let dir = dir.to_owned();
    let (file, temporary) = blocking(move || {
        std::fs::create_dir_all(&dir)?;
        Ok(tempfile::NamedTempFile::new_in(dir)?.into_parts())
    })
    .await?;
    let mut file = tokio::fs::File::from_std(file);
    let host = response.url().host_str().map(str::to_owned);
    let mut bytes = 0u64;
    while let Some(chunk) = cancellable_request(cancel, async {
        response
            .chunk()
            .await
            .map_err(|error| download_error(error, host.as_deref()))
    })
    .await?
    {
        check_cancel(cancel)?;
        bytes = bytes.saturating_add(chunk.len() as u64);
        check_download_size(bytes, limit)?;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    check_cancel(cancel)?;
    Ok(temporary)
}

pub(super) async fn cache_local_archive(
    ctx: &Ctx,
    archive: &Path,
    extracted: &Path,
    already_cached: bool,
    session_cancel: Option<Arc<SessionCancel>>,
) -> CmdResult<Manifest> {
    let (archive, cache) = (archive.to_owned(), cache_dir(extracted)?.to_owned());
    let (state, sink) = (ctx.clone(), ctx.progress_sink());
    blocking(move || {
        let cancel = extraction_cancel(&state.extraction_cancelled, session_cancel.as_deref());
        check_cancel(cancel)?;
        check_archive_size(fs::metadata(&archive)?.len())?;
        let work = new_generation(&cache)?;
        let staged = work.path().join("collection.archive");
        if !already_cached || fs::hard_link(&archive, &staged).is_err() {
            copy_archive(&archive, &staged, cancel)?;
        }
        publish_generation(work, &cache, sink, &state.extraction_cancelled, session_cancel.as_deref(), COLLECTION_LIMITS)
    })
    .await
}

fn copy_archive(source: &Path, destination: &Path, cancel: ExtractCancel<'_>) -> CmdResult<()> {
    let mut source = File::open(source)?.take(LOCAL_ARCHIVE_LIMIT + 1);
    let mut destination = File::create_new(destination)?;
    let mut buffer = [0; 64 * 1024];
    let mut bytes = 0;
    loop {
        check_cancel(cancel)?;
        let count = source.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        bytes += count as u64;
        check_archive_size(bytes)?;
        destination.write_all(&buffer[..count])?;
    }
}

fn check_archive_size(bytes: u64) -> CmdResult<()> {
    if bytes > LOCAL_ARCHIVE_LIMIT {
        return Err(CmdError::user(
            "This collection archive is larger than Firefellow's local cache limit.",
        ));
    }
    Ok(())
}

fn new_generation(cache: &Path) -> CmdResult<tempfile::TempDir> {
    fs::create_dir_all(cache)?;
    Ok(tempfile::Builder::new()
        .prefix(GENERATION_PREFIX)
        .rand_bytes(16)
        .tempdir_in(cache)?)
}

fn publish_generation(
    work: tempfile::TempDir,
    cache: &Path,
    sink: ProgressSink,
    shutdown: &AtomicBool,
    session: Option<&SessionCancel>,
    limits: ExtractLimits,
) -> CmdResult<Manifest> {
    let cancel = extraction_cancel(shutdown, session);
    let tree = work.path().join("x");
    hearth_install::extract_with_limits_and_cancel(
        &work.path().join("collection.archive"),
        &tree,
        sink,
        cancel,
        limits,
    )
    .map_err(|error| match error {
        InstallError::ArchiveFileLimit { .. } => CmdError::CollectionManifestTooLarge,
        other => other.into(),
    })?;
    check_cancel(cancel)?;
    let manifest = parse_manifest(&tree)?;
    let generation = work
        .path()
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| CmdError::user("Invalid collection cache folder."))?;
    let mut pointer = tempfile::Builder::new()
        .prefix(POINTER_PREFIX)
        .tempfile_in(cache)?;
    pointer.write_all(generation.as_bytes())?;
    pointer.as_file().sync_all()?;
    commit_pointer(pointer.into_temp_path(), cache, shutdown, session)?;
    // Existing readers may still hold paths into the previous generation.
    // Startup reclaims those directories after the old app has exited.
    let _ = work.keep();
    Ok(manifest)
}

fn commit_pointer(
    pointer: tempfile::TempPath,
    cache: &Path,
    shutdown: &AtomicBool,
    session: Option<&SessionCancel>,
) -> CmdResult<()> {
    // Cancellation and the pointer replacement have one order. Once the
    // replacement succeeds, this cache rebuild is complete.
    let _guard = session.map(|session| lock(&session.cache_swap));
    check_cancel(extraction_cancel(shutdown, session))?;
    pointer.persist(cache.join("current")).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    async fn response(bytes: &'static [u8], path: &str) -> CmdResult<reqwest::Response> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream.write_all(bytes).await.unwrap();
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = download_response(&http, &format!("http://{addr}{path}")).await;
        server.await.unwrap();
        response
    }

    #[tokio::test]
    async fn collection_download_checks_length_and_removes_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        for http in [
            b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabcdef".as_slice(),
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n3\r\ndef\r\n0\r\n\r\n",
        ] {
            let error = download_archive(response(http, "/").await.unwrap(), dir.path(), 5, (&AtomicBool::new(false)).into())
                .await
                .unwrap_err();
            assert_eq!(
                error.to_string(),
                "This collection's download is larger than the allowed 5 bytes."
            );
            assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
        }
    }

    #[tokio::test]
    async fn collection_download_accepts_a_complete_body_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let response = response(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello", "/")
            .await
            .unwrap();
        let temporary = download_archive(response, dir.path(), 5, (&AtomicBool::new(false)).into())
            .await
            .unwrap();
        assert_eq!(std::fs::read(&temporary).unwrap(), b"hello");
        drop(temporary);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn collection_download_removes_an_interrupted_body() {
        let dir = tempfile::tempdir().unwrap();
        let response = response(
            b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nabc",
            "/file.zip?md5=sig&expires=1",
        )
        .await
        .unwrap();
        let error = download_archive(response, dir.path(), 5, (&AtomicBool::new(false)).into())
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(message.starts_with("Couldn't download the collection from 127.0.0.1:"));
        assert!(!message.contains("sig"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn session_cancel_interrupts_a_stalled_container_download() {
        use std::sync::atomic::Ordering;

        let dir = tempfile::tempdir().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\n")
                .await
                .unwrap();
            std::future::pending::<()>().await;
        });
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let response = download_response(&http, &format!("http://{addr}/"))
            .await
            .unwrap();
        let shutdown = AtomicBool::new(false);
        let session = AtomicBool::new(false);
        let cancel = ExtractCancel::new(&shutdown, Some(&session));
        let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(download_archive(response, dir.path(), 5, cancel), async {
                while fs::read_dir(dir.path()).unwrap().next().is_none() {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                session.store(true, Ordering::Relaxed);
            },)
        })
        .await
        .unwrap();
        server.abort();
        assert!(matches!(
            result,
            Err(CmdError::Install(InstallError::Cancelled))
        ));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn collection_download_error_reports_host_without_signed_url() {
        let error = response(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n",
            "/file.zip?md5=sig&expires=1",
        )
        .await
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "127.0.0.1 refused the collection download (HTTP 403)."
        );
    }

    #[test]
    fn collection_extraction_limit_cleans_up_without_replacing_existing_cache() {
        let dir = tempfile::tempdir().unwrap();
        let work = staged_collection(dir.path(), b"{}", b"contents");

        let extracted = dir.path().join("x");
        std::fs::create_dir(&extracted).unwrap();
        let existing = extracted.join("collection.json");
        std::fs::write(&existing, b"previous").unwrap();
        let result = publish_generation(
            work,
            dir.path(),
            hearth_core::noop_sink(),
            &AtomicBool::new(false),
            None,
            ExtractLimits {
                expanded_bytes: 5,
                entries: 10,
                root_file: None,
            },
        );
        assert!(matches!(
            result,
            Err(CmdError::Install(InstallError::ArchiveExpandedLimit {
                limit: 5
            }))
        ));
        assert_eq!(std::fs::read(existing).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    fn staged_collection(cache: &Path, manifest: &[u8], bundle: &[u8]) -> tempfile::TempDir {
        let work = new_generation(cache).unwrap();
        let file = File::create(work.path().join("collection.archive")).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (name, bytes) in [("Collection.JSON", manifest), ("bundled.txt", bundle)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        work
    }

    #[test]
    fn generation_switch_keeps_the_previous_archive_and_tree_until_success() {
        let cache = tempfile::tempdir().unwrap();
        let cache = cache.path();
        let publish = |manifest: &[u8], bundle: &[u8]| {
            publish_generation(
                staged_collection(cache, manifest, bundle),
                cache,
                hearth_core::noop_sink(),
                &AtomicBool::new(false),
                None,
                COLLECTION_LIMITS,
            )
        };
        publish(br#"{"info":{"name":"First"},"mods":[]}"#, b"first").unwrap();
        let old = current_generation(cache).unwrap().unwrap();
        let bytes = fs::read(old.join("collection.archive")).unwrap();
        assert!(matches!(
            publish(b"invalid JSON", b"broken"),
            Err(CmdError::Collections(_))
        ));
        assert_eq!(current_generation(cache).unwrap().unwrap(), old);
        assert_eq!(fs::read(old.join("collection.archive")).unwrap(), bytes);
        assert_eq!(fs::read(old.join("x/bundled.txt")).unwrap(), b"first");
        assert_eq!(fs::read_dir(cache).unwrap().count(), 2);

        #[cfg(windows)]
        let _old_file = {
            use std::os::windows::fs::OpenOptionsExt;
            let mut held = fs::OpenOptions::new();
            held.read(true).share_mode(1); // Deny delete while the file is open.
            let pointer = held.open(cache.join("current")).unwrap();
            assert!(publish(br#"{"info":{"name":"Second"},"mods":[]}"#, b"second").is_err());
            assert_eq!(current_generation(cache).unwrap().unwrap(), old);
            drop(pointer);
            held.open(old.join("x/bundled.txt")).unwrap()
        };

        let manifest = publish(br#"{"info":{"name":"Second"},"mods":[]}"#, b"second").unwrap();
        assert_eq!(manifest.info.name, "Second");
        let new = current_generation(cache).unwrap().unwrap();
        assert_ne!(new, old);
        assert_eq!(fs::read(old.join("x/bundled.txt")).unwrap(), b"first");
        assert_eq!(fs::read(new.join("x/bundled.txt")).unwrap(), b"second");
        assert!(new.join("collection.archive").is_file());
    }

    #[test]
    fn cancelling_container_extraction_keeps_the_current_cache() {
        let cache = tempfile::tempdir().unwrap();
        let manifest = br#"{"info":{"name":"First"},"mods":[]}"#;
        let shutdown = AtomicBool::new(false);
        let session = Arc::new(SessionCancel::default());
        publish_generation(
            staged_collection(cache.path(), manifest, b"old"),
            cache.path(),
            hearth_core::noop_sink(),
            &shutdown,
            Some(&session),
            COLLECTION_LIMITS,
        )
        .unwrap();
        let old = current_generation(cache.path()).unwrap().unwrap();

        let session_for_progress = session.clone();
        let result = publish_generation(
            staged_collection(cache.path(), manifest, b"new"),
            cache.path(),
            Arc::new(move |_| session_for_progress.request()),
            &shutdown,
            Some(&session),
            COLLECTION_LIMITS,
        );
        assert!(matches!(
            result,
            Err(CmdError::Install(InstallError::Cancelled))
        ));
        assert_eq!(current_generation(cache.path()).unwrap().unwrap(), old);
        assert_eq!(fs::read(old.join("x/bundled.txt")).unwrap(), b"old");
        assert_eq!(fs::read_dir(cache.path()).unwrap().count(), 2);
    }

    #[test]
    fn cancelling_at_the_pointer_swap_preserves_the_previous_generation() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path();
        let old = ".hearth-collection-0123456789abcdef";
        let new = ".hearth-collection-fedcba9876543210";
        fs::write(cache.join("current"), old).unwrap();
        let staged_pointer = || {
            let mut pointer = tempfile::NamedTempFile::new_in(cache).unwrap();
            pointer.write_all(new.as_bytes()).unwrap();
            pointer.as_file().sync_all().unwrap();
            pointer.into_temp_path()
        };
        let shutdown = AtomicBool::new(false);
        let session = SessionCancel::default();
        let ready = std::sync::Barrier::new(2);
        let proceed = std::sync::Barrier::new(2);
        let result = std::thread::scope(|scope| {
            let publisher = scope.spawn(|| {
                check_cancel(extraction_cancel(&shutdown, Some(&session))).unwrap();
                let pointer = staged_pointer();
                ready.wait();
                proceed.wait();
                commit_pointer(pointer, cache, &shutdown, Some(&session))
            });
            ready.wait();
            session.request();
            proceed.wait();
            publisher.join().unwrap()
        });
        assert!(matches!(result, Err(CmdError::Install(InstallError::Cancelled))));
        assert_eq!(current_generation(cache).unwrap(), Some(cache.join(old)));
        assert_eq!(fs::read_dir(cache).unwrap().count(), 1);

        let session = SessionCancel::default();
        let result = commit_pointer(staged_pointer(), cache, &shutdown, Some(&session));
        session.request();
        assert!(result.is_ok());
        assert_eq!(current_generation(cache).unwrap(), Some(cache.join(new)));
    }

    #[tokio::test]
    async fn collection_manifest_read_is_bounded_for_existing_cache() {
        let dir = tempfile::tempdir().unwrap();
        File::create(dir.path().join("collection.json"))
            .unwrap()
            .set_len(MANIFEST_LIMIT + 1)
            .unwrap();
        assert!(matches!(
            read_manifest(dir.path()).await,
            Err(CmdError::CollectionManifestTooLarge)
        ));
    }
}
