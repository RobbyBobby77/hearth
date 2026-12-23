//! Shared contracts for every Hearth crate.
//!
//! This crate is deliberately small and dependency-light: domain types that
//! cross crate boundaries, the progress reporting contract, the app's paths,
//! and the SQLite store. Subsystem crates (games, nexus, download, install,
//! deploy, plugins) depend on this and never on each other; the Tauri app is
//! the only place they are wired together.

pub mod bannerlord;
pub mod categories;
pub mod dependencies;
pub mod elden;
pub mod error;
pub mod file_version;
pub mod hogwarts;
pub mod game;
pub mod install_rules;
pub mod kcd;
pub mod model;
pub mod oblivion_remastered;
pub mod paths;
pub mod progress;
pub mod stardew;
pub mod store;

pub use categories::{
    BackfillBudget, Category, CategoryEdit, CategoryId, CategoryKind, RemoteCategory,
    UNCATEGORIZED_NAME, backfill_budget, category_for_mod, category_sync_key, list_is_fresh,
    normalize_category_name, plan_category_sync,
};
pub use error::{Error, Result};
pub use game::{GameDef, GameFamily, GameId, GameStore, GameSupport, StoreIds};
pub use model::{
    ConflictWinner, DeployTarget, ModId, ModRecord, ModSource, NexusRef, Profile, ProfileId,
    ProfileMod,
};
pub use paths::AppPaths;
pub use progress::{Progress, ProgressSink, noop_sink};
