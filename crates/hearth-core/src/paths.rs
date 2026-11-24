use crate::game::GameId;
use crate::{Error, Result};
use std::path::{Path, PathBuf};

/// Filesystem layout for Hearth's own data.
///
/// Staging folders hold installed mods; hardlink deployment needs them on the
/// same volume as the game, so each game's staging root is overridable.
#[derive(Debug, Clone)]
pub struct AppPaths {
    pub root: PathBuf,
}

impl AppPaths {
    /// `%APPDATA%\Hearth` on Windows.
    pub fn default_root() -> Result<Self> {
        let base = dirs::data_dir().ok_or_else(|| Error::Other("no data directory".into()))?;
        Ok(Self { root: base.join("Hearth") })
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn database(&self) -> PathBuf {
        self.root.join("hearth.db")
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    pub fn downloads(&self, game: &GameId) -> PathBuf {
        self.root.join("downloads").join(game.as_str())
    }
    pub fn default_staging(&self, game: &GameId) -> PathBuf {
        self.root.join("mods").join(game.as_str())
    }
    pub fn deploy_manifests(&self) -> PathBuf {
        self.root.join("deployments")
    }
    pub fn backups(&self, game: &GameId) -> PathBuf {
        self.root.join("backups").join(game.as_str())
    }
    pub fn temp(&self) -> PathBuf {
        self.root.join("tmp")
    }

    pub fn ensure(&self, dir: &Path) -> Result<()> {
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))
    }
}
