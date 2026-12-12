use super::*;
use crate::{InstallError, paths};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Reads the installer and its optional metadata from the package base.
pub fn parse(base: &Path) -> Result<ModuleConfig, InstallError> {
    let folder = required_child(base, "fomod")?;
    if paths::child(&folder, "script.cs")?.is_some_and(|path| path.is_file()) {
        return Err(InstallError::UnsupportedScript);
    }
    let config_path = required_child(&folder, "moduleconfig.xml")?;
    // Allow large generated installers with many choices or UTF-16 text.
    let root = read_document(&config_path, "ModuleConfig.xml", 8 << 20)?;
    let mut config = parse_config(&root).map_err(|message| invalid(&config_path, message))?;
    if let Some(info_path) = paths::child(&folder, "info.xml")? {
        config.info = Some(parse_info(&read_document(&info_path, "info.xml", 256 << 10)?));
    }
    Ok(config)
}

fn required_child(base: &Path, name: &str) -> Result<PathBuf, InstallError> {
    paths::child(base, name)?
        .ok_or_else(|| InstallError::io(base.join(name), ErrorKind::NotFound.into()))
}

fn invalid(path: &Path, message: impl Into<String>) -> InstallError {
    InstallError::InvalidFomod {
        path: path.to_path_buf(),
        message: message.into(),
    }
}

fn read_document(path: &Path, name: &'static str, limit: u64) -> Result<Element, InstallError> {
    let bytes = paths::read_metadata(path, name, limit)?;
    let text = decode_xml(&bytes).map_err(|message| invalid(path, message))?;
    read_elements(&text).map_err(|message| invalid(path, message))
}

fn decode_xml(bytes: &[u8]) -> Result<String, String> {
    let (body, little_endian) = if let Some(body) = bytes.strip_prefix(b"\xff\xfe") {
        (body, true)
    } else if let Some(body) = bytes.strip_prefix(b"\xfe\xff") {
        (body, false)
    } else if bytes.starts_with(b"<\0") {
        (bytes, true)
    } else if bytes.starts_with(b"\0<") {
        (bytes, false)
    } else {
        return std::str::from_utf8(bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes))
            .map(str::to_owned)
            .map_err(|e| e.to_string());
    };
    let (pairs, remainder) = body.as_chunks::<2>();
    if !remainder.is_empty() {
        return Err("incomplete UTF-16 code unit".into());
    }
    let units = pairs.iter().copied().map(|pair| {
        if little_endian {
            u16::from_le_bytes(pair)
        } else {
            u16::from_be_bytes(pair)
        }
    });
    char::decode_utf16(units)
        .collect::<Result<String, _>>()
        .map_err(|e| e.to_string())
}

#[derive(Default)]
struct Element {
    name: String,
    attrs: BTreeMap<String, String>,
    text: String,
    children: Vec<Element>,
}

impl Element {
    fn from_event(reader: &Reader<&[u8]>, event: &BytesStart<'_>) -> Result<Self, String> {
        let name = std::str::from_utf8(event.local_name().as_ref())
            .map_err(|e| e.to_string())?
            .to_owned();
        let mut attrs = BTreeMap::new();
        for attr in event.attributes() {
            let attr = attr.map_err(|e| e.to_string())?;
            let key = std::str::from_utf8(attr.key.as_ref())
                .map_err(|e| e.to_string())?
                .to_owned();
            let value = attr
                .decoded_and_normalized_value(XmlVersion::Implicit1_0, reader.decoder())
                .map_err(|e| e.to_string())?;
            attrs.insert(key, value.into_owned());
        }
        Ok(Self {
            name,
            attrs,
            ..Self::default()
        })
    }

    fn child(&self, name: &str) -> Option<&Self> {
        self.children.iter().find(|node| node.name == name)
    }

    fn children(&self, name: &str) -> impl Iterator<Item = &Self> {
        self.children.iter().filter(move |node| node.name == name)
    }

