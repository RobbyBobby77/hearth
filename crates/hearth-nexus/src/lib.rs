//! Nexus Mods API client, `nxm://` links, and single sign-on.
//!
//! REST calls use `https://api.nexusmods.com/v1`. Collection reads use
//! GraphQL at `https://api.nexusmods.com/v2/graphql`. The user agent is
//! `Hearth/<version>`. This crate does not depend on `hearth-download`; the
//! app passes download URLs across.

mod client;
mod collections;
mod error;
mod nxm;
pub mod oauth;
pub mod quota;
mod registry;
#[cfg(target_os = "linux")]
mod xdg;
#[cfg(target_os = "linux")]
pub use xdg::nxm_handler_is_registered;
pub mod sso;
mod types;
mod updates;

pub use client::{NEXUS_API_BASE, NexusClient};
pub use collections::{
    CollectionFile, CollectionGame, CollectionGameVersion, CollectionImage, CollectionInfo,
    CollectionMod, CollectionModFile, CollectionRef, CollectionRevision, CollectionSearch,
    CollectionSummary, CollectionUser, parse_collection_url,
};
pub use error::NexusError;
pub use nxm::{NxmKey, NxmLink};
pub use registry::{nxm_open_command, register_nxm_handler};
pub use types::{DownloadLink, FileInfo, GameCategory, GameInfo, Md5Match, ModInfo, RateLimits, User};
pub use updates::{FileUpdate, ModFiles, RecentUpdate, UpdatePeriod};

#[cfg(test)]
mod credential_tests;
#[cfg(test)]
mod tests;
