//! Bounded reads of the single-player parts of a Bannerlord SubModule.xml.
use quick_xml::{Reader, events::Event};
use std::{io::Read, path::Path};

pub const BASE: [&str; 5] = [
    "Native",
    "SandBoxCore",
    "CustomBattle",
    "SandBox",
    "StoryMode",
];

pub fn reserved(id: &str) -> bool {
    BASE.iter()
        .chain(
            [
                "Multiplayer",
                "BirthAndDeath",
                "NavalDLC",
                "DedicatedCustomServer",
            ]
            .iter(),
        )
        .any(|name| id.eq_ignore_ascii_case(name))
}

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ModuleError {
    #[error(
        "Couldn't read a single-player SubModule.xml. Check the enabled modules and deploy again."
    )]
    Invalid,
    #[error("Two modules use {0}. Disable one of them and deploy again.")]
    Duplicate(String),
    #[error("{0} needs {1}. Install and enable the missing module, then deploy again.")]
    Missing(String, String),
    #[error("The module dependencies form a loop. Check the requirements for {0}.")]
    Cycle(String),
    #[error("There are too many modules to launch together. Disable some and try again.")]
    TooMany,
}

#[derive(Debug, Default)]
pub struct Module {
    pub id: String,
    pub needs: Vec<String>,
}

pub fn read(path: &Path) -> Result<Module, ModuleError> {
    const LIMIT: u64 = 512 * 1024;
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut buf))
        .map_err(|_| ModuleError::Invalid)?;
    if buf.len() > LIMIT as usize {
        return Err(ModuleError::Invalid);
    }
    parse(&buf).ok_or(ModuleError::Invalid)
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._- ".contains(&c))
        && id.trim_matches([' ', '.']) == id
}

fn parse(bytes: &[u8]) -> Option<Module> {
    let mut r = Reader::from_reader(bytes);
    r.config_mut().expand_empty_elements = true;
    let mut module = Module::default();
    let mut stack = Vec::new();
    let mut root = false;
    loop {
        match r.read_event().ok()? {
            Event::Start(e) => {
                let name = e.name().as_ref().to_vec();
                if stack.is_empty() {
                    if root || name != b"Module" {
                        return None;
                    }
                    root = true;
                }
                if stack.len() >= 48 {
                    return None;
                }
                let attr = |key: &[u8]| -> Option<String> {
                    let a = e.try_get_attribute(key).ok()??;
                    String::from_utf8(a.value.into_owned()).ok()
                };
                if stack.len() == 1 && name == b"Id" {
                    if !module.id.is_empty() {
                        return None;
                    }
                    module.id = attr(b"value")?;
                }
                if stack.len() == 1
                    && name == b"SingleplayerModule"
                    && attr(b"value")?.eq_ignore_ascii_case("false")
                {
                    return None;
                }
                if stack.len() == 2
                    && stack[1] == b"DependedModules"
                    && name == b"DependedModule"
                    && !attr(b"Optional").is_some_and(|s| s.eq_ignore_ascii_case("true"))
                {
                    let id = attr(b"Id")?;
                    if !valid(&id) || module.needs.len() >= 256 {
                        return None;
                    }
                    module.needs.push(id);
                }
                stack.push(name);
            }
            Event::End(_) => {
                stack.pop()?;
            }
            Event::DocType(_) => return None,
            Event::Eof => break,
            _ => {}
        }
    }
    (stack.is_empty() && valid(&module.id)).then_some(module)
}

/// Earlier entries win ties. Frameworks commonly loaded before Native go first.
pub fn order(mut modules: Vec<Module>) -> Result<Vec<String>, ModuleError> {
    if modules.len() > 512 {
        return Err(ModuleError::TooMany);
    }
    let frameworks = [
        "Bannerlord.Harmony",
        "Bannerlord.ButterLib",
        "Bannerlord.UIExtenderEx",
        "Bannerlord.MBOptionScreen",
    ];
    modules.sort_by_key(|m| {
        frameworks
            .iter()
            .position(|n| m.id.eq_ignore_ascii_case(n))
            .unwrap_or(frameworks.len())
    });
    let rows = modules
        .iter()
        .map(|m| (m.id.as_str(), m.needs.as_slice()))
        .collect::<Vec<_>>();
    let sorted = crate::dependencies::ordered(&rows).map_err(|err| match err {
        crate::dependencies::Problem::Missing(a, b) => ModuleError::Missing(a, b),
        crate::dependencies::Problem::Duplicate(id) => ModuleError::Duplicate(id),
        crate::dependencies::Problem::Cycle(id) => ModuleError::Cycle(id),
    })?;
    if sorted.iter().map(|id| id.len() + 1).sum::<usize>() > 24000 {
        return Err(ModuleError::TooMany);
    }
    Ok(sorted)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn required_dependencies_override_priority() {
        let m = parse(
            br#"<Module><Id value="A"/><DependedModules>
            <DependedModule Id="b"/><DependedModule Id="skip" Optional="true"/>
            </DependedModules></Module>"#,
        )
        .unwrap();
        let b = Module {
            id: "B".into(),
            ..Default::default()
        };
        assert_eq!(order(vec![m, b]).unwrap(), ["B", "A"]);
    }
    #[test]
    fn malformed_or_unsafe_identifiers_are_refused() {
        for content in [
            r#"<Module><Id value=".."/></Module>"#,
            r#"<Module><Id value="A*B"/></Module>"#,
            r#"<Module><Id value="A"/>"#,
            r#"<Module><Id value="A"/><SingleplayerModule value="false"/></Module>"#,
            r#"<!DOCTYPE Module><Module><Id value="A"/></Module>"#,
        ] {
            assert!(parse(content.as_bytes()).is_none());
        }
    }
}