    fn required_child(&self, name: &str) -> Result<&Self, String> {
        self.child(name)
            .ok_or_else(|| format!("<{}> requires <{name}>", self.name))
    }

    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.get(name).map(String::as_str)
    }

    fn required_attr(&self, name: &str) -> Result<&str, String> {
        self.attr(name)
            .ok_or_else(|| format!("<{}> requires attribute {name}", self.name))
    }

    fn value<T: std::str::FromStr>(&self, name: &str, default: T) -> Result<T, String> {
        self.attr(name).map_or(Ok(default), |value| {
            value
                .trim()
                .parse()
                .map_err(|_| format!("invalid {name} value {value:?} on <{}>", self.name))
        })
    }

    fn bool(&self, name: &str, default: bool) -> Result<bool, String> {
        // Schema booleans are lowercase, but other managers accept any case.
        match self.attr(name).map(str::trim) {
            None => Ok(default),
            Some(value) if value == "1" || value.eq_ignore_ascii_case("true") => Ok(true),
            Some(value) if value == "0" || value.eq_ignore_ascii_case("false") => Ok(false),
            Some(value) => Err(format!("invalid {name} value {value:?} on <{}>", self.name)),
        }
    }
}

fn read_elements(text: &str) -> Result<Element, String> {
    let mut reader = Reader::from_str(text);
    reader.config_mut().check_comments = true;
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Element::default()];
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(event) => {
                if stack.len() > 128 {
                    return Err("XML nesting exceeds 128 elements".into());
                }
                stack.push(Element::from_event(&reader, &event)?);
            }
            Event::End(_) => {
                let element = stack.pop().ok_or("unexpected closing element")?;
                stack
                    .last_mut()
                    .ok_or("unexpected closing element")?
                    .children
                    .push(element);
            }
            Event::Text(text) => {
                stack.last_mut().ok_or("missing element")?.text.push_str(
                    &text
                        .xml_content(XmlVersion::Implicit1_0)
                        .map_err(|e| e.to_string())?,
                );
            }
            Event::CData(text) => {
                stack.last_mut().ok_or("missing element")?.text.push_str(
                    &text
                        .xml_content(XmlVersion::Implicit1_0)
                        .map_err(|e| e.to_string())?,
                );
            }
            Event::GeneralRef(reference) => {
                let target = &mut stack.last_mut().ok_or("missing element")?.text;
                if let Some(ch) = reference.resolve_char_ref().map_err(|e| e.to_string())? {
                    target.push(ch);
                } else {
                    let name = reference.decode().map_err(|e| e.to_string())?;
                    let value = quick_xml::escape::resolve_predefined_entity(&name)
                        .ok_or_else(|| format!("unknown XML entity &{name};"))?;
                    target.push_str(value);
                }
            }
            Event::DocType(_) => {
                return Err("XML document type declarations are unsupported".into());
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() == 1 {
        let mut document = stack.pop().ok_or("missing XML document")?;
        if document.children.len() == 1 && document.text.trim().is_empty() {
            return document
                .children
                .pop()
                .ok_or_else(|| "missing root element".into());
        }
    }
    Err("expected one complete XML root element".into())
}

fn parse_config(root: &Element) -> Result<ModuleConfig, String> {
    if root.name != "config" {
        return Err("expected <config> root element".into());
    }
    let title = root.required_child("moduleName")?;
    let position = match title.attr("position").unwrap_or("Left") {
        "Left" => TitlePosition::Left,
        "Right" => TitlePosition::Right,
        "RightOfImage" => TitlePosition::RightOfImage,
        other => return Err(format!("unknown module name position {other:?}")),
    };
    Ok(ModuleConfig {
        module_name: title.text.trim().to_owned(),
        module_name_position: position,
        module_name_colour: title.attr("colour").unwrap_or("000000").to_owned(),
        module_image: root
            .child("moduleImage")
            .map(parse_module_image)
            .transpose()?,
        info: None,
        module_dependencies: root
            .child("moduleDependencies")
            .map(parse_dependencies)
            .transpose()?,
        required_install_files: parse_files(root.child("requiredInstallFiles"))?,
        steps: ordered(root.child("installSteps"), "installStep", parse_step)?,
        conditional_file_installs: patterns(root.child("conditionalFileInstalls"), |node| {
            Ok(ConditionalFiles {
                dependencies: parse_dependencies(node.required_child("dependencies")?)?,
                files: parse_files(node.child("files"))?,
            })
        })?,
    })
}

