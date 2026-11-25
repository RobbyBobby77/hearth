//! SQLite persistence. One small database replaces Vortex's whole-state Redux
//! tree + LevelDB: rows are read and written individually, so nothing is ever
//! diffed or re-serialized wholesale.

use crate::game::{GameId, GameStore};
use crate::model::{DeployTarget, ModId, ModRecord, ModSource, Profile, ProfileId, ProfileMod};
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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
        self.conn.execute(
            "INSERT INTO mods(game, name, version, author, source, staging_dir, target, installed_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                m.game.as_str(),
                m.name,
                m.version,
                m.author,
                m.source.as_ref().map(serde_json::to_string).transpose()?,
                path_str(&m.staging_dir),
                serde_json::to_string(&m.target)?,
                m.installed_at,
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
        self.conn.execute(
            "INSERT INTO profiles(game, name) VALUES (?1, ?2)",
            params![game.as_str(), name],
        )?;
        Ok(Profile {
            id: self.conn.last_insert_rowid(),
            game: game.clone(),
            name: name.into(),
            separate_inis: false,
            local_saves: false,
        })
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

    pub fn delete_profile(&self, id: ProfileId) -> Result<()> {
        self.conn.execute("DELETE FROM profiles WHERE id = ?1", [id])?;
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
        let mut changed = 0;
        for mod_id in mods {
            changed += tx.execute(
                "UPDATE profile_mods SET enabled = ?3 WHERE profile = ?1 AND mod_id = ?2 AND enabled <> ?3",
                params![profile, mod_id, enabled],
            )?;
        }
        tx.commit()?;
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
    "SELECT id, game, name, version, author, source, staging_dir, target, installed_at FROM mods";

type ModRow = (i64, String, String, Option<String>, Option<String>, Option<String>, String, String, i64);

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
    ))
}

fn finish_mod_row(row: ModRow) -> Result<ModRecord> {
    let (id, game, name, version, author, source, staging, target, installed_at) = row;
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
    })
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
            })
            .unwrap();
        let p = s.create_profile(&game, "Default").unwrap();
        s.set_profile_mod(&ProfileMod { profile: p.id, mod_id: m.id, enabled: true, priority: 0 })
            .unwrap();
        assert_eq!(s.next_priority(p.id).unwrap(), 1);
        s.reorder_profile(p.id, &[m.id]).unwrap();
        assert_eq!(s.profile_mods(p.id).unwrap().len(), 1);
        assert_eq!(s.mods_for_game(&game).unwrap()[0], m);
        s.delete_mod(m.id).unwrap();
        assert!(s.profile_mods(p.id).unwrap().is_empty(), "cascade");
        s.set_setting("nexus.api_key", &"abc").unwrap();
        assert_eq!(s.get_setting::<String>("nexus.api_key").unwrap().as_deref(), Some("abc"));
        assert!(s.settings().unwrap().iter().any(|(key, _)| key == "nexus.api_key"));
    }

    #[test]
    fn set_profile_enabled_switches_only_listed_mods_in_that_profile() {
        let mut s = Store::open_in_memory().unwrap();
        let game = GameId::new("skyrimse");
        let mut ids = Vec::new();
        for (i, name) in ["A", "B", "C"].iter().enumerate() {
            let m = s
                .insert_mod(&NewMod {
                    game: game.clone(),
                    name: (*name).into(),
                    version: None,
                    author: None,
                    source: None,
                    staging_dir: format!("C:/mods/{name}").into(),
                    target: DeployTarget::ModDir,
                    installed_at: 1,
                })
                .unwrap();
            ids.push(m.id);
            let _ = i;
        }
        let p = s.create_profile(&game, "Default").unwrap();
        let other = s.create_profile(&game, "Other").unwrap();
        for (i, id) in ids.iter().enumerate() {
            for profile in [p.id, other.id] {
                s.set_profile_mod(&ProfileMod { profile, mod_id: *id, enabled: i != 2, priority: i as i64 }).unwrap();
            }
        }
        // A and B are on, C was deliberately off. Turning A and B off changes 2 rows.
        assert_eq!(s.set_profile_enabled(p.id, &ids[..2], false).unwrap(), 2);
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
}
