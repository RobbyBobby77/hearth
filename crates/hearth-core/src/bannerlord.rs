//! Bounded reads of the single-player parts of a Bannerlord SubModule.xml and
//! of the list its own launcher keeps in LauncherData.xml.
use quick_xml::{Reader, XmlVersion, events::Event};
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
                "FastMode",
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
    #[error(
        "{0} needs {1}, which is installed but not turned on in Bannerlord's own launcher. Open the launcher, turn it on and close it, then press Play again."
    )]
    TurnedOff(String, String),
    #[error("The module dependencies form a loop. Check the requirements for {0}.")]
    Cycle(String),
    #[error("There are too many modules to launch together. Disable some and try again.")]
    TooMany,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ModuleKind {
    #[default]
    Community,
    Official,
    /// Part of the game that a player can leave out, such as War Sails.
    OfficialOptional,
}

#[derive(Debug, Default)]
pub struct Module {
    pub id: String,
    pub name: String,
    pub needs: Vec<String>,
    pub kind: ModuleKind,
    pub default: bool,
    pub single_player: bool,
}

impl Module {
    /// Whether Bannerlord starts a module that its launcher hasn't listed yet.
    pub fn starts_on(&self) -> bool {
        match self.kind {
            ModuleKind::Official => true,
            ModuleKind::OfficialOptional => self.default,
            ModuleKind::Community => BASE.iter().any(|name| self.id.eq_ignore_ascii_case(name)),
        }
    }
}

/// Reads a module Hearth installs. Its id also names a folder, so it's strict.
pub fn read(path: &Path) -> Result<Module, ModuleError> {
    read_installed(path)
        .filter(installable)
        .ok_or(ModuleError::Invalid)
}

/// Reads a module the player got somewhere else, such as the Steam Workshop.
pub fn read_installed(path: &Path) -> Option<Module> {
    parse(&bounded(path, 512 * 1024)?)
}

/// The launcher's single-player modules in load order, and whether each is
/// turned on. `None` when the file is missing or can't be understood.
pub fn read_launcher(path: &Path) -> Option<Vec<(String, bool)>> {
    // The same file lists every mod DLL the launcher has checked.
    parse_launcher(&bounded(path, 8 * 1024 * 1024)?)
}

fn bounded(path: &Path, limit: u64) -> Option<Vec<u8>> {
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(limit + 1).read_to_end(&mut buf))
        .ok()?;
    (buf.len() as u64 <= limit).then_some(buf)
}

fn valid(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._- ".contains(&c))
        && id.trim_matches([' ', '.']) == id
}

fn installable(module: &Module) -> bool {
    module.single_player && valid(&module.id) && module.needs.iter().all(|id| valid(id))
}

/// An id that fits on Bannerlord's command line, where * separates modules.
fn launchable(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.trim() == id
        && !id.chars().any(|c| c.is_control() || matches!(c, '*' | '"'))
}

