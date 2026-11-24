use std::path::{Path, PathBuf};

pub fn mods_folder(documents: &Path, locale: Option<&str>) -> PathBuf {
    // https://github.com/Nexus-Mods/Vortex/blob/master/extensions/games/game-sims4/src/index.js
    let electronic_arts = documents.join("Electronic Arts");
    let preferred = match locale.unwrap_or_default().to_ascii_lowercase().as_str() {
        "de_de" => "Die Sims 4",
        "es_es" => "Los Sims 4",
        "fr_fr" => "Les\u{a0}Sims\u{a0}4",
        "nl_nl" => "De Sims 4",
        _ => "The Sims 4",
    };
    let candidates = [
        preferred,
        "The Sims 4",
        "Die Sims 4",
        "Los Sims 4",
        "Les\u{a0}Sims\u{a0}4",
        "Les Sims 4",
        "De Sims 4",
    ];
    let known = candidates
        .iter()
        .map(|name| electronic_arts.join(name))
        .find(|path| path.join("Options.ini").is_file() || path.join("Mods").is_dir());
    known
        .unwrap_or_else(|| electronic_arts.join(preferred))
        .join("Mods")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_an_existing_localized_folder_in_redirected_documents() {
        let temp = tempfile::tempdir().unwrap();
        let documents = temp.path().join("Redirected");
        let expected = documents.join("Electronic Arts/Les\u{a0}Sims\u{a0}4/Mods");
        std::fs::create_dir_all(&expected).unwrap();
        assert_eq!(mods_folder(&documents, None), expected);
        assert_eq!(mods_folder(&documents, Some("fr_FR")), expected);
    }
}
