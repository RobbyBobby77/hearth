use super::{DeployError, DeployMod, DeployPlan, Result, key};
use std::collections::HashMap;
use std::path::Path;

impl DeployPlan {
    /// Validate the actual conflict winners before adding optional priority
    /// prefixes. Renaming before conflict resolution would hide collisions.
    pub fn unreal_packages(&mut self, ordered: Option<&[DeployMod]>) -> Result<()> {
        let mut sets = HashMap::new();
        for file in &self.winners {
            let path = self.destination(file);
            let bit = match path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str()
            {
                "pak" => 1,
                "ucas" => 2,
                "utoc" => 4,
                _ => continue,
            };
            let stem = path.with_extension("");
            let (owner, mask, _) = sets.entry(key(&stem)).or_insert((file.mod_id, 0u8, stem));
            if *owner != file.mod_id {
                return Err(DeployError::UnrealSet(path));
            }
            *mask |= bit;
        }
        for (_, mask, path) in sets.into_values() {
            if !matches!(mask, 1 | 7) {
                return Err(DeployError::UnrealSet(path));
            }
        }
        let Some(mods) = ordered else { return Ok(()) };
        let ranks: HashMap<_, _> = mods
            .iter()
            .enumerate()
            .map(|(i, m)| (m.id, i + 1))
            .collect();
        for file in &mut self.winners {
            if !file
                .rel_path
                .parent()
                .and_then(Path::file_name)
                .is_some_and(|s| s.eq_ignore_ascii_case("~mods"))
                || !file.rel_path.extension().is_some_and(|ext| {
                    ["pak", "ucas", "utoc"]
                        .iter()
                        .any(|s| ext.eq_ignore_ascii_case(s))
                })
            {
                continue;
            }
            if let Some(rank) = ranks.get(&file.mod_id)
                && let Some(name) = file.rel_path.file_name().and_then(|s| s.to_str())
            {
                file.rel_path.set_file_name(format!("{rank:06}-{name}"));
            }
        }
        self.check_collisions()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DeployInput, DeployTarget, plan};
    use std::fs;

    #[test]
    fn order_whole_sets_only_after_picking_winners() {
        let dir = tempfile::tempdir().unwrap();
        let game_root = dir.path().join("game");
        fs::create_dir(&game_root).unwrap();
        let mut input = DeployInput {
            game_root,
            mod_dir: Default::default(),
            mods: vec![],
            generated: vec![],
        };
        for id in 1..=2 {
            let staging_dir = dir.path().join(id.to_string());
            let folder = staging_dir.join("Content/Paks/~mods");
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("Test.pak"), "").unwrap();
            if id == 1 {
                fs::write(folder.join("test.ucas"), "").unwrap();
                fs::write(folder.join("Test.utoc"), "").unwrap();
            }
            input.mods.push(DeployMod {
                id,
                name: id.to_string(),
                staging_dir,
                target: DeployTarget::GameRoot,
            });
        }
        assert!(matches!(
            plan(&input).unwrap().unreal_packages(None),
            Err(DeployError::UnrealSet(_))
        ));
        input.mods.reverse();
        let mut result = plan(&input).unwrap();
        result.unreal_packages(Some(&input.mods)).unwrap();
        assert_eq!(result.winners().len(), 3);
        assert!(result.winners().iter().all(|f| {
            f.rel_path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("000002-")
        }));
        assert!(
            result
                .conflict_destinations()
                .next()
                .unwrap()
                .1
                .ends_with("000002-Test.pak")
        );
    }
}
