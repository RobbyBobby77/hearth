//! SQLite persistence. One small database replaces Vortex's whole-state Redux
//! tree + LevelDB: rows are read and written individually, so nothing is ever
//! diffed or re-serialized wholesale.

use crate::categories::{
    Category, CategoryEdit, CategoryId, CategoryKind, RemoteCategory, UNCATEGORIZED_NAME,
    plan_category_sync,
};
use crate::game::{GameId, GameStore};
use crate::model::{DeployTarget, ModId, ModRecord, ModSource, Profile, ProfileId, ProfileMod};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Largest profile id ever issued; see `Store::insert_profile`.
const PROFILE_ID_HIGH_WATER: &str = "profiles.last_id";

const MIGRATION_1: &str = r#"
BEGIN;
CREATE TABLE game_installs (
    game        TEXT PRIMARY KEY,
    path        TEXT NOT NULL,
    store       TEXT NOT NULL,
    staging_dir TEXT,
    active_profile INTEGER
);
CREATE TABLE mods (
    id           INTEGER PRIMARY KEY,
    game         TEXT NOT NULL,
    name         TEXT NOT NULL,
    version      TEXT,
    author       TEXT,
    source       TEXT,
    staging_dir  TEXT NOT NULL,
    target       TEXT NOT NULL,
    installed_at INTEGER NOT NULL
);
CREATE INDEX mods_game ON mods(game);
CREATE TABLE profiles (
    id   INTEGER PRIMARY KEY,
    game TEXT NOT NULL,
    name TEXT NOT NULL,
    UNIQUE(game, name)
);
CREATE TABLE profile_mods (
    profile  INTEGER NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    mod_id   INTEGER NOT NULL REFERENCES mods(id) ON DELETE CASCADE,
    enabled  INTEGER NOT NULL,
    priority INTEGER NOT NULL,
    PRIMARY KEY(profile, mod_id)
);
CREATE TABLE settings (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
PRAGMA user_version = 1;
COMMIT;
"#;

const MIGRATION_2: &str = r#"
BEGIN;
CREATE TABLE mod_update_checks (
    mod_id INTEGER PRIMARY KEY REFERENCES mods(id) ON DELETE CASCADE,
    installed_file_id INTEGER NOT NULL,
    checked_at INTEGER NOT NULL,
    file_id INTEGER,
    version TEXT
);
CREATE TABLE mod_fomod_choices (
    mod_id INTEGER PRIMARY KEY REFERENCES mods(id) ON DELETE CASCADE,
    choices TEXT NOT NULL
);
PRAGMA user_version = 2;
COMMIT;
"#;

const MIGRATION_3: &str = r#"
BEGIN;
CREATE TABLE mod_collection_memberships (
    mod_id INTEGER PRIMARY KEY REFERENCES mods(id) ON DELETE CASCADE,
    slug TEXT,
    revision INTEGER,
    name TEXT NOT NULL,
    tested_version TEXT
);
PRAGMA user_version = 3;
COMMIT;
"#;

/// Category tables. Applied whenever they are missing, including when another
/// migration has already moved `user_version` past 3, so this change does not
/// depend on owning the next version number.
const CATEGORY_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS categories (
    id         INTEGER PRIMARY KEY,
    game       TEXT NOT NULL,
    name       TEXT NOT NULL,
    nexus_id   INTEGER,
    nexus_name TEXT,
    renamed    INTEGER NOT NULL DEFAULT 0,
    kind       TEXT NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS categories_game_nexus
    ON categories(game, nexus_id) WHERE nexus_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS categories_game ON categories(game);
"#;

/// Authored collections and the files each save produced. Applied whenever the
/// tables are missing, including when another migration already moved
/// `user_version` past 4.
const AUTHORED_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS authored_collections (
    id INTEGER PRIMARY KEY,
    game TEXT NOT NULL,
    name TEXT NOT NULL,
    summary TEXT NOT NULL DEFAULT '',
    version TEXT NOT NULL,
    image_path TEXT,
    revision INTEGER NOT NULL,
    draft_json TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS authored_collections_game ON authored_collections(game);
CREATE TABLE IF NOT EXISTS authored_exports (
    collection_id INTEGER NOT NULL REFERENCES authored_collections(id) ON DELETE CASCADE,
    revision INTEGER NOT NULL,
    path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    PRIMARY KEY (collection_id, revision)
);
"#;

/// Every mod a collection install used, including mods that were already
/// installed when it ran. `mod_collection_memberships` keeps one row per mod
/// (the collection that installed it), so it can't say that a second
/// collection relies on the same mod. Applied whenever the table is missing.
const COLLECTION_MODS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS collection_mods (
    mod_id   INTEGER NOT NULL REFERENCES mods(id) ON DELETE CASCADE,
    slug     TEXT NOT NULL,
    name     TEXT NOT NULL,
    revision INTEGER,
    PRIMARY KEY (mod_id, slug)
);
CREATE INDEX IF NOT EXISTS collection_mods_slug ON collection_mods(slug);
"#;

/// A game install the user manages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameInstall {
    pub game: GameId,
    pub path: PathBuf,
    pub store: GameStore,
    /// Overrides [`crate::AppPaths::default_staging`]; must be on the game's volume
    /// for hardlink deployment.
    pub staging_dir: Option<PathBuf>,
    pub active_profile: Option<ProfileId>,
}

/// Fields needed to insert a mod; the store assigns `id`.
#[derive(Debug, Clone)]
pub struct NewMod {
    pub game: GameId,
    pub name: String,
    pub version: Option<String>,
    pub author: Option<String>,
    pub source: Option<ModSource>,
    pub staging_dir: PathBuf,
    pub target: DeployTarget,
    pub installed_at: i64,
    /// `Some` assigns that category. `None` leaves a Nexus mod pending and
    /// gives every other mod the game's Uncategorized category.
    pub category_id: Option<CategoryId>,
}

#[derive(Debug, Clone)]
pub struct ModUpdateCheck {
    pub installed_file_id: u64,
    pub checked_at: u64,
    pub file_id: Option<u64>,
    pub version: Option<String>,
}

/// The collection revision that selected this mod and the version it tested.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionMembership {
    pub slug: Option<String>,
    pub revision: Option<u64>,
    pub name: String,
    pub tested_version: Option<String>,
}

/// A collection the user created from their own setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredCollection {
    pub id: i64,
    pub game: GameId,
    pub name: String,
    pub summary: String,
    pub version: String,
    pub image_path: Option<String>,
    pub revision: i64,
    pub draft_json: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Fields for the first save of an authored collection. `revision` starts at 1.
#[derive(Debug, Clone)]
pub struct NewAuthored {
    pub game: GameId,
    pub name: String,
    pub summary: String,
    pub version: String,
    pub image_path: Option<String>,
    pub revision: i64,
    pub draft_json: String,
    pub updated_at: i64,
}

/// One exported archive kept after a save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoredExport {
    pub collection_id: i64,
    pub revision: i64,
    pub path: String,
    pub created_at: i64,
}

