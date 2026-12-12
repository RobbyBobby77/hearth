//! Resumable HTTP downloads for Hearth.
//!
//! [`DownloadManager`] fetches one or more mirror URLs with a bounded number
//! of transfers in flight. Partial data is kept in a `.part` file so pause
//! and resume can continue with HTTP `Range`. The MD5 of the finished file
//! is hashed while the bytes are written, for a later Nexus hash lookup.
//!
//! Call [`DownloadManager::enqueue`] from a tokio runtime. Subscribe before
//! enqueueing if the `queued` event has to be observed; the broadcast channel
//! does not replay.

mod error;
mod filename;
mod manager;
mod redirect;

pub use error::DownloadError;
pub use filename::{choose_filename, filename_from_content_disposition, sanitize_windows_filename};
pub use manager::{
    DownloadEvent, DownloadId, DownloadInfo, DownloadManager, DownloadRequest, DownloadState,
};
pub use redirect::{RedirectRefused, check_redirect, redirect_policy};

#[cfg(test)]
mod tests;
