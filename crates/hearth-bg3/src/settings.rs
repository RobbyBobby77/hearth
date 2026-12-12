use crate::{Dependency, Error, Inventory, Module, io_error};
use quick_xml::{Reader, events::Event};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use uuid::Uuid;
use xmltree::{Element, EmitterConfig, XMLNode};

// Campaign identifiers in the Patch 7 and 8 profiles. Preserve the one
// already in an existing file. Source:
// https://github.com/Nexus-Mods/Vortex/blob/master/extensions/games/game-baldursgate3/src/common.ts
const GUSTAV_X: Uuid = uuid::uuid!("cb555efe-2d9e-131f-8195-a89329d218ea");
const GUSTAV_DEV: Uuid = uuid::uuid!("28ac9ce2-2aba-8cda-b3b5-6e922f71b6b8");

#[derive(Debug)]
pub struct LoadOrder {
    document: Element,
    pub(crate) modules: Vec<Module>,
}

impl LoadOrder {
    /// Read the Public profile or prepare a current Patch 8 profile in memory.
    pub fn read(path: &Path) -> Result<Self, Error> {
        let document = match File::open(path) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take(8 * 1024 * 1024 + 1).read_to_end(&mut bytes)
                    .map_err(|source| io_error(path, source))?;
                if bytes.len() > 8 * 1024 * 1024 {
                    return Err(invalid(path, "profile file is too large"));
                }
                parse(path, &bytes)?
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => default_document(),
            Err(error) => return Err(io_error(path, error)),
        };
        let root = find_branch(&document, "region", "ModuleSettings")
            .and_then(|region| find_branch(region, "node", "root"))
            .and_then(|root| root.get_child("children"))
            .ok_or_else(|| invalid(path, "the ModuleSettings region is missing"))?;
        let mods = find_branch(root, "node", "Mods")
            .ok_or_else(|| invalid(path, "the Mods section is missing"))?;
        let mut seen = HashSet::new();
        let mut modules: Vec<_> = module_nodes(mods).filter_map(read_desc)
            .filter(|module| seen.insert(module.id))
            .collect();
        if let Some(legacy) = find_branch(root, "node", "ModOrder") {
            let positions: HashMap<_, _> = child_elements(legacy.get_child("children"))
                .filter_map(|node| attr(node, "UUID")?.parse::<Uuid>().ok())
                .enumerate().map(|(index, id)| (id, index)).collect();
            modules.sort_by_key(|module| (
                !is_campaign(module.id),
                positions.get(&module.id).copied().unwrap_or(usize::MAX),
            ));
        }
        Ok(Self { document, modules })
    }

    pub fn set_active(&mut self, inventory: &Inventory, key: &str, active: bool) -> Result<(), Error> {
        let id = key.parse::<Uuid>().map_err(|_| Error::UnknownModule)?;
        if is_campaign(id) {
            return Err(Error::UnknownModule);
        }
        if !active {
            self.modules.retain(|module| module.id != id);
        } else if !self.modules.iter().any(|module| module.id == id) {
            let modules = inventory.unique_modules();
            let module = modules.get(&id).ok_or(Error::UnknownModule)?;
            self.modules.push((*module).clone());
        }
        Ok(())
    }

    /// Change the relative order of known active mods, preserving other
    /// entries and the active state of everything in the profile.
    pub fn set_order(&mut self, inventory: &Inventory, keys: &[String]) -> Result<(), Error> {
        let available = inventory.unique_modules();
        let active: HashSet<_> = self.modules.iter().map(|module| module.id).collect();
        let mut requested = Vec::new();
        let mut ids = HashSet::new();
        for key in keys {
            let Ok(id) = key.parse::<Uuid>() else { continue };
            if !is_campaign(id) && available.contains_key(&id) && active.contains(&id) {
                if !ids.insert(id) {
                    return Err(Error::DuplicateModule);
                }
                requested.push(id);
            }
        }
        let mut requested = requested.into_iter();
        let old: HashMap<_, _> = self.modules.iter().map(|module| (module.id, module.clone())).collect();
        for module in &mut self.modules {
            if ids.contains(&module.id) && let Some(id) = requested.next() {
                *module = old[&id].clone();
            }
        }
        Ok(())
    }

    /// Enable newly deployed packages and remove entries for packages that
    /// Hearth removed. Manually installed or in-game mods keep their positions.
    /// Entries for packages in `added` take the package's current version and
    /// MD5, so an updated mod does not keep the old values.
    pub fn sync(
        &mut self,
        inventory: &Inventory,
        before: &HashSet<Uuid>,
        added: &HashSet<Uuid>,
    ) -> bool {
        let installed = inventory.module_counts();
        let old_len = self.modules.len();
        self.modules.retain(|module| {
            !before.contains(&module.id) || installed.contains_key(&module.id)
        });
        let mut modified = self.modules.len() != old_len;
        let current = inventory.unique_modules();
        for module in &mut self.modules {
            if added.contains(&module.id)
                && let Some(package) = current.get(&module.id)
            {
                modified |= refresh_module(module, package);
            }
        }
        for module in inventory.packages.iter().flat_map(|package| &package.modules) {
            if added.contains(&module.id) && !before.contains(&module.id)
                && installed[&module.id] == 1
                && !self.modules.iter().any(|previous| previous.id == module.id)
            {
                self.modules.push(module.clone());
                modified = true;
            }
        }
        modified
    }

    pub fn save(&mut self, path: &Path) -> Result<(), Error> {
        let root = find_branch_mut(&mut self.document, "region", "ModuleSettings")
            .and_then(|region| find_branch_mut(region, "node", "root"))
            .and_then(|root| root.get_mut_child("children"))
            .ok_or_else(|| invalid(path, "the ModuleSettings region is missing"))?;
        let mods = find_branch_mut(root, "node", "Mods")
            .ok_or_else(|| invalid(path, "the Mods section is missing"))?;
        let children = children_of(mods);
        let original: HashMap<_, _> = child_elements(Some(children))
            .filter_map(|node| Some((attr(node, "UUID")?.parse::<Uuid>().ok()?, node.clone())))
            .collect();
        children.children.retain(|node| node.as_element().is_none_or(|node| node_id(node) != Some("ModuleShortDesc")));
        for module in &self.modules {
            let node = match original.get(&module.id) {
                Some(node) => refreshed_node(node, module),
                None => desc(module),
            };
            children.children.push(XMLNode::Element(node));
        }
        if let Some(legacy) = find_branch_mut(root, "node", "ModOrder") {
            children_of(legacy).children = self.modules.iter().filter(|module| !is_campaign(module.id))
                .map(|module| {
                    let mut item = element("node", "Module");
                    item.children.push(XMLNode::Element(value("UUID", "FixedString", &module.id.to_string())));
                    XMLNode::Element(item)
                }).collect();
        }
        let parent = path.parent().ok_or_else(|| invalid(path, "invalid profile path"))?;
        fs::create_dir_all(parent).map_err(|source| io_error(path, source))?;
        let mut temporary = tempfile::NamedTempFile::new_in(parent).map_err(|source| io_error(path, source))?;
        self.document.write_with_config(&mut temporary, EmitterConfig::new().perform_indent(true))
            .map_err(|error| invalid(path, error.to_string()))?;
        temporary.as_file().sync_all().map_err(|source| io_error(path, source))?;
        temporary.persist(path).map_err(|error| io_error(path, error.error))?;
        Ok(())
    }
}

