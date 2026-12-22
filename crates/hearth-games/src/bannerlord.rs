//! Form a single-player launch without changing LauncherData.xml or enabling
//! arbitrary modules found in the game folder.
use crate::{GameError, game_path};
use hearth_core::bannerlord::{self, ModuleError};
use std::path::Path;

pub fn order<'a>(
    root: &Path,
    enabled: impl Iterator<Item = &'a Path>,
) -> Result<Vec<String>, ModuleError> {
    let modules = game_path(root, "Modules");
    let mut all = Vec::new();
    for name in bannerlord::BASE {
        let module = bannerlord::read(&game_path(&modules, format!("{name}/SubModule.xml")))?;
        if !module.id.eq_ignore_ascii_case(name) {
            return Err(ModuleError::Invalid);
        }
        all.push(module);
    }
    for staging in enabled {
        let mut dirs = Vec::new();
        for entry in game_path(staging, "Modules")
            .read_dir()
            .map_err(|_| ModuleError::Invalid)?
        {
            let entry = entry.map_err(|_| ModuleError::Invalid)?;
            if !entry.file_type().is_ok_and(|t| t.is_dir()) {
                return Err(ModuleError::Invalid);
            }
            dirs.push(entry.file_name());
            if dirs.len() + all.len() > 512 {
                return Err(ModuleError::TooMany);
            }
        }
        if dirs.is_empty() {
            return Err(ModuleError::Invalid);
        }
        dirs.sort();
        for name in dirs {
            let rel = Path::new(&name).join("SubModule.xml");
            let deployed = bannerlord::read(&game_path(&modules, &rel))?;
            let staged = bannerlord::read(&game_path(staging, Path::new("Modules").join(&rel)))?;
            if deployed.id != staged.id
                || deployed.needs != staged.needs
                || bannerlord::reserved(&deployed.id)
            {
                return Err(ModuleError::Invalid);
            }
            all.push(deployed);
        }
    }
    bannerlord::order(all)
}

#[cfg(any(not(target_os = "linux"), test))]
fn launch_args(order: &[String]) -> [String; 2] {
    [
        "/singleplayer".into(),
        format!("_MODULES_*{}*_MODULES_", order.join("*")),
    ]
}

#[cfg(not(target_os = "linux"))]
pub fn launch(root: &Path, order: &[String]) -> Result<u32, GameError> {
    let executable = game_path(root, "bin/Win64_Shipping_Client/Bannerlord.exe");
    let mut command = std::process::Command::new(&executable);
    command
        .current_dir(executable.parent().unwrap_or(root))
        .args(launch_args(order));
    crate::launch::spawn(&executable, &mut command)
}

#[cfg(target_os = "linux")]
pub fn launch(_: &Path, _: &[String]) -> Result<u32, GameError> {
    Err(GameError::NotSteamInstall)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn launch_keeps_the_entire_order_in_one_argument() {
        assert_eq!(
            launch_args(&["Native".into(), "Example Mod".into()]),
            ["/singleplayer", "_MODULES_*Native*Example Mod*_MODULES_"]
        );
    }

    fn write(root: &Path, id: &str) {
        let dir = root.join("Modules").join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("SubModule.xml"),
            format!(r#"<Module><Id value="{id}"/></Module>"#),
        )
        .unwrap();
    }
    #[test]
    fn only_enabled_modules_are_added_and_they_must_be_deployed() {
        let game = tempfile::tempdir().unwrap();
        let staged = tempfile::tempdir().unwrap();
        for name in bannerlord::BASE {
            write(game.path(), name);
        }
        write(game.path(), "Other");
        write(staged.path(), "Bannerlord.Harmony");
        assert!(order(game.path(), std::iter::once(staged.path())).is_err());
        write(game.path(), "Bannerlord.Harmony");
        let names = order(game.path(), std::iter::once(staged.path())).unwrap();
        assert_eq!(names[0], "Bannerlord.Harmony");
        assert_eq!(&names[1..], bannerlord::BASE);
    }
}