pub struct Store {
    conn: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        Self::init(Connection::open(path)?)
    }

    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;",
        )?;
        let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 1 {
            conn.execute_batch(MIGRATION_1)?;
        }
        if version < 2 {
            conn.execute_batch(MIGRATION_2)?;
        }
        if version < 3 {
            conn.execute_batch(MIGRATION_3)?;
        }
        ensure_categories(&conn)?;
        ensure_authored(&conn)?;
        conn.execute_batch(COLLECTION_MODS_SCHEMA)?;
        // Added beside whatever user_version another branch may have reached,
        // so a higher version cannot skip these columns and this cannot skip
        // theirs. SQLite accepts NOT NULL here because a default is present.
        ensure_profile_column(&conn, "separate_inis")?;
        ensure_profile_column(&conn, "local_saves")?;
        Ok(Self { conn })
    }

    // ---- settings -------------------------------------------------------

    pub fn get_setting<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Result<Option<T>> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0))
            .optional()?;
        raw.map(|s| serde_json::from_str(&s).map_err(Error::from)).transpose()
    }

    pub fn set_setting<T: Serialize>(&self, key: &str, value: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        self.conn.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }

    /// Every settings row, raw JSON values included. Callers decide what is safe to show.
    pub fn settings(&self) -> Result<Vec<(String, String)>> {
        let mut stmt = self.conn.prepare("SELECT key, value FROM settings ORDER BY key")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Error::from)
    }

    // ---- game installs --------------------------------------------------

    pub fn upsert_install(&self, g: &GameInstall) -> Result<()> {
        self.conn.execute(
            "INSERT INTO game_installs(game, path, store, staging_dir, active_profile)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(game) DO UPDATE SET path = excluded.path, store = excluded.store,
               staging_dir = excluded.staging_dir, active_profile = excluded.active_profile",
            params![
                g.game.as_str(),
                path_str(&g.path),
                serde_json::to_string(&g.store)?,
                g.staging_dir.as_deref().map(path_str),
                g.active_profile,
            ],
        )?;
        Ok(())
    }

    pub fn installs(&self) -> Result<Vec<GameInstall>> {
        let mut stmt = self.conn.prepare(
            "SELECT game, path, store, staging_dir, active_profile FROM game_installs ORDER BY game",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, Option<String>>(3)?,
                r.get::<_, Option<i64>>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (game, path, store, staging, profile) = row?;
            out.push(GameInstall {
                game: GameId(game),
                path: PathBuf::from(path),
                store: serde_json::from_str(&store)?,
                staging_dir: staging.map(PathBuf::from),
                active_profile: profile,
            });
        }
        Ok(out)
    }

    pub fn install(&self, game: &GameId) -> Result<Option<GameInstall>> {
        Ok(self.installs()?.into_iter().find(|g| &g.game == game))
    }

    pub fn remove_install(&self, game: &GameId) -> Result<()> {
        self.conn.execute("DELETE FROM game_installs WHERE game = ?1", [game.as_str()])?;
        Ok(())
    }

    // ---- mods -----------------------------------------------------------

    pub fn insert_mod(&self, m: &NewMod) -> Result<ModRecord> {
        let category_id = match m.category_id {
            Some(id) => Some(id),
            None if source_is_nexus(&m.source) => None,
            None => Some(self.ensure_uncategorized(&m.game)?.id),
        };
        self.conn.execute(
            "INSERT INTO mods(game, name, version, author, source, staging_dir, target, installed_at, category_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                m.game.as_str(),
                m.name,
                m.version,
                m.author,
                m.source.as_ref().map(serde_json::to_string).transpose()?,
                path_str(&m.staging_dir),
                serde_json::to_string(&m.target)?,
                m.installed_at,
                category_id,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.mod_by_id(id)?.ok_or_else(|| Error::NotFound(format!("mod {id}")))
    }

    /// An installed mod and its profile rows commit together so an interrupted
    /// install cannot leave a mod record that the profiles can't use.
    pub fn insert_mod_for_profiles<T: Serialize>(
        &self, m: &NewMod, active: ProfileId, choices: Option<&T>, collection: Option<&CollectionMembership>,
    ) -> Result<(ModRecord, ProfileMod)> {
        let tx = self.conn.unchecked_transaction()?;
        let record = self.insert_mod(m)?;
        self.save_fomod_choices(record.id, choices)?;
        if let Some(collection) = collection {
            self.insert_collection_membership(record.id, collection)?;
        }
        let mut active_row = None;
        for profile in self.profiles(&m.game)? {
            let row = ProfileMod {
                profile: profile.id,
                mod_id: record.id,
                enabled: profile.id == active,
                priority: self.next_priority(profile.id)?,
            };
            self.set_profile_mod(&row)?;
            if row.enabled {
                active_row = Some(row);
            }
        }
        let row = active_row.ok_or_else(|| Error::NotFound(format!("profile {active}")))?;
        tx.commit()?;
        Ok((record, row))
    }

    pub fn update_mod(&self, m: &ModRecord) -> Result<()> {
        self.conn.execute(
            "UPDATE mods SET name = ?2, version = ?3, author = ?4, source = ?5,
               staging_dir = ?6, target = ?7 WHERE id = ?1",
            params![
                m.id,
                m.name,
                m.version,
                m.author,
                m.source.as_ref().map(serde_json::to_string).transpose()?,
                path_str(&m.staging_dir),
                serde_json::to_string(&m.target)?,
            ],
        )?;
        Ok(())
    }

    pub fn delete_mod(&self, id: ModId) -> Result<()> {
        self.conn.execute("DELETE FROM mods WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Commits an uninstall batch after deployment and staging cleanup. Mods
    /// whose staging cleanup failed remain installed and off in this profile.
    pub fn finish_mod_removal(&mut self, profile: ProfileId, removed: &[ModId], disabled: &[ModId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        {
            let mut delete = tx.prepare("DELETE FROM mods WHERE id = ?1")?;
            for id in removed {
                delete.execute([id])?;
            }
        }
        Self::update_profile_enabled(&tx, profile, disabled, false)?;
        tx.commit()?;
        Ok(())
    }

    pub fn mod_by_id(&self, id: ModId) -> Result<Option<ModRecord>> {
        let mut stmt = self.conn.prepare(&format!("{MOD_SELECT} WHERE id = ?1"))?;
        let mut rows = stmt.query_map([id], map_mod_row)?;
        rows.next().transpose()?.map(finish_mod_row).transpose()
    }

    pub fn mods_for_game(&self, game: &GameId) -> Result<Vec<ModRecord>> {
        let mut stmt = self.conn.prepare(&format!("{MOD_SELECT} WHERE game = ?1 ORDER BY name"))?;
        let rows = stmt.query_map([game.as_str()], map_mod_row)?;
        rows.map(|r| finish_mod_row(r?)).collect()
    }

    pub fn mods_without_collection(&self) -> Result<Vec<ModRecord>> {
        let mut stmt = self.conn.prepare(&format!(
            "{MOD_SELECT} WHERE source IS NOT NULL AND NOT EXISTS
             (SELECT 1 FROM mod_collection_memberships c WHERE c.mod_id = mods.id)"
        ))?;
        let rows = stmt.query_map([], map_mod_row)?;
        rows.map(|row| finish_mod_row(row?)).collect()
    }

    pub fn collection_membership(&self, id: ModId) -> Result<Option<CollectionMembership>> {
        Ok(self.conn.query_row(
            "SELECT slug, revision, name, tested_version FROM mod_collection_memberships WHERE mod_id = ?1",
            [id],
            |row| Ok(CollectionMembership {
                slug: row.get(0)?,
                revision: row.get(1)?,
                name: row.get(2)?,
                tested_version: row.get(3)?,
            }),
        ).optional()?)
    }

    fn insert_collection_membership(&self, id: ModId, collection: &CollectionMembership) -> Result<()> {
        self.conn.execute(
            "INSERT INTO mod_collection_memberships (mod_id, slug, revision, name, tested_version)
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (mod_id) DO NOTHING",
            params![id, collection.slug, collection.revision, collection.name, collection.tested_version],
        )?;
        Ok(())
    }

    pub fn backfill_collection_memberships(&self, memberships: &[(ModId, CollectionMembership)]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (id, collection) in memberships {
            self.insert_collection_membership(*id, collection)?;
        }
        Ok(tx.commit()?)
    }

    /// The collection that installed each of the game's mods.
    pub fn collection_memberships_for_game(&self, game: &GameId) -> Result<Vec<(ModId, CollectionMembership)>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.mod_id, c.slug, c.revision, c.name, c.tested_version
             FROM mod_collection_memberships c JOIN mods m ON m.id = c.mod_id
             WHERE m.game = ?1 ORDER BY c.mod_id",
        )?;
        let rows = stmt.query_map([game.as_str()], |row| Ok((row.get(0)?, CollectionMembership {
            slug: row.get(1)?,
            revision: row.get(2)?,
            name: row.get(3)?,
            tested_version: row.get(4)?,
        })))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Error::from)
    }

    /// Moves a mod to another collection, for when the collection that
    /// installed it is removed but another one still uses it.
    pub fn set_collection_membership(&self, id: ModId, collection: &CollectionMembership) -> Result<()> {
        self.conn.execute(
            "INSERT INTO mod_collection_memberships (mod_id, slug, revision, name, tested_version)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT (mod_id) DO UPDATE SET slug = excluded.slug, revision = excluded.revision,
                 name = excluded.name, tested_version = excluded.tested_version",
            params![id, collection.slug, collection.revision, collection.name, collection.tested_version],
        )?;
        Ok(())
    }

    /// Records that a collection install uses these mods. A later revision of
    /// the same collection replaces the name and revision.
    pub fn record_collection_mods(&self, slug: &str, name: &str, revision: Option<u64>, ids: &[ModId]) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for id in ids {
            tx.execute(
                "INSERT INTO collection_mods (mod_id, slug, name, revision) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (mod_id, slug) DO UPDATE SET name = excluded.name, revision = excluded.revision",
                params![id, slug, name, revision],
            )?;
        }
        Ok(tx.commit()?)
    }

    /// Every (mod, collection) pair recorded by [`Self::record_collection_mods`] for the game.
    pub fn collection_mods_for_game(&self, game: &GameId) -> Result<Vec<(ModId, CollectionMembership)>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.mod_id, c.slug, c.revision, c.name
             FROM collection_mods c JOIN mods m ON m.id = c.mod_id
             WHERE m.game = ?1 ORDER BY c.mod_id, c.slug",
        )?;
        let rows = stmt.query_map([game.as_str()], |row| Ok((row.get(0)?, CollectionMembership {
            slug: Some(row.get(1)?),
            revision: row.get(2)?,
            name: row.get(3)?,
            tested_version: None,
        })))?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Error::from)
    }

    /// Forgets which mods a removed collection used.
    pub fn forget_collection_mods(&self, slug: &str) -> Result<()> {
        self.conn.execute("DELETE FROM collection_mods WHERE slug = ?1", [slug])?;
        Ok(())
    }

    pub fn mod_update_check(&self, id: ModId) -> Result<Option<ModUpdateCheck>> {
        Ok(self.conn.query_row(
            "SELECT installed_file_id, checked_at, file_id, version FROM mod_update_checks WHERE mod_id = ?1",
            [id],
            |r| Ok(ModUpdateCheck {
                installed_file_id: r.get(0)?,
                checked_at: r.get(1)?,
                file_id: r.get(2)?,
                version: r.get(3)?,
            }),
        ).optional()?)
    }

    pub fn save_mod_update_check(&self, id: ModId, check: &ModUpdateCheck) -> Result<()> {
        self.conn.execute(
            "INSERT INTO mod_update_checks (mod_id, installed_file_id, checked_at, file_id, version)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(mod_id) DO UPDATE SET installed_file_id = excluded.installed_file_id,
                 checked_at = excluded.checked_at, file_id = excluded.file_id, version = excluded.version",
            params![id, check.installed_file_id, check.checked_at, check.file_id, check.version],
        )?;
        Ok(())
    }

    pub fn fomod_choices<T: for<'de> Deserialize<'de>>(&self, id: ModId) -> Result<Option<T>> {
        let choices: Option<String> = self.conn.query_row(
            "SELECT choices FROM mod_fomod_choices WHERE mod_id = ?1", [id], |r| r.get(0),
        ).optional()?;
        Ok(choices.as_deref().map(serde_json::from_str).transpose()?)
    }

    pub fn save_fomod_choices<T: Serialize>(&self, id: ModId, choices: Option<&T>) -> Result<()> {
        if let Some(choices) = choices {
            self.conn.execute(
                "INSERT INTO mod_fomod_choices (mod_id, choices) VALUES (?1, ?2)
                 ON CONFLICT(mod_id) DO UPDATE SET choices = excluded.choices",
                params![id, serde_json::to_string(choices)?],
            )?;
        } else {
            self.conn.execute("DELETE FROM mod_fomod_choices WHERE mod_id = ?1", [id])?;
        }
        Ok(())
    }

    pub fn replace_mod<T: Serialize>(&self, m: &ModRecord, choices: Option<&T>) -> Result<()> {
        let transaction = self.conn.unchecked_transaction()?;
        self.update_mod(m)?;
        self.save_fomod_choices(m.id, choices)?;
        if let Some(ModSource::Nexus(nexus)) = &m.source {
            self.conn.execute(
                "UPDATE mod_update_checks SET installed_file_id = file_id, file_id = NULL, version = NULL
                 WHERE mod_id = ?1 AND file_id = ?2",
                params![m.id, nexus.file_id],
            )?;
        }
        Ok(transaction.commit()?)
    }

    /// Apply a backfill result only if the mod still needs a category.
    pub fn set_pending_mod_category(&self, id: ModId, category: CategoryId) -> Result<bool> {
        let changed = self.conn.execute(
            "UPDATE mods SET category_id = ?2 WHERE id = ?1 AND category_id IS NULL",
            params![id, category],
        )?;
        Ok(changed != 0)
    }

    pub fn set_mods_category(&self, ids: &[ModId], category: CategoryId) -> Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for id in ids {
            let changed = tx.execute(
                "UPDATE mods SET category_id = ?2 WHERE id = ?1",
                params![id, category],
            )?;
            if changed == 0 {
                return Err(Error::NotFound(format!("mod {id}")));
            }
        }
        Ok(tx.commit()?)
    }

    /// Nexus mods that still have no category. Local mods are assigned on insert.
    pub fn mods_pending_category(&self, game: &GameId) -> Result<Vec<ModRecord>> {
        let mut stmt = self.conn.prepare(&format!(
            "{MOD_SELECT} WHERE game = ?1 AND category_id IS NULL ORDER BY id"
        ))?;
        let rows = stmt.query_map([game.as_str()], map_mod_row)?;
        rows.map(|row| finish_mod_row(row?)).collect()
    }

    // ---- categories -----------------------------------------------------

    pub fn categories(&self, game: &GameId) -> Result<Vec<Category>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, game, name, nexus_id, nexus_name, renamed, kind
             FROM categories WHERE game = ?1 ORDER BY name, id",
        )?;
        let rows = stmt.query_map([game.as_str()], map_category)?;
        rows.collect::<std::result::Result<Vec<_>, _>>().map_err(Error::from)
    }

    pub fn category_by_id(&self, id: CategoryId) -> Result<Option<Category>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, game, name, nexus_id, nexus_name, renamed, kind FROM categories WHERE id = ?1",
        )?;
        let mut rows = stmt.query_map([id], map_category)?;
        Ok(rows.next().transpose()?)
    }

    pub fn ensure_uncategorized(&self, game: &GameId) -> Result<Category> {
        if let Some(existing) = self.categories(game)?.into_iter().find(|category| category.kind == CategoryKind::Uncategorized) {
            return Ok(existing);
        }
        self.insert_category(game, UNCATEGORIZED_NAME, None, None, false, CategoryKind::Uncategorized)
    }

    pub fn create_user_category(&self, game: &GameId, name: &str) -> Result<Category> {
        let name = crate::normalize_category_name(name);
        if name.is_empty() {
            return Err(Error::Other("Category name can't be empty.".into()));
        }
        self.reject_duplicate_name(game, None, &name)?;
        self.insert_category(game, &name, None, None, false, CategoryKind::User)
    }

    pub fn rename_category(&self, id: CategoryId, name: &str) -> Result<Category> {
        let name = crate::normalize_category_name(name);
        if name.is_empty() {
            return Err(Error::Other("Category name can't be empty.".into()));
        }
        let category = self.category_by_id(id)?.ok_or_else(|| Error::NotFound(format!("category {id}")))?;
        self.reject_duplicate_name(&category.game, Some(id), &name)?;
        let renamed = match category.kind {
            CategoryKind::User => false,
            _ => category.nexus_name.as_deref() != Some(name.as_str()),
        };
        self.conn.execute(
            "UPDATE categories SET name = ?2, renamed = ?3 WHERE id = ?1",
            params![id, name, i64::from(renamed)],
        )?;
        self.category_by_id(id)?.ok_or_else(|| Error::NotFound(format!("category {id}")))
    }

    /// Deletes a category the player made. Its mods move to Uncategorized
    /// (not back to "pending", which would let the Nexus backfill pick their
    /// category again). Returns how many mods moved. Nexus categories come
    /// back with the next list refresh, so only the player's own can go.
    pub fn delete_user_category(&self, id: CategoryId) -> Result<usize> {
        let category = self.category_by_id(id)?.ok_or_else(|| Error::NotFound(format!("category {id}")))?;
        if category.kind != CategoryKind::User {
            return Err(Error::Other(
                "Only categories you added can be deleted. Rename this one instead.".into(),
            ));
        }
        let uncategorized = self.ensure_uncategorized(&category.game)?.id;
        let tx = self.conn.unchecked_transaction()?;
        let moved = tx.execute(
            "UPDATE mods SET category_id = ?2 WHERE category_id = ?1",
            params![id, uncategorized],
        )?;
        tx.execute("DELETE FROM categories WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(moved)
    }

    /// Applies a Nexus category list. Renames the user already made stay put.
    pub fn sync_categories(&self, game: &GameId, remote: &[RemoteCategory]) -> Result<Vec<Category>> {
        self.ensure_uncategorized(game)?;
        let existing = self.categories(game)?;
        let edits = plan_category_sync(&existing, remote);
        let tx = self.conn.unchecked_transaction()?;
        for edit in edits {
            match edit {
                CategoryEdit::Insert { name, nexus_id, nexus_name } => {
                    tx.execute(
                        "INSERT INTO categories(game, name, nexus_id, nexus_name, renamed, kind)
                         VALUES (?1, ?2, ?3, ?4, 0, 'nexus')",
                        params![game.as_str(), name, i64::try_from(nexus_id).ok(), nexus_name],
                    )?;
                }
                CategoryEdit::Refresh { id, name, nexus_name, renamed } => {
                    tx.execute(
                        "UPDATE categories SET name = ?2, nexus_name = ?3, renamed = ?4 WHERE id = ?1",
                        params![id, name, nexus_name, i64::from(renamed)],
                    )?;
                }
            }
        }
        tx.commit()?;
        self.categories(game)
    }

    fn reject_duplicate_name(&self, game: &GameId, except: Option<CategoryId>, name: &str) -> Result<()> {
        if self.categories(game)?.iter().any(|category| {
            Some(category.id) != except && category.name.eq_ignore_ascii_case(name)
        }) {
            return Err(Error::Other(format!("There's already a category named {name}.")));
        }
        Ok(())
    }

    fn insert_category(
        &self,
        game: &GameId,
        name: &str,
        nexus_id: Option<u64>,
        nexus_name: Option<&str>,
        renamed: bool,
        kind: CategoryKind,
    ) -> Result<Category> {
        self.conn.execute(
            "INSERT INTO categories(game, name, nexus_id, nexus_name, renamed, kind)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                game.as_str(),
                name,
                nexus_id.and_then(|id| i64::try_from(id).ok()),
                nexus_name,
                i64::from(renamed),
                kind_str(kind),
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.category_by_id(id)?.ok_or_else(|| Error::NotFound(format!("category {id}")))
    }

    pub fn mod_counts(&self, game: &GameId, profile: Option<ProfileId>) -> Result<(u64, u64)> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*), COUNT(pm.mod_id)
             FROM mods m
             LEFT JOIN profile_mods pm ON pm.mod_id = m.id AND pm.profile = ?2 AND pm.enabled = 1
             WHERE m.game = ?1",
            params![game.as_str(), profile],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    // ---- profiles -------------------------------------------------------

    pub fn create_profile(&self, game: &GameId, name: &str) -> Result<Profile> {
        // The profile row and the id high-water mark land together or not at all.
        let tx = self.conn.unchecked_transaction()?;
        let profile = Self::insert_profile(&tx, game, name, false, false)?;
        tx.commit()?;
        Ok(profile)
    }

    /// SQLite hands a deleted profile's id to the next new row. Settings and
    /// files are keyed by profile id, so ids are never reused: a high-water
    /// mark in `settings` remembers the largest id ever issued.
    fn insert_profile(
        conn: &Connection,
        game: &GameId,
        name: &str,
        separate_inis: bool,
        local_saves: bool,
    ) -> Result<Profile> {
        let used: Option<String> =
            conn.query_row("SELECT value FROM settings WHERE key = ?1", [PROFILE_ID_HIGH_WATER], |r| r.get(0)).optional()?;
        let used: ProfileId = used.and_then(|v| v.parse().ok()).unwrap_or(0);
        let max: ProfileId = conn.query_row("SELECT COALESCE(MAX(id), 0) FROM profiles", [], |r| r.get(0))?;
        let id = used.max(max) + 1;
        conn.execute(
            "INSERT INTO profiles(id, game, name, separate_inis, local_saves) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![id, game.as_str(), name, separate_inis, local_saves],
        )?;
        conn.execute(
            "INSERT INTO settings(key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![PROFILE_ID_HIGH_WATER, id.to_string()],
        )?;
        Ok(Profile { id, game: game.clone(), name: name.into(), separate_inis, local_saves })
    }

    /// A new profile with the same mods on, in the same order, plus copies of
    /// the per-profile settings `keys` names (load orders and the like).
    pub fn duplicate_profile(
        &mut self,
        from: ProfileId,
        game: &GameId,
        name: &str,
        keys: impl Fn(ProfileId) -> Vec<String>,
    ) -> Result<Profile> {
        let tx = self.conn.transaction()?;
        let (separate_inis, local_saves) = tx
            .query_row(
                "SELECT separate_inis, local_saves FROM profiles WHERE id = ?1 AND game = ?2",
                params![from, game.as_str()],
                |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
            )
            .optional()?
            .ok_or_else(|| Error::NotFound(format!("profile {from}")))?;
        let copy = Self::insert_profile(&tx, game, name, separate_inis, local_saves)?;
        let id = copy.id;
        tx.execute(
            "INSERT INTO profile_mods(profile, mod_id, enabled, priority)
             SELECT ?2, mod_id, enabled, priority FROM profile_mods WHERE profile = ?1",
            params![from, id],
        )?;
        for (source, copy) in keys(from).into_iter().zip(keys(id)) {
            tx.execute(
                "INSERT INTO settings(key, value) SELECT ?2, value FROM settings WHERE key = ?1
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![source, copy],
            )?;
        }
        tx.commit()?;
        Ok(copy)
    }

    pub fn profiles(&self, game: &GameId) -> Result<Vec<Profile>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, separate_inis, local_saves FROM profiles WHERE game = ?1 ORDER BY id",
        )?;
        let rows = stmt.query_map([game.as_str()], |r| {
            Ok(Profile {
                id: r.get(0)?,
                game: game.clone(),
                name: r.get(1)?,
                separate_inis: r.get::<_, i64>(2)? != 0,
                local_saves: r.get::<_, i64>(3)? != 0,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_profile_separate_inis(&self, id: ProfileId, enabled: bool) -> Result<()> {
        self.conn.execute(
            "UPDATE profiles SET separate_inis = ?2 WHERE id = ?1",
            params![id, enabled],
        )?;
        Ok(())
    }

    pub fn set_profile_local_saves(&self, id: ProfileId, enabled: bool) -> Result<()> {
        self.conn.execute("UPDATE profiles SET local_saves = ?2 WHERE id = ?1", params![id, enabled])?;
        Ok(())
    }

    pub fn rename_profile(&self, id: ProfileId, name: &str) -> Result<()> {
        self.conn.execute("UPDATE profiles SET name = ?2 WHERE id = ?1", params![id, name])?;
        Ok(())
    }

    /// Deletes a profile, its mod choices and the per-profile settings `keys`
    /// names, all or nothing. Installed mods are shared and stay.
    pub fn delete_profile(&mut self, id: ProfileId, keys: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for key in keys {
            tx.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        }
        tx.execute("DELETE FROM profiles WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(())
    }

    /// Mods in a profile, highest priority last (deploy order).
    pub fn profile_mods(&self, profile: ProfileId) -> Result<Vec<ProfileMod>> {
        let mut stmt = self.conn.prepare(
            "SELECT profile, mod_id, enabled, priority FROM profile_mods
             WHERE profile = ?1 ORDER BY priority ASC",
        )?;
        let rows = stmt.query_map([profile], |r| {
            Ok(ProfileMod {
                profile: r.get(0)?,
                mod_id: r.get(1)?,
                enabled: r.get(2)?,
                priority: r.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_profile_mod(&self, pm: &ProfileMod) -> Result<()> {
        self.conn.execute(
            "INSERT INTO profile_mods(profile, mod_id, enabled, priority) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(profile, mod_id) DO UPDATE SET enabled = excluded.enabled,
               priority = excluded.priority",
            params![pm.profile, pm.mod_id, pm.enabled, pm.priority],
        )?;
        Ok(())
    }

    /// Turns the given mods on or off in one profile, in one transaction.
    /// Returns how many rows changed. Mods not in the profile are skipped.
    pub fn set_profile_enabled(&mut self, profile: ProfileId, mods: &[ModId], enabled: bool) -> Result<usize> {
        let tx = self.conn.transaction()?;
        let changed = Self::update_profile_enabled(&tx, profile, mods, enabled)?;
        tx.commit()?;
        Ok(changed)
    }

    fn update_profile_enabled(conn: &Connection, profile: ProfileId, mods: &[ModId], enabled: bool) -> Result<usize> {
        let mut update = conn.prepare(
            "UPDATE profile_mods SET enabled = ?3 WHERE profile = ?1 AND mod_id = ?2 AND enabled <> ?3",
        )?;
        let mut changed = 0;
        for mod_id in mods {
            changed += update.execute(params![profile, mod_id, enabled])?;
        }
        Ok(changed)
    }

    /// Rewrites priorities so `order[0]` is lowest and `order[last]` highest.
    pub fn reorder_profile(&mut self, profile: ProfileId, order: &[ModId]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for (i, mod_id) in order.iter().enumerate() {
            tx.execute(
                "UPDATE profile_mods SET priority = ?3 WHERE profile = ?1 AND mod_id = ?2",
                params![profile, mod_id, i as i64],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn insert_authored(&self, row: &NewAuthored) -> Result<AuthoredCollection> {
        self.conn.execute(
            "INSERT INTO authored_collections(
                game, name, summary, version, image_path, revision, draft_json, created_at, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                row.game.as_str(),
                row.name,
                row.summary,
                row.version,
                row.image_path,
                row.revision,
                row.draft_json,
                row.updated_at,
            ],
        )?;
        self.authored_by_id(self.conn.last_insert_rowid())?
            .ok_or_else(|| Error::NotFound("authored collection".into()))
    }

    pub fn update_authored(&self, row: &AuthoredCollection) -> Result<AuthoredCollection> {
        let changed = self.conn.execute(
            "UPDATE authored_collections
             SET name = ?2, summary = ?3, version = ?4, image_path = ?5,
                 revision = ?6, draft_json = ?7, updated_at = ?8
             WHERE id = ?1",
            params![
                row.id,
                row.name,
                row.summary,
                row.version,
                row.image_path,
                row.revision,
                row.draft_json,
                row.updated_at,
            ],
        )?;
        if changed == 0 {
            return Err(Error::NotFound(format!("authored collection {}", row.id)));
        }
        Ok(row.clone())
    }

    /// Removes a collection that was inserted before its archive could be written.
    pub fn delete_authored(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM authored_collections WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn authored_by_id(&self, id: i64) -> Result<Option<AuthoredCollection>> {
        self.conn
            .query_row(
                "SELECT id, game, name, summary, version, image_path, revision, draft_json, created_at, updated_at
                 FROM authored_collections WHERE id = ?1",
                [id],
                map_authored,
            )
            .optional()
            .map_err(Error::from)
    }

    pub fn authored_collections(&self, game: &GameId) -> Result<Vec<AuthoredCollection>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, game, name, summary, version, image_path, revision, draft_json, created_at, updated_at
             FROM authored_collections WHERE game = ?1 ORDER BY updated_at DESC, id DESC",
        )?;
        let rows = stmt.query_map([game.as_str()], map_authored)?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    pub fn add_authored_export(&self, collection_id: i64, revision: i64, path: &str, created_at: i64) -> Result<()> {
        self.conn.execute(
            "INSERT INTO authored_exports(collection_id, revision, path, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![collection_id, revision, path, created_at],
        )?;
        Ok(())
    }

    pub fn authored_exports(&self, collection_id: i64) -> Result<Vec<AuthoredExport>> {
        let mut stmt = self.conn.prepare(
            "SELECT collection_id, revision, path, created_at FROM authored_exports
             WHERE collection_id = ?1 ORDER BY revision ASC",
        )?;
        let rows = stmt.query_map([collection_id], |row| {
            Ok(AuthoredExport {
                collection_id: row.get(0)?,
                revision: row.get(1)?,
                path: row.get(2)?,
                created_at: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
    }

    /// Next priority value (above all existing) for a profile.
    pub fn next_priority(&self, profile: ProfileId) -> Result<i64> {
        Ok(self.conn.query_row(
            "SELECT COALESCE(MAX(priority) + 1, 0) FROM profile_mods WHERE profile = ?1",
            [profile],
            |r| r.get(0),
        )?)
    }
}

fn ensure_profile_column(conn: &Connection, name: &str) -> Result<()> {
    let mut stmt = conn.prepare("PRAGMA table_info(profiles)")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let column: String = row.get(1)?;
        if column.eq_ignore_ascii_case(name) {
            return Ok(());
        }
    }
    let ddl = format!("ALTER TABLE profiles ADD COLUMN {name} INTEGER NOT NULL DEFAULT 0");
    conn.execute(&ddl, [])?;
    Ok(())
}

const MOD_SELECT: &str =
    "SELECT id, game, name, version, author, source, staging_dir, target, installed_at, category_id FROM mods";

type ModRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    String,
    i64,
    Option<i64>,
);

fn map_mod_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<ModRow> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
    ))
}

fn finish_mod_row(row: ModRow) -> Result<ModRecord> {
    let (id, game, name, version, author, source, staging, target, installed_at, category_id) = row;
    Ok(ModRecord {
        id,
        game: GameId(game),
        name,
        version,
        author,
        source: source.map(|s| serde_json::from_str(&s)).transpose()?,
        staging_dir: PathBuf::from(staging),
        target: serde_json::from_str(&target)?,
        installed_at,
        category_id,
    })
}

fn map_category(row: &rusqlite::Row<'_>) -> rusqlite::Result<Category> {
    let nexus_id: Option<i64> = row.get(3)?;
    let kind: String = row.get(6)?;
    Ok(Category {
        id: row.get(0)?,
        game: GameId(row.get(1)?),
        name: row.get(2)?,
        nexus_id: nexus_id.and_then(|id| u64::try_from(id).ok()),
        nexus_name: row.get(4)?,
        renamed: row.get::<_, i64>(5)? != 0,
        kind: match kind.as_str() {
            "nexus" => CategoryKind::Nexus,
            "uncategorized" => CategoryKind::Uncategorized,
            _ => CategoryKind::User,
        },
    })
}

fn kind_str(kind: CategoryKind) -> &'static str {
    match kind {
        CategoryKind::Nexus => "nexus",
        CategoryKind::User => "user",
        CategoryKind::Uncategorized => "uncategorized",
    }
}

fn source_is_nexus(source: &Option<ModSource>) -> bool {
    matches!(source, Some(ModSource::Nexus(_)))
}

fn has_column(conn: &Connection, table: &str, column: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in names {
        if name?.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn ensure_authored(conn: &Connection) -> Result<()> {
    conn.execute_batch(AUTHORED_SCHEMA)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 5 {
        conn.pragma_update(None, "user_version", 5i64)?;
    }
    Ok(())
}

fn map_authored(row: &rusqlite::Row<'_>) -> rusqlite::Result<AuthoredCollection> {
    Ok(AuthoredCollection {
        id: row.get(0)?,
        game: GameId(row.get(1)?),
        name: row.get(2)?,
        summary: row.get(3)?,
        version: row.get(4)?,
        image_path: row.get(5)?,
        revision: row.get(6)?,
        draft_json: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
    })
}

fn ensure_categories(conn: &Connection) -> Result<()> {
    conn.execute_batch(CATEGORY_SCHEMA)?;
    if !has_column(conn, "mods", "category_id")? {
        conn.execute(
            "ALTER TABLE mods ADD COLUMN category_id INTEGER REFERENCES categories(id) ON DELETE SET NULL",
            [],
        )?;
    }
    backfill_local_categories(conn)?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version < 4 {
        conn.pragma_update(None, "user_version", 4i64)?;
    }
    Ok(())
}

/// Gives every already-installed non-Nexus mod an Uncategorized category.
/// Nexus mods stay unset so the rate-limited backfill can look them up.
fn backfill_local_categories(conn: &Connection) -> Result<()> {
    let games: Vec<String> = {
        let mut stmt = conn.prepare(
            "SELECT DISTINCT game FROM mods WHERE category_id IS NULL
             AND (source IS NULL OR instr(source, '\"kind\":\"nexus\"') = 0)",
        )?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };
    for game in games {
        let id = uncategorized_id(conn, &game)?;
        conn.execute(
            "UPDATE mods SET category_id = ?1
             WHERE game = ?2 AND category_id IS NULL
               AND (source IS NULL OR instr(source, '\"kind\":\"nexus\"') = 0)",
            params![id, game],
        )?;
    }
    Ok(())
}

fn uncategorized_id(conn: &Connection, game: &str) -> Result<i64> {
    if let Some(id) = conn
        .query_row(
            "SELECT id FROM categories WHERE game = ?1 AND kind = 'uncategorized'",
            [game],
            |row| row.get(0),
        )
        .optional()?
    {
        return Ok(id);
    }
    conn.execute(
        "INSERT INTO categories(game, name, renamed, kind) VALUES (?1, ?2, 0, 'uncategorized')",
        params![game, UNCATEGORIZED_NAME],
    )?;
    Ok(conn.last_insert_rowid())
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_flags_are_added_even_when_another_migration_raised_the_version() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.execute_batch(MIGRATION_2).unwrap();
        conn.execute_batch(MIGRATION_3).unwrap();
        conn.pragma_update(None, "user_version", 4).unwrap();
        let store = Store::init(conn).unwrap();
        let game = GameId::new("skyrimse");
        let profile = store.create_profile(&game, "Default").unwrap();
        assert!(!profile.separate_inis);
        assert!(!profile.local_saves);
        store.set_profile_separate_inis(profile.id, true).unwrap();
        store.set_profile_local_saves(profile.id, true).unwrap();
        let again = store.profiles(&game).unwrap();
        assert!(again[0].separate_inis && again[0].local_saves);
    }

    #[test]
    fn collection_membership_migrates_and_stays_with_the_installed_mod() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.execute_batch(MIGRATION_2).unwrap();
        let store = Store::init(conn).unwrap();
        let game = GameId::new("cyberpunk2077");
        let profile = store.create_profile(&game, "Default").unwrap();
        let new_mod = NewMod {
            game,
            name: "Example Mod".into(),
            version: Some("1.0".into()),
            author: None,
            source: None,
            staging_dir: "mods/example".into(),
            target: DeployTarget::ModDir,
            installed_at: 1,
            category_id: None,
        };
        let collection = CollectionMembership {
            slug: Some("example".into()),
            revision: Some(2),
            name: "Example Collection".into(),
            tested_version: Some("1.0".into()),
        };

        // A missing active profile rolls back the mod and its membership together.
        assert!(store.insert_mod_for_profiles::<String>(&new_mod, -1, None, Some(&collection)).is_err());
        assert!(store.mods_for_game(&new_mod.game).unwrap().is_empty());

        let (mut record, row) = store
            .insert_mod_for_profiles::<String>(&new_mod, profile.id, None, Some(&collection))
            .unwrap();
        assert!(row.enabled);
        assert_eq!(store.collection_membership(record.id).unwrap().as_ref(), Some(&collection));
        let mut fallback = collection.clone();
        fallback.name = "a collection".into();
        store.backfill_collection_memberships(&[(record.id, fallback)]).unwrap();
        record.version = Some("2.0".into());
        store.replace_mod::<String>(&record, None).unwrap();
        assert_eq!(store.collection_membership(record.id).unwrap(), Some(collection));
        store.delete_mod(record.id).unwrap();
        assert_eq!(store.collection_membership(record.id).unwrap(), None);
    }

    #[test]
    fn collection_mods_list_by_game_and_follow_the_mod() {
        let store = Store::open_in_memory().unwrap();
        let install = |game: &str, name: &str| store.insert_mod(&NewMod {
            game: GameId::new(game),
            name: name.into(),
            version: Some("1.0".into()),
            author: None,
            source: None,
            staging_dir: format!("mods/{name}").into(),
            target: DeployTarget::ModDir,
            installed_at: 1,
            category_id: None,
        }).unwrap().id;
        let armor = install("skyrimse", "Armor");
        let light = install("skyrimse", "Light");
        let other = install("fallout4", "Other");
        let essentials = CollectionMembership {
            slug: Some("essentials".into()),
            revision: Some(1),
            name: "Essentials".into(),
            tested_version: Some("1.0".into()),
        };
        store.backfill_collection_memberships(&[(armor, essentials.clone()), (other, essentials.clone())]).unwrap();
        let game = GameId::new("skyrimse");
        assert_eq!(store.collection_memberships_for_game(&game).unwrap(), [(armor, essentials.clone())]);

        // Two collections can use one mod; a later revision updates the row.
        store.record_collection_mods("essentials", "Essentials", Some(1), &[armor, light]).unwrap();
        store.record_collection_mods("lights", "Lights", Some(4), &[light]).unwrap();
        store.record_collection_mods("essentials", "Essentials", Some(2), &[light]).unwrap();
        let used = store.collection_mods_for_game(&game).unwrap();
        let pairs: Vec<_> = used.iter().map(|(id, c)| (*id, c.slug.clone().unwrap(), c.revision)).collect();
        assert_eq!(pairs, [
            (armor, "essentials".to_string(), Some(1)),
            (light, "essentials".to_string(), Some(2)),
            (light, "lights".to_string(), Some(4)),
        ]);

        // A kept mod moves to the collection that still uses it.
        let lights = CollectionMembership { slug: Some("lights".into()), revision: Some(4), name: "Lights".into(), tested_version: None };
        store.set_collection_membership(armor, &lights).unwrap();
        assert_eq!(store.collection_membership(armor).unwrap(), Some(lights));
        store.forget_collection_mods("essentials").unwrap();
        assert_eq!(store.collection_mods_for_game(&game).unwrap().len(), 1);
        store.delete_mod(light).unwrap();
        assert!(store.collection_mods_for_game(&game).unwrap().is_empty());
    }

    #[test]
    fn mods_profiles_roundtrip() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let m = s
            .insert_mod(&NewMod {
                game: game.clone(),
                name: "SkyUI".into(),
                version: Some("5.2".into()),
                author: None,
                source: Some(ModSource::Nexus(crate::NexusRef {
                    domain: "skyrimspecialedition".into(),
                    mod_id: 12604,
                    file_id: Some(1),
                })),
                staging_dir: "C:/mods/skyui".into(),
                target: DeployTarget::ModDir,
                installed_at: 1,
                category_id: None,
            })
            .unwrap();
        let p = s.create_profile(&game, "Default").unwrap();
        s.set_profile_mod(&ProfileMod { profile: p.id, mod_id: m.id, enabled: true, priority: 0 })
            .unwrap();
        assert_eq!(s.next_priority(p.id).unwrap(), 1);
        s.reorder_profile(p.id, &[m.id]).unwrap();
        assert_eq!(s.profile_mods(p.id).unwrap().len(), 1);
        assert_eq!(s.mods_for_game(&game).unwrap()[0], m);
        assert!(m.category_id.is_none(), "a nexus mod waits for the backfill");
        s.delete_mod(m.id).unwrap();
        assert!(s.profile_mods(p.id).unwrap().is_empty(), "cascade");
        s.set_setting("nexus.api_key", &"abc").unwrap();
        assert_eq!(s.get_setting::<String>("nexus.api_key").unwrap().as_deref(), Some("abc"));
        assert!(s.settings().unwrap().iter().any(|(key, _)| key == "nexus.api_key"));
    }

    #[test]
    fn migration_assigns_local_mods_and_leaves_nexus_mods_pending() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.execute_batch(MIGRATION_2).unwrap();
        conn.execute_batch(MIGRATION_3).unwrap();
        let nexus = serde_json::to_string(&ModSource::Nexus(crate::NexusRef {
            domain: "skyrimspecialedition".into(),
            mod_id: 1,
            file_id: Some(2),
        }))
        .unwrap();
        let archive = serde_json::to_string(&ModSource::Archive { path: "local.zip".into() }).unwrap();
        for (name, source) in [("SkyUI", Some(nexus)), ("Local", Some(archive)), ("Plain", None)] {
            conn.execute(
                "INSERT INTO mods(game, name, version, author, source, staging_dir, target, installed_at)
                 VALUES ('skyrimse', ?1, NULL, NULL, ?2, ?1, '\"mod_dir\"', 1)",
                params![name, source],
            )
            .unwrap();
        }
        let version_before: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version_before, 3);

        let store = Store::init(conn).unwrap();
        let mods = store.mods_for_game(&GameId::new("skyrimse")).unwrap();
        let by_name = |name: &str| mods.iter().find(|mod_record| mod_record.name == name).unwrap();
        assert_eq!(by_name("SkyUI").category_id, None);
        let local = by_name("Local").category_id.unwrap();
        let plain = by_name("Plain").category_id.unwrap();
        assert_eq!(local, plain);
        let category = store.category_by_id(local).unwrap().unwrap();
        assert_eq!(category.kind, CategoryKind::Uncategorized);
        assert_eq!(category.name, UNCATEGORIZED_NAME);
        assert!(store.mods_pending_category(&GameId::new("skyrimse")).unwrap().iter().all(|mod_record| mod_record.name == "SkyUI"));

        let version: i64 = store.conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 5);
        // Opening again does not duplicate Uncategorized or move the Nexus mod.
        let again = Store::init(store.conn).unwrap();
        assert_eq!(
            again.categories(&GameId::new("skyrimse")).unwrap().iter().filter(|category| category.kind == CategoryKind::Uncategorized).count(),
            1
        );
        assert_eq!(again.mods_pending_category(&GameId::new("skyrimse")).unwrap().len(), 1);
    }

    #[test]
    fn deleting_a_category_moves_its_mods_to_uncategorized() {
        let store = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let synced = store
            .sync_categories(&game, &[RemoteCategory { nexus_id: 29, name: "Armour".into() }])
            .unwrap();
        let armour = synced.iter().find(|category| category.nexus_id == Some(29)).unwrap().id;
        let mine = store.create_user_category(&game, "My tweaks").unwrap().id;
        let add = |name: &str, category| {
            store
                .insert_mod(&NewMod {
                    game: game.clone(),
                    name: name.into(),
                    version: None,
                    author: None,
                    source: Some(ModSource::Nexus(crate::NexusRef {
                        domain: "skyrimspecialedition".into(),
                        mod_id: 1,
                        file_id: Some(1),
                    })),
                    staging_dir: format!("mods/{name}").into(),
                    target: DeployTarget::ModDir,
                    installed_at: 1,
                    category_id: Some(category),
                })
                .unwrap()
                .id
        };
        let tweak = add("Tweak", mine);
        let armor = add("Armor", armour);

        assert!(store.delete_user_category(armour).is_err(), "Nexus categories come back on refresh");
        assert!(store.delete_user_category(store.ensure_uncategorized(&game).unwrap().id).is_err());
        assert_eq!(store.delete_user_category(mine).unwrap(), 1);

        let uncategorized = store.ensure_uncategorized(&game).unwrap().id;
        assert_eq!(store.mod_by_id(tweak).unwrap().unwrap().category_id, Some(uncategorized));
        assert_eq!(store.mod_by_id(armor).unwrap().unwrap().category_id, Some(armour));
        assert!(store.mods_pending_category(&game).unwrap().is_empty(), "moved mods are not looked up again");
        assert!(store.categories(&game).unwrap().iter().all(|category| category.id != mine));
        assert!(store.delete_user_category(mine).is_err());
    }

    #[test]
    fn rename_survives_a_category_refresh_and_reassignment_ends_the_backfill() {
        let store = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let synced = store
            .sync_categories(
                &game,
                &[RemoteCategory { nexus_id: 29, name: "Armour".into() }],
            )
            .unwrap();
        let armour = synced.iter().find(|category| category.nexus_id == Some(29)).unwrap();
        let renamed = store.rename_category(armour.id, "Clothing").unwrap();
        assert!(renamed.renamed);
        let custom = store.create_user_category(&game, "My tweaks").unwrap();
        assert!(store.create_user_category(&game, " clothing ").is_err());

        let refreshed = store
            .sync_categories(
                &game,
                &[
                    RemoteCategory { nexus_id: 29, name: "Armor".into() },
                    RemoteCategory { nexus_id: 30, name: "Magic".into() },
                ],
            )
            .unwrap();
        let clothing = refreshed.iter().find(|category| category.id == renamed.id).unwrap();
        assert_eq!(clothing.name, "Clothing");
        assert_eq!(clothing.nexus_name.as_deref(), Some("Armor"));
        assert!(refreshed.iter().any(|category| category.name == "Magic"));
        assert!(refreshed.iter().any(|category| category.id == custom.id));

        let pending = store
            .insert_mod(&NewMod {
                game: game.clone(),
                name: "SkyUI".into(),
                version: None,
                author: None,
                source: Some(ModSource::Nexus(crate::NexusRef {
                    domain: "skyrimspecialedition".into(),
                    mod_id: 12604,
                    file_id: Some(1),
                })),
                staging_dir: "mods/skyui".into(),
                target: DeployTarget::ModDir,
                installed_at: 1,
                category_id: None,
            })
            .unwrap();
        assert!(pending.category_id.is_none());
        let mapped = crate::category_for_mod(&refreshed, Some(29)).unwrap();
        store.set_mods_category(&[pending.id], mapped).unwrap();
        assert!(store.mods_pending_category(&game).unwrap().is_empty());
        assert_eq!(store.mod_by_id(pending.id).unwrap().unwrap().category_id, Some(mapped));

        let local = store
            .insert_mod(&NewMod {
                game,
                name: "Loose files".into(),
                version: None,
                author: None,
                source: Some(ModSource::Archive { path: "loose.zip".into() }),
                staging_dir: "mods/loose".into(),
                target: DeployTarget::ModDir,
                installed_at: 2,
                category_id: None,
            })
            .unwrap();
        assert_eq!(
            store.category_by_id(local.category_id.unwrap()).unwrap().unwrap().kind,
            CategoryKind::Uncategorized
        );
    }

    #[test]
    fn authored_collections_keep_revision_history_and_apply_beside_a_later_version() {
        let game = GameId::new("skyrimse");
        let store = Store::open_in_memory().unwrap();
        let created = store
            .insert_authored(&NewAuthored {
                game: game.clone(),
                name: "Riverhold".into(),
                summary: "Lights".into(),
                version: "1.0.0".into(),
                image_path: None,
                revision: 1,
                draft_json: r#"{"mods":[]}"#.into(),
                updated_at: 10,
            })
            .unwrap();
        store.add_authored_export(created.id, 1, "r1.zip", 10).unwrap();
        let mut next = created.clone();
        next.revision = 2;
        next.version = "1.1.0".into();
        next.draft_json = r#"{"mods":[{"modId":1}]}"#.into();
        next.updated_at = 20;
        store.update_authored(&next).unwrap();
        store.add_authored_export(created.id, 2, "r2.zip", 20).unwrap();
        let saved = store.authored_collections(&game).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].revision, 2);
        assert_eq!(saved[0].draft_json, next.draft_json);
        let exports = store.authored_exports(created.id).unwrap();
        assert_eq!(exports.iter().map(|row| row.revision).collect::<Vec<_>>(), [1, 2]);

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(MIGRATION_1).unwrap();
        conn.pragma_update(None, "user_version", 9i64).unwrap();
        let later = Store::init(conn).unwrap();
        let version: i64 = later.conn.query_row("PRAGMA user_version", [], |row| row.get(0)).unwrap();
        assert_eq!(version, 9);
        assert_eq!(later.authored_collections(&game).unwrap().len(), 0);
        let again = Store::init(later.conn).unwrap();
        assert_eq!(again.authored_collections(&game).unwrap().len(), 0);
    }

    fn profile_with_mods(s: &mut Store, game: &GameId) -> (Profile, Vec<ModId>) {
        let p = s.create_profile(game, "Main").unwrap();
        let ids: Vec<ModId> = ["A", "B", "C"]
            .into_iter()
            .map(|name| {
                let new = NewMod {
                    game: game.clone(),
                    name: name.into(),
                    version: None,
                    author: None,
                    source: None,
                    staging_dir: Path::new("mods").join(name),
                    target: DeployTarget::ModDir,
                    installed_at: 1,
                    category_id: None,
                };
                s.insert_mod_for_profiles::<()>(&new, p.id, None, None).unwrap().0.id
            })
            .collect();
        (p, ids)
    }

    #[test]
    fn deleted_profile_ids_are_never_reused() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let first = s.create_profile(&game, "First").unwrap();
        let last = s.create_profile(&game, "Last").unwrap();
        s.set_setting(&format!("order.{}", last.id), &vec!["old"]).unwrap();
        s.delete_profile(last.id, &[format!("order.{}", last.id)]).unwrap();
        let next = s.create_profile(&game, "Next").unwrap();
        assert!(next.id > last.id, "{} reused {}", next.id, last.id);
        let copy = s.duplicate_profile(first.id, &game, "Copy", |_| Vec::new()).unwrap();
        assert!(copy.id > next.id);
        assert_eq!(s.get_setting::<Vec<String>>(&format!("order.{}", last.id)).unwrap(), None);
    }

    #[test]
    fn a_profile_is_not_created_when_its_id_mark_cannot_be_saved() {
        let s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        s.conn
            .execute_batch(&format!(
                "CREATE TRIGGER refuse_mark BEFORE INSERT ON settings
                 WHEN NEW.key = '{PROFILE_ID_HIGH_WATER}'
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
            ))
            .unwrap();
        assert!(s.create_profile(&game, "Default").is_err());
        assert!(s.profiles(&game).unwrap().is_empty());
    }

    #[test]
    fn duplicate_copies_mod_choices_order_named_settings_and_flags() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let (p, ids) = profile_with_mods(&mut s, &game);
        s.set_profile_enabled(p.id, &[ids[1]], false).unwrap();
        s.reorder_profile(p.id, &[ids[2], ids[0], ids[1]]).unwrap();
        s.set_setting(&format!("order.{}", p.id), &vec!["x", "y"]).unwrap();
        s.set_setting(&format!("snapshot.{}", p.id), &1).unwrap();
        assert!(!p.separate_inis && !p.local_saves);
        s.set_profile_separate_inis(p.id, true).unwrap();
        s.set_profile_local_saves(p.id, true).unwrap();

        let copy = s.duplicate_profile(p.id, &game, "Copy", |id| vec![format!("order.{id}")]).unwrap();
        assert!(copy.separate_inis && copy.local_saves);
        let stored = s.profiles(&game).unwrap().into_iter().find(|p| p.id == copy.id).unwrap();
        assert!(stored.separate_inis && stored.local_saves);

        let rows = |s: &Store, profile| {
            s.profile_mods(profile).unwrap().into_iter().map(|r| (r.mod_id, r.enabled)).collect::<Vec<_>>()
        };
        assert_eq!(rows(&s, copy.id), rows(&s, p.id));
        assert_eq!(rows(&s, copy.id), [(ids[2], true), (ids[0], true), (ids[1], false)]);
        assert_eq!(s.get_setting::<Vec<String>>(&format!("order.{}", copy.id)).unwrap(), Some(vec!["x".into(), "y".into()]));
        assert_eq!(s.get_setting::<i32>(&format!("snapshot.{}", copy.id)).unwrap(), None);
        // The copy is independent of the original.
        s.set_profile_enabled(copy.id, &ids, false).unwrap();
        assert_eq!(rows(&s, p.id), [(ids[2], true), (ids[0], true), (ids[1], false)]);
    }

    #[test]
    fn deleting_a_profile_keeps_installed_mods_and_other_profiles() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let (p, ids) = profile_with_mods(&mut s, &game);
        let other = s.duplicate_profile(p.id, &game, "Other", |_| Vec::new()).unwrap();
        s.set_setting(&format!("order.{}", p.id), &1).unwrap();
        s.set_setting(&format!("order.{}", other.id), &2).unwrap();

        s.delete_profile(p.id, &[format!("order.{}", p.id)]).unwrap();

        assert_eq!(s.profiles(&game).unwrap().iter().map(|x| x.id).collect::<Vec<_>>(), [other.id]);
        assert!(s.profile_mods(p.id).unwrap().is_empty());
        assert_eq!(s.profile_mods(other.id).unwrap().len(), 3);
        for id in ids {
            assert!(s.mod_by_id(id).unwrap().is_some());
        }
        assert_eq!(s.get_setting::<i32>(&format!("order.{}", p.id)).unwrap(), None);
        assert_eq!(s.get_setting::<i32>(&format!("order.{}", other.id)).unwrap(), Some(2));
    }

    #[test]
    fn set_profile_enabled_switches_only_listed_mods_in_that_profile() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let mut ids = Vec::new();
        for name in ["A", "B", "C"] {
            let m = s
                .insert_mod(&NewMod {
                    game: game.clone(),
                    name: name.into(),
                    version: None,
                    author: None,
                    source: None,
                    staging_dir: format!("C:/mods/{name}").into(),
                    target: DeployTarget::ModDir,
                    installed_at: 1,
                     category_id: None,
                })
                .unwrap();
            ids.push(m.id);
        }
        let p = s.create_profile(&game, "Default").unwrap();
        let other = s.create_profile(&game, "Other").unwrap();
        for (i, id) in ids.iter().enumerate() {
            for profile in [p.id, other.id] {
                s.set_profile_mod(&ProfileMod { profile, mod_id: *id, enabled: i != 2, priority: i as i64 }).unwrap();
            }
        }
        // A and B are on, C was deliberately off. Turning A and B off changes 2 rows.
        assert_eq!(s.set_profile_enabled(p.id, &[ids[0], ids[1], ids[1], -1], false).unwrap(), 2);
        assert!(s.profile_mods(p.id).unwrap().iter().all(|row| !row.enabled));
        // The other profile is untouched.
        assert_eq!(s.profile_mods(other.id).unwrap().iter().filter(|row| row.enabled).count(), 2);
        // Restoring A and B leaves C off, and repeating changes nothing.
        assert_eq!(s.set_profile_enabled(p.id, &ids[..2], true).unwrap(), 2);
        assert_eq!(s.set_profile_enabled(p.id, &ids[..2], true).unwrap(), 0);
        let on: Vec<_> = s.profile_mods(p.id).unwrap().into_iter().filter(|row| row.enabled).map(|row| row.mod_id).collect();
        assert_eq!(on.len(), 2);
        assert!(!on.contains(&ids[2]));
    }

    #[test]
    fn finish_mod_removal_cascades_successes_and_only_disables_failures_in_the_active_profile() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let active = s.create_profile(&game, "Default").unwrap();
        let other = s.create_profile(&game, "Other").unwrap();
        let category = s.create_user_category(&game, "Examples").unwrap();
        let ids: Vec<_> = ["A", "B", "C"].into_iter().map(|name| {
            let new = NewMod {
                game: game.clone(),
                name: name.into(),
                version: None,
                author: None,
                source: None,
                staging_dir: Path::new("mods").join(name),
                target: DeployTarget::ModDir,
                installed_at: 1,
                category_id: Some(category.id),
            };
            s.insert_mod_for_profiles::<()>(&new, active.id, None, None).unwrap().0.id
        }).collect();
        s.set_profile_enabled(other.id, &ids, true).unwrap();

        s.finish_mod_removal(active.id, &ids[..2], &ids[2..]).unwrap();

        assert!(s.mod_by_id(ids[0]).unwrap().is_none());
        assert!(s.mod_by_id(ids[1]).unwrap().is_none());
        assert_eq!(s.mod_by_id(ids[2]).unwrap().unwrap().category_id, Some(category.id));
        assert_eq!(s.category_by_id(category.id).unwrap().unwrap().name, "Examples");
        for (profile, enabled) in [(active.id, false), (other.id, true)] {
            let rows = s.profile_mods(profile).unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].mod_id, ids[2]);
            assert_eq!(rows[0].enabled, enabled);
        }
    }
}
