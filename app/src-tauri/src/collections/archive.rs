//! Rebuilds a collection's extracted archive from its cached copy or Nexus.

use crate::ctx::{Ctx, blocking};
use crate::error::{CmdError, CmdResult};
use hearth_collections::Manifest;
use hearth_core::ProgressSink;
use hearth_install::{ExtractLimits, InstallError};
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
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
};

/// Finds `collection.json` at the root of the extracted archive (any case).
pub(super) fn find_manifest(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| {
            e.file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("collection.json")
        })
        .map(|e| e.path())
}

fn manifest_path(extracted: &Path) -> CmdResult<PathBuf> {
    find_manifest(extracted)
        .ok_or_else(|| CmdError::user("This collection's archive has no collection.json."))
}

pub(super) async fn read_manifest(extracted: &Path) -> CmdResult<Manifest> {
    let extracted = extracted.to_owned();
    blocking(move || {
        let mut bytes = Vec::new();
        File::open(manifest_path(&extracted)?)?
            .take(MANIFEST_LIMIT + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MANIFEST_LIMIT {
            return Err(CmdError::CollectionManifestTooLarge);
        }
        Ok(hearth_collections::parse_manifest(&bytes)?)
    })
    .await
}

pub(super) fn bundle_paths(extracted: &Path, path: &str) -> [PathBuf; 2] {
    [extracted.join(path), extracted.join("bundled").join(path)]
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
) -> CmdResult<()> {
    let dir = extracted
        .parent()
        .ok_or_else(|| CmdError::user("Invalid collection cache path."))?;
    let archive = dir.join("collection.archive");
    if archive.is_file() {
        check_download_size(tokio::fs::metadata(&archive).await?.len(), DOWNLOAD_LIMIT)?;
        match extract_archive(ctx, &archive, extracted).await {
            Ok(()) => return Ok(()),
            Err(
                error @ (CmdError::CollectionManifestTooLarge
                | CmdError::Install(
                    InstallError::ArchiveExpandedLimit { .. }
                    | InstallError::ArchiveEntryLimit { .. }
                    | InstallError::ArchiveNameLimit
                    | InstallError::ArchiveMemoryLimit,
                )),
            ) => return Err(error),
            Err(e) => tracing::warn!(error = %e, "couldn't extract the cached collection archive"),
        }
    }
    let client = ctx.app.state::<crate::nexus::NexusState>().client()?;
    let link = match link {
        Some(link) => Some(link),
        None => {
            client
                .collection_revision(slug, Some(revision), true)
                .await
                .map_err(|error| crate::nexus::map_nexus(ctx, error))?
                .download_link
        }
    }
    .ok_or_else(|| CmdError::user("Nexus Mods didn't provide a download for this collection."))?;
    let links = client
        .collection_download_links(&link)
        .await
        .map_err(|error| crate::nexus::map_nexus(ctx, error))?;
    let url = links
        .first()
        .ok_or_else(|| CmdError::user("No download servers for this collection."))?;
    let http = reqwest::Client::builder()
        .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| CmdError::user(e.to_string()))?;
    let response = download_response(&http, &url.uri).await?;
    let temporary = download_archive(response, dir, DOWNLOAD_LIMIT).await?;
    let (extracted, sink) = (extracted.to_owned(), ctx.progress_sink());
    blocking(move || {
        let work = unpack_archive(&temporary, &extracted, sink, COLLECTION_LIMITS)?;
        temporary.persist(archive).map_err(|e| e.error)?;
        publish_archive(work, &extracted)
    })
    .await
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
) -> CmdResult<tempfile::TempPath> {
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
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| download_error(error, host.as_deref()))?
    {
        bytes = bytes.saturating_add(chunk.len() as u64);
        check_download_size(bytes, limit)?;
        file.write_all(&chunk).await?;
    }
    file.flush().await?;
    Ok(temporary)
}

pub(super) async fn extract_archive(ctx: &Ctx, archive: &Path, extracted: &Path) -> CmdResult<()> {
    let (archive, extracted, sink) = (
        archive.to_owned(),
        extracted.to_owned(),
        ctx.progress_sink(),
    );
    blocking(move || {
        let work = unpack_archive(&archive, &extracted, sink, COLLECTION_LIMITS)?;
        publish_archive(work, &extracted)
    })
    .await
}

fn unpack_archive(
    archive: &Path,
    extracted: &Path,
    sink: ProgressSink,
    limits: ExtractLimits,
) -> CmdResult<tempfile::TempDir> {
    let dir = extracted
        .parent()
        .ok_or_else(|| CmdError::user("Invalid collection cache path."))?;
    std::fs::create_dir_all(dir)?;
    let work = tempfile::tempdir_in(dir)?;
    let unpacked = work.path().join("x");
    hearth_install::extract_with_limits(archive, &unpacked, sink, &AtomicBool::new(false), limits)?;
    if std::fs::metadata(manifest_path(&unpacked)?)?.len() > MANIFEST_LIMIT {
        return Err(CmdError::CollectionManifestTooLarge);
    }
    Ok(work)
}

fn publish_archive(work: tempfile::TempDir, extracted: &Path) -> CmdResult<()> {
    if extracted.is_dir() {
        std::fs::remove_dir_all(extracted)?;
    }
    std::fs::rename(work.path().join("x"), extracted)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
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
            let error = download_archive(response(http, "/").await.unwrap(), dir.path(), 5)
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
        let temporary = download_archive(response, dir.path(), 5).await.unwrap();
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
        let error = download_archive(response, dir.path(), 5).await.unwrap_err();
        let message = error.to_string();
        assert!(message.starts_with("Couldn't download the collection from 127.0.0.1:"));
        assert!(!message.contains("sig"));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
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
        let archive = dir.path().join("collection.archive");
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("collection.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"{}").unwrap();
        zip.start_file("bundled.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"contents").unwrap();
        zip.finish().unwrap();

        let extracted = dir.path().join("x");
        std::fs::create_dir(&extracted).unwrap();
        let existing = extracted.join("collection.json");
        std::fs::write(&existing, b"previous").unwrap();
        let result = unpack_archive(
            &archive,
            &extracted,
            hearth_core::noop_sink(),
            ExtractLimits {
                expanded_bytes: 5,
                entries: 10,
            },
        );
        assert!(matches!(
            result,
            Err(CmdError::Install(InstallError::ArchiveExpandedLimit {
                limit: 5
            }))
        ));
        assert_eq!(std::fs::read(existing).unwrap(), b"previous");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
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