fn parse_info(root: &Element) -> ModuleInfo {
    let field = |name: &str| {
        root.children
            .iter()
            .find(|node| node.name.eq_ignore_ascii_case(name))
            .map(|node| node.text.trim().to_owned())
    };
    ModuleInfo {
        name: field("Name"),
        author: field("Author"),
        version: field("Version"),
        description: field("Description"),
        website: field("Website"),
        id: field("Id"),
        groups: root
            .children
            .iter()
            .filter(|node| node.name.eq_ignore_ascii_case("Groups"))
            .flat_map(|node| &node.children)
            .filter(|node| node.name.eq_ignore_ascii_case("element"))
            .map(|node| node.text.trim().to_owned())
            .collect(),
    }
}

fn image_path(path: &str) -> Result<String, String> {
    paths::relative(path).map_err(|e| e.to_string())
}

fn parse_module_image(node: &Element) -> Result<ModuleImage, String> {
    Ok(ModuleImage {
        path: node
            .attr("path")
            .filter(|path| !path.is_empty())
            .map(image_path)
            .transpose()?,
        show_image: node.bool("showImage", true)?,
        show_fade: node.bool("showFade", true)?,
        height: node.value("height", -1)?,
    })
}

fn ordered<T>(
    node: Option<&Element>,
    tag: &str,
    parse: impl Fn(&Element) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    let Some(node) = node else {
        return Ok(Vec::new());
    };
    let mut children: Vec<_> = node.children(tag).collect();
    let key = |node: &&Element| node.attr("name").unwrap_or_default().to_lowercase();
    match node.attr("order").unwrap_or("Ascending") {
        "Explicit" => {}
        "Ascending" => children.sort_by_cached_key(key),
        "Descending" => children.sort_by_cached_key(|node| std::cmp::Reverse(key(node))),
        order => return Err(format!("unknown sort order {order:?} on <{}>", node.name)),
    }
    children.into_iter().map(parse).collect()
}

fn parse_step(node: &Element) -> Result<Step, String> {
    Ok(Step {
        name: node.required_attr("name")?.to_owned(),
        visible: node.child("visible").map(parse_dependencies).transpose()?,
        groups: ordered(node.child("optionalFileGroups"), "group", parse_group)?,
    })
}

fn parse_group(node: &Element) -> Result<Group, String> {
    let kind = match node.required_attr("type")? {
        "SelectExactlyOne" => GroupType::SelectExactlyOne,
        "SelectAtMostOne" => GroupType::SelectAtMostOne,
        "SelectAtLeastOne" => GroupType::SelectAtLeastOne,
        "SelectAll" => GroupType::SelectAll,
        "SelectAny" => GroupType::SelectAny,
        value => return Err(format!("unknown group type {value:?}")),
    };
    Ok(Group {
        name: node.required_attr("name")?.to_owned(),
        kind,
        plugins: ordered(node.child("plugins"), "plugin", parse_plugin)?,
    })
}