/// Copy the version and, when the package has one, the MD5 of `package`.
fn refresh_module(module: &mut Module, package: &Module) -> bool {
    let mut changed = false;
    if module.version != package.version {
        module.version.clone_from(&package.version);
        changed = true;
    }
    if !package.md5.is_empty() && module.md5 != package.md5 {
        module.md5.clone_from(&package.md5);
        changed = true;
    }
    changed
}

/// The profile's own node for `module`, keeping attributes Hearth does not
/// manage. Version64 and MD5 change only when `module` differs from the node.
fn refreshed_node(node: &Element, module: &Module) -> Element {
    let mut node = node.clone();
    let Some(saved) = read_desc(&node) else {
        return node;
    };
    if saved.version != module.version {
        set_attr(&mut node, "Version64", "int64", &module.version);
    }
    if !module.md5.is_empty() && saved.md5 != module.md5 {
        set_attr(&mut node, "MD5", "LSString", &module.md5);
    }
    node
}

fn set_attr(node: &mut Element, id: &str, ty: &str, data: &str) {
    let existing = node.children.iter_mut().filter_map(XMLNode::as_mut_element)
        .find(|child| child.name == "attribute" && node_id(child) == Some(id));
    match existing {
        Some(attribute) => {
            attribute.attributes.insert("value".into(), data.into());
        }
        None => node.children.push(XMLNode::Element(value(id, ty, data))),
    }
}

