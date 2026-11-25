//! Rebuilds a collection's extracted archive from its cached copy or Nexus.

use crate::ctx::{Ctx, blocking};
use crate::error::{CmdError, CmdResult};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use tauri::Manager;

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
        match extract_archive(ctx, &archive, extracted).await {
            Ok(()) => return Ok(()),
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
    let bytes = reqwest::Client::builder()
        .user_agent(concat!("Hearth/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| CmdError::user(e.to_string()))?
        .get(&url.uri)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| CmdError::user(format!("Couldn't download the collection: {e}")))?
        .bytes()
        .await
        .map_err(|e| CmdError::user(format!("Couldn't download the collection: {e}")))?;
    let a = archive.clone();
    blocking(move || {
        use std::io::Write;
        let dir = a.parent().expect("archive has a parent");
        std::fs::create_dir_all(dir)?;
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&bytes)?;
        tmp.persist(&a).map_err(|e| e.error)?;
        Ok(())
    })
    .await?;
    extract_archive(ctx, &archive, extracted).await
}

async fn extract_archive(ctx: &Ctx, archive: &Path, extracted: &Path) -> CmdResult<()> {
    let (a, x, sink) = (
        archive.to_owned(),
        extracted.to_owned(),
        ctx.progress_sink(),
    );
    blocking(move || {
        let work = tempfile::tempdir_in(a.parent().expect("archive has a parent"))?;
        let unpacked = work.path().join("x");
        hearth_install::extract(&a, &unpacked, sink, &AtomicBool::new(false))?;
        if find_manifest(&unpacked).is_none() {
            return Err(CmdError::user(
                "This collection's archive has no collection.json.",
            ));
        }
        if x.is_dir() {
            std::fs::remove_dir_all(&x)?;
        }
        std::fs::rename(unpacked, x)?;
        Ok(())
    })
    .await
}
