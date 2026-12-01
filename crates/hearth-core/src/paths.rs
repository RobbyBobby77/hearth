use crate::game::GameId;
use crate::{Error, Result};
use std::path::{Path, PathBuf};

/// Resolve an existing Windows game path using its physical casing on Linux.
/// A missing component retains the requested spelling for a new file or folder.
pub fn game_path(root: &Path, relative: impl AsRef<Path>) -> PathBuf {
    #[cfg(not(target_os = "linux"))]
    return root.join(relative);
    #[cfg(target_os = "linux")]
    {
        let mut path = root.to_path_buf();
        for part in relative.as_ref().components() {
            let exact = path.join(part);
            if exact.symlink_metadata().is_err()
                && let Some(name) = part.as_os_str().to_str()
                && let Ok(entries) = path.read_dir()
            {
                let folded = name.to_lowercase();
                let mut matches = entries.flatten().map(|entry| entry.file_name()).filter(
                    |file| file.to_str().is_some_and(|file| file.to_lowercase() == folded),
                );
                if let Some(found) = matches.next()
                    && matches.next().is_none()
                {
                    path.push(found);
                    continue;
                }
            }
            path = exact;
        }
        path
    }
}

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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::game_path;

    #[test]
    fn resolves_game_directories_and_keeps_missing_file_names() {
        let root = tempfile::tempdir().unwrap();
        for (requested, physical) in [
            ("Phoenix/Content/Paks/~mods", "phoenix/CONTENT/paks/~Mods"),
            ("Game/modengine2", "game/ModEngine2"),
            ("natives", "NATIVES"),
        ] {
            let existing = root.path().join(physical);
            std::fs::create_dir_all(&existing).unwrap();
            assert_eq!(game_path(root.path(), requested), existing);
            assert_eq!(
                game_path(root.path(), format!("{requested}/NewFile")),
                existing.join("NewFile"),
            );
        }
    }
}