fn parse_plugin(node: &Element) -> Result<Plugin, String> {
    let descriptor = node.required_child("typeDescriptor")?;
    let type_descriptor = if let Some(simple) = descriptor.child("type") {
        TypeDescriptor {
            default_type: parse_type(simple)?,
            patterns: Vec::new(),
        }
    } else {
        let dynamic = descriptor.required_child("dependencyType")?;
        TypeDescriptor {
            default_type: parse_type(dynamic.required_child("defaultType")?)?,
            patterns: patterns(Some(dynamic), |pattern| {
                Ok(TypePattern {
                    dependencies: parse_dependencies(pattern.required_child("dependencies")?)?,
                    plugin_type: parse_type(pattern.required_child("type")?)?,
                })
            })?,
        }
    };
    let condition_flags = node
        .child("conditionFlags")
        .into_iter()
        .flat_map(|node| node.children("flag"))
        .map(|flag| {
            Ok(ConditionFlag {
                name: flag.required_attr("name")?.to_owned(),
                value: flag.text.trim().to_owned(),
            })
        })
        .collect::<Result<_, String>>()?;
    Ok(Plugin {
        name: node.required_attr("name")?.to_owned(),
        description: node
            .child("description")
            .map_or("", |node| node.text.trim())
            .to_owned(),
        image: node
            .child("image")
            .map(|node| image_path(node.required_attr("path")?))
            .transpose()?,
        files: parse_files(node.child("files"))?,
        condition_flags,
        type_descriptor,
    })
}

fn parse_type(node: &Element) -> Result<PluginType, String> {
    match node.required_attr("name")? {
        "Required" => Ok(PluginType::Required),
        "Optional" => Ok(PluginType::Optional),
        "Recommended" => Ok(PluginType::Recommended),
        "NotUsable" => Ok(PluginType::NotUsable),
        "CouldBeUsable" => Ok(PluginType::CouldBeUsable),
        value => Err(format!("unknown plugin type {value:?}")),
    }
}

fn patterns<T>(
    node: Option<&Element>,
    parse: impl Fn(&Element) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    node.and_then(|node| node.child("patterns"))
        .into_iter()
        .flat_map(|node| node.children("pattern"))
        .map(parse)
        .collect()
}

fn parse_files(node: Option<&Element>) -> Result<Vec<FileRule>, String> {
    node.into_iter()
        .flat_map(|node| &node.children)
        .map(|node| {
            let kind = match node.name.as_str() {
                "file" => FileKind::File,
                "folder" => FileKind::Folder,
                name => return Err(format!("unknown install file element <{name}>")),
            };
            Ok(FileRule {
                kind,
                source: node.required_attr("source")?.replace('\\', "/"),
                destination: node
                    .attr("destination")
                    .map(|value| value.replace('\\', "/")),
                priority: node.value("priority", 0)?,
                always_install: node.bool("alwaysInstall", false)?,
                install_if_usable: node.bool("installIfUsable", false)?,
            })
        })
        .collect()
}

fn parse_dependencies(node: &Element) -> Result<Dependencies, String> {
    let operator = match node.attr("operator").unwrap_or("And") {
        "And" => Operator::And,
        "Or" => Operator::Or,
        value => return Err(format!("unknown dependency operator {value:?}")),
    };
    let conditions = node
        .children
        .iter()
        .map(|child| {
            let version = || child.required_attr("version").map(str::to_owned);
            let dependency = match child.name.as_str() {
                "dependencies" => Dependency::Composite {
                    dependencies: parse_dependencies(child)?,
                },
                "fileDependency" => Dependency::File {
                    file: child.required_attr("file")?.replace('\\', "/"),
                    state: match child.required_attr("state")? {
                        "Active" => FileState::Active,
                        "Inactive" => FileState::Inactive,
                        "Missing" => FileState::Missing,
                        value => return Err(format!("unknown file dependency state {value:?}")),
                    },
                },
                "flagDependency" => Dependency::Flag {
                    flag: child.required_attr("flag")?.to_owned(),
                    value: child.required_attr("value")?.to_owned(),
                },
                "gameDependency" => Dependency::Game {
                    version: version()?,
                },
                "fommDependency" => Dependency::Fomm {
                    version: version()?,
                },
                "foseDependency" | "skseDependency" | "nvseDependency" | "f4seDependency" => {
                    Dependency::ScriptExtender {
                        extender: child.name.trim_end_matches("Dependency").to_owned(),
                        version: version()?,
                    }
                }
                name => return Err(format!("unknown dependency element <{name}>")),
            };
            Ok(dependency)
        })
        .collect::<Result<_, _>>()?;
    Ok(Dependencies {
        operator,
        conditions,
    })
}