pub(super) fn read_module(path: &Path, bytes: &[u8]) -> Result<Module, Error> {
    let document = parse(path, bytes)?;
    let info = find_node(&document, "ModuleInfo")
        .ok_or_else(|| invalid(path, "meta.lsx has no ModuleInfo"))?;
    let mut module = read_desc(info)
        .ok_or_else(|| invalid(path, "meta.lsx has no valid module UUID"))?;
    if let Some(dependencies) = find_node(&document, "Dependencies") {
        module.dependencies = module_nodes(dependencies).filter_map(|node| {
            let id = attr(node, "UUID")?.parse::<Uuid>().ok().filter(|id| !id.is_nil())?;
            let folder = attr(node, "Folder").unwrap_or_default().into();
            Some(Dependency { id, name: attr(node, "Name").map_or_else(|| id.to_string(), str::to_owned), folder })
        }).collect();
    }
    Ok(module)
}

fn parse(path: &Path, bytes: &[u8]) -> Result<Element, Error> {
    // Bound nesting before building the XML tree.
    let mut reader = Reader::from_reader(bytes);
    let mut depth = 0usize;
    loop {
        match reader.read_event().map_err(|error| invalid(path, error.to_string()))? {
            Event::Start(_) => {
                depth += 1;
                if depth > 96 {
                    return Err(invalid(path, "XML is nested too deeply"));
                }
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::DocType(_) => return Err(invalid(path, "XML declarations of external data are unsupported")),
            Event::Eof => break,
            _ => {}
        }
    }
    Element::parse(bytes).map_err(|error| invalid(path, error.to_string()))
}

fn read_desc(node: &Element) -> Option<Module> {
    let id = attr(node, "UUID")?.parse::<Uuid>().ok().filter(|id| !id.is_nil())?;
    let folder = attr(node, "Folder").unwrap_or_default().to_owned();
    Some(Module {
        id,
        name: attr(node, "Name").filter(|name| !name.is_empty()).unwrap_or(&folder).into(),
        folder,
        version: module_version(node),
        publish_handle: attr(node, "PublishHandle").unwrap_or("0").into(),
        md5: attr(node, "MD5").unwrap_or_default().into(),
        dependencies: Vec::new(),
    })
}

fn module_version(node: &Element) -> String {
    if let Some(version) = attr(node, "Version64") {
        return version.into();
    }
    let old = attr(node, "Version").and_then(|value| value.parse::<u64>().ok()).unwrap_or(1 << 28);
    if old > u32::MAX.into() {
        return old.to_string();
    }
    // https://github.com/Nexus-Mods/NexusMods.App/blob/main/src/NexusMods.Games.Larian/BaldursGate3/Utils/LsxXmlParsing/LsxXmlFormat.cs
    let new = ((old >> 28) << 55) | (((old >> 24) & 0xf) << 47) | (((old >> 16) & 0xff) << 31) | (old & 0xffff);
    new.to_string()
}

fn default_document() -> Element {
    let mut save = Element::new("save");
    let mut version = Element::new("version");
    for (key, value) in [("major", "4"), ("minor", "8"), ("revision", "0"), ("build", "10")] {
        version.attributes.insert(key.into(), value.into());
    }
    let mut module_settings = element("region", "ModuleSettings");
    let mut root = element("node", "root");
    let mut mods = element("node", "Mods");
    children_of(&mut mods).children.push(XMLNode::Element(desc(&Module {
        id: GUSTAV_X,
        name: "GustavX".into(),
        folder: "GustavX".into(),
        version: "36028797018963968".into(),
        publish_handle: "0".into(),
        md5: String::new(),
        dependencies: Vec::new(),
    })));
    children_of(&mut root).children.push(XMLNode::Element(mods));
    module_settings.children.push(XMLNode::Element(root));
    save.children = vec![XMLNode::Element(version), XMLNode::Element(module_settings)];
    save
}

fn desc(module: &Module) -> Element {
    let mut node = element("node", "ModuleShortDesc");
    for (id, ty, data) in [
        ("Folder", "LSString", module.folder.as_str()),
        ("MD5", "LSString", module.md5.as_str()),
        ("Name", "LSString", module.name.as_str()),
        ("PublishHandle", "uint64", module.publish_handle.as_str()),
        ("UUID", "guid", &module.id.to_string()),
        ("Version64", "int64", module.version.as_str()),
    ] {
        node.children.push(XMLNode::Element(value(id, ty, data)));
    }
    node
}

fn value(id: &str, ty: &str, value: &str) -> Element {
    let mut node = element("attribute", id);
    node.attributes.insert("type".into(), ty.into());
    node.attributes.insert("value".into(), value.into());
    node
}

fn element(name: &str, id: &str) -> Element {
    let mut node = Element::new(name);
    node.attributes.insert("id".into(), id.into());
    node
}

fn children_of(node: &mut Element) -> &mut Element {
    if node.get_child("children").is_none() {
        node.children.push(XMLNode::Element(Element::new("children")));
    }
    node.get_mut_child("children").expect("children element is present")
}

fn child_elements(node: Option<&Element>) -> impl Iterator<Item = &Element> {
    node.into_iter().flat_map(|node| node.children.iter()).filter_map(XMLNode::as_element)
}

fn node_id(node: &Element) -> Option<&str> {
    node.attributes.get("id").map(String::as_str)
}

fn find_branch<'a>(parent: &'a Element, tag: &str, id: &str) -> Option<&'a Element> {
    child_elements(Some(parent)).find(|node| node.name == tag && node_id(node) == Some(id))
}

