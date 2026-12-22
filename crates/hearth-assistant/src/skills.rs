//! Guides the assistant opens when it needs them.
//!
//! They're written like other agent skills: a folder with a `SKILL.md` whose
//! front matter says what it's for. Only names and descriptions go into every
//! request. The guide itself is read with the `read_skill` tool, so a question
//! about load order doesn't pay for the game setup guide.

use std::sync::LazyLock;

pub struct Skill {
    pub name: &'static str,
    pub description: String,
    pub body: String,
    /// What the chat shows when the assistant opens it.
    pub label: &'static str,
}

pub fn skills() -> &'static [Skill] {
    SKILLS.as_slice()
}

pub fn find_skill(name: &str) -> Option<&'static Skill> {
    skills().iter().find(|skill| skill.name == name)
}

static SKILLS: LazyLock<Vec<Skill>> = LazyLock::new(|| {
    [
        ("fix-a-problem", "Read the troubleshooting guide", include_str!("../skills/fix-a-problem/SKILL.md")),
        ("game-setup", "Read the game setup guide", include_str!("../skills/game-setup/SKILL.md")),
    ]
    .into_iter()
    .filter_map(|(name, label, file)| {
        // Git may check these out with Windows line endings. The requests
        // have to be the same everywhere.
        let (description, body) = split(&file.replace("\r\n", "\n"))?;
        Some(Skill { name, description, body, label })
    })
    .collect()
});

/// The description from the front matter, and the text below it.
fn split(file: &str) -> Option<(String, String)> {
    let (front, body) = file.strip_prefix("---\n")?.split_once("\n---\n")?;
    let description = front.lines().find_map(|line| line.strip_prefix("description: "))?;
    Some((description.trim().to_string(), body.trim().to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{find_tool, tools};

    const FILES: [(&str, &str); 2] = [
        ("fix-a-problem", include_str!("../skills/fix-a-problem/SKILL.md")),
        ("game-setup", include_str!("../skills/game-setup/SKILL.md")),
    ];

    #[test]
    fn every_skill_file_is_complete() {
        assert_eq!(skills().len(), FILES.len());
        for (name, file) in FILES {
            let skill = find_skill(name).unwrap();
            assert!(file.replace("\r\n", "\n").starts_with(&format!("---\nname: {name}\n")), "{name}");
            // The format's own limits: agentskills.io/specification.
            assert!((1..=1024).contains(&skill.description.len()), "{name}");
            assert!(skill.description.contains("Use when"), "{name} doesn't say when to use it");
            assert!(skill.body.starts_with("# ") && !skill.body.contains('\r'), "{name}");
            // Small local models have little room to spare.
            assert!(skill.body.len() < 8_000, "{name} is {} bytes", skill.body.len());
        }
    }

    #[test]
    fn skills_only_mention_tools_that_exist() {
        let looks_like_a_tool = |word: &str| {
            tools().iter().any(|tool| tool.name.split('_').next() == word.split('_').next()) && word.contains('_')
        };
        for skill in skills() {
            let mentioned: Vec<&str> = skill.body.split('`').skip(1).step_by(2).filter(|word| looks_like_a_tool(word)).collect();
            assert!(!mentioned.is_empty(), "{}", skill.name);
            for word in mentioned {
                assert!(find_tool(word).is_some(), "{} mentions {word}", skill.name);
            }
        }
    }

    #[test]
    fn the_game_setup_guide_covers_every_layout_the_tool_accepts() {
        let schema = find_tool("propose_game_setup").unwrap().schema();
        let guide = &find_skill("game-setup").unwrap().body;
        for layout in schema["properties"]["layout"]["enum"].as_array().unwrap() {
            let row = format!("| `{}` |", layout.as_str().unwrap());
            assert!(guide.contains(&row), "{row}");
        }
    }

    #[test]
    fn a_file_without_front_matter_is_left_out() {
        assert!(split("# Just text").is_none());
        assert!(split("---\nname: x\n---\nbody").is_none());
        assert_eq!(split("---\ndescription: Hi\n---\n\nbody\n"), Some(("Hi".into(), "body".into())));
    }
}