fn parse(bytes: &[u8]) -> Option<Module> {
    let mut r = Reader::from_reader(bytes);
    r.config_mut().expand_empty_elements = true;
    let decoder = r.decoder();
    let mut module = Module::default();
    // Each tag that says who the module is for. No tag means single-player.
    let mut single = Vec::new();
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
                    let value = a.decoded_and_normalized_value(XmlVersion::Implicit1_0, decoder);
                    Some(value.ok()?.into_owned())
                };
                let value = || attr(b"value").unwrap_or_default();
                let yes = || value().eq_ignore_ascii_case("true");
                if stack.len() == 1 {
                    match name.as_slice() {
                        b"Id" if !module.id.is_empty() => return None,
                        b"Id" => module.id = attr(b"value")?,
                        b"Name" => module.name = value(),
                        b"DefaultModule" => module.default = yes(),
                        b"Official" if yes() => module.kind = ModuleKind::Official,
                        b"ModuleType" => {
                            module.kind = match value().as_str() {
                                "Official" => ModuleKind::Official,
                                "OfficialOptional" => ModuleKind::OfficialOptional,
                                _ => module.kind,
                            }
                        }
                        b"ModuleCategory" => single.push(value().starts_with("Singleplayer")),
                        b"SingleplayerModule" => single.push(yes()),
                        b"MultiplayerModule" if yes() => single.push(false),
                        _ => {}
                    }
                }
                if stack.len() == 2
                    && stack[1] == b"DependedModules"
                    && name == b"DependedModule"
                    && !attr(b"Optional").is_some_and(|s| s.eq_ignore_ascii_case("true"))
                {
                    let id = attr(b"Id")?;
                    if !launchable(&id) || module.needs.len() >= 256 {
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
    module.single_player = single.is_empty() || single.contains(&true);
    (stack.is_empty() && launchable(&module.id)).then_some(module)
}

fn parse_launcher(bytes: &[u8]) -> Option<Vec<(String, bool)>> {
    const ENTRY: [&[u8]; 4] = [b"UserData", b"SingleplayerData", b"ModDatas", b"UserModData"];
    let mut r = Reader::from_reader(bytes);
    r.config_mut().expand_empty_elements = true;
    let mut stack: Vec<Vec<u8>> = Vec::new();
    let mut listed = Vec::new();
    let (mut text, mut id, mut on) = (String::new(), String::new(), false);
    loop {
        match r.read_event().ok()? {
            Event::Start(e) => {
                let name = e.name().as_ref().to_vec();
                if stack.is_empty() && name != ENTRY[0] || stack.len() >= 48 {
                    return None;
                }
                text.clear();
                stack.push(name);
            }
            Event::Text(e) => text.push_str(&e.xml_content(XmlVersion::Implicit1_0).ok()?),
            Event::GeneralRef(e) => {
                if let Some(c) = e.resolve_char_ref().ok()? {
                    text.push(c);
                } else {
                    text.push_str(quick_xml::escape::resolve_predefined_entity(&e.decode().ok()?)?);
                }
            }
            Event::End(_) => {
                let name = stack.pop()?;
                if stack == ENTRY {
                    match name.as_slice() {
                        b"Id" => id = text.trim().to_owned(),
                        b"IsSelected" => on = text.trim().eq_ignore_ascii_case("true"),
                        _ => {}
                    }
                } else if stack == ENTRY[..3] && name == ENTRY[3] {
                    if listed.len() >= 4096 {
                        return None;
                    }
                    if launchable(&id) {
                        listed.push((std::mem::take(&mut id), on));
                    }
                    id.clear();
                    on = false;
                } else if stack == ENTRY[..1] && name == ENTRY[1] {
                    return Some(listed);
                }
                text.clear();
            }
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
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
            assert!(parse(content.as_bytes()).filter(installable).is_none());
        }
    }

    #[test]
    fn modules_from_elsewhere_keep_their_ids_but_not_ones_that_break_the_launch() {
        for id in ["Köy's Mod (v2)", "Мод", "A &amp; B"] {
            let module = parse(format!(r#"<Module><Id value="{id}"/></Module>"#).as_bytes()).unwrap();
            assert_eq!(module.id, id.replace("&amp;", "&"));
            assert!(!installable(&module), "{id}");
        }
        for id in ["", "A*B", " A", "A&quot;B", "A&#10;B", &"x".repeat(129)] {
            let content = format!(r#"<Module><Id value="{id}"/></Module>"#);
            assert!(parse(content.as_bytes()).is_none(), "{id:?}");
        }
    }

    #[test]
    fn official_modules_say_whether_they_start_on() {
        let module = |tags: &str| parse(format!(r#"<Module><Id value="X"/>{tags}</Module>"#).as_bytes()).unwrap();
        for (tags, on) in [
            ("", false),
            (r#"<ModuleType value="Community"/><DefaultModule value="true"/>"#, false),
            (r#"<ModuleType value="Official"/><DefaultModule value="false"/>"#, true),
            (r#"<ModuleType value="OfficialOptional"/>"#, false),
            (r#"<ModuleType value="OfficialOptional"/><DefaultModule value="true"/>"#, true),
            (r#"<Official value="true"/>"#, true),
        ] {
            assert_eq!(module(tags).starts_on(), on, "{tags}");
        }
        assert!(parse(br#"<Module><Id value="Sandbox"/></Module>"#).unwrap().starts_on());
    }

    #[test]
    fn multiplayer_modules_are_recognized_by_every_tag() {
        for (tags, single) in [
            ("", true),
            (r#"<ModuleCategory value="Singleplayer"/>"#, true),
            (r#"<ModuleCategory value="Multiplayer"/>"#, false),
            (r#"<ModuleCategory value="Server"/>"#, false),
            (r#"<MultiplayerModule value="true"/>"#, false),
            (r#"<SingleplayerModule value="false"/>"#, false),
            (r#"<SingleplayerModule value="true"/><MultiplayerModule value="true"/>"#, true),
        ] {
            let content = format!(r#"<Module><Id value="A"/>{tags}</Module>"#);
            assert_eq!(parse(content.as_bytes()).unwrap().single_player, single, "{tags}");
        }
    }

    const LAUNCHER: &str = "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<UserData xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">
  <GameType>Singleplayer</GameType>
  <SingleplayerData>
    <ModDatas>
      <UserModData><Id>Native</Id><LastKnownVersion>v1.4.8</LastKnownVersion><IsSelected>true</IsSelected></UserModData>
      <UserModData>
        <Id> Salt &amp; Smoke </Id>
        <IsSelected>false</IsSelected>
      </UserModData>
      <UserModData><Id /><IsSelected>true</IsSelected></UserModData>
      <UserModData><Id>NavalDLC</Id></UserModData>
    </ModDatas>
  </SingleplayerData>
  <MultiplayerData><ModDatas><UserModData><Id>Multiplayer</Id><IsSelected>true</IsSelected></UserModData></ModDatas></MultiplayerData>
</UserData>";

    #[test]
    fn the_launchers_single_player_list_is_read_in_order() {
        assert_eq!(
            parse_launcher(LAUNCHER.as_bytes()).unwrap(),
            [("Native".to_owned(), true), ("Salt & Smoke".into(), false), ("NavalDLC".into(), false)]
        );
        let empty = "<UserData><SingleplayerData/></UserData>";
        assert_eq!(parse_launcher(empty.as_bytes()).unwrap(), []);
    }

    #[test]
    fn a_damaged_launcher_file_is_not_an_empty_list() {
        for content in [
            "",
            "not xml",
            "<UserData></UserData>",
            "<Other><SingleplayerData/></Other>",
            &LAUNCHER[..LAUNCHER.len() / 2],
            &LAUNCHER.replace("<UserData", "<!DOCTYPE UserData><UserData"),
        ] {
            assert!(parse_launcher(content.as_bytes()).is_none(), "{content:.60}");
        }
        assert!(read_launcher(Path::new("missing/LauncherData.xml")).is_none());
    }
}