fn find_branch_mut<'a>(parent: &'a mut Element, tag: &str, id: &str) -> Option<&'a mut Element> {
    parent.children.iter_mut().filter_map(XMLNode::as_mut_element)
        .find(|node| node.name == tag && node_id(node) == Some(id))
}

fn find_node<'a>(node: &'a Element, id: &str) -> Option<&'a Element> {
    if node.name == "node" && node_id(node) == Some(id) {
        return Some(node);
    }
    child_elements(Some(node)).find_map(|child| find_node(child, id))
}

fn attr<'a>(node: &'a Element, id: &str) -> Option<&'a str> {
    find_branch(node, "attribute", id)?.attributes.get("value").map(String::as_str)
}

fn module_nodes(node: &Element) -> impl Iterator<Item = &Element> {
    child_elements(node.get_child("children"))
        .filter(|node| node.name == "node" && node_id(node) == Some("ModuleShortDesc"))
}

fn is_campaign(id: Uuid) -> bool {
    id == GUSTAV_X || id == GUSTAV_DEV
}

pub(super) fn is_base_module(id: Uuid, folder: &str) -> bool {
    is_campaign(id) || ["Gustav", "Shared", "SharedDev", "Engine", "Game", "GamePlatform"]
        .iter().any(|name| folder.eq_ignore_ascii_case(name))
}

fn invalid(path: &Path, message: impl Into<String>) -> Error {
    Error::Invalid { path: path.to_path_buf(), message: message.into() }
}
