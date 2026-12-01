//! Parse Nexus Mods collection manifests and build a deterministic install plan.

mod author;
mod manifest;
mod order;
mod reference;

use std::collections::{BTreeMap, HashMap, HashSet};

use hearth_core::ModId;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use author::{
    Draft, DraftMod, DraftPlugin, DraftSource, manifest_from_draft, valid_bundle_file_name,
    write_collection_zip, write_collection_zip_from_files,
};
pub use manifest::*;
pub use order::{PlanWarning, order_mods, order_mods_with_warnings};
pub use reference::ModKey;

use reference::{domain, present, same_version};

const OPTIONAL_PHASE: u32 = 666;

#[derive(Debug, Clone, Error, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum CollectionError {
    #[error("invalid collection.json: {message}")]
    InvalidManifest { message: String },
    #[error("collection mod {name:?} requires {field}")]
    MissingSourceField { name: String, field: String },
    #[error("collection mod {name:?} has an invalid bundled path: {path:?}")]
    InvalidBundlePath { name: String, path: String },
    #[error("required phase {index} leaves no index for the optional phase")]
    OptionalPhaseOverflow { index: u32 },
    #[error("collection has no entry for key {key:?}")]
    UnknownModKey { key: ModKey },
    #[error("{message}")]
    Authoring { message: String },
}

pub fn parse_manifest(collection_json: &[u8]) -> Result<Manifest, CollectionError> {
    let json = collection_json
        .strip_prefix(b"\xEF\xBB\xBF")
        .unwrap_or(collection_json);
    if json
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        != Some(b'{')
    {
        return Err(CollectionError::InvalidManifest {
            message: "expected a JSON object".into(),
        });
    }
    serde_json::from_slice(json).map_err(|error| CollectionError::InvalidManifest {
        message: error.to_string(),
    })
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstallPlan {
    pub phases: Vec<Phase>,
    /// Deployment priority from lowest to highest.
    pub mod_order: Vec<ModKey>,
    pub plugin_order: Option<Vec<String>>,
    /// Keeps the authored enabled flags alongside the name-only order.
    pub plugins: Option<Vec<Plugin>>,
    pub plugin_rules: Vec<PluginRule>,
    pub mod_rules: Vec<ModRule>,
    pub warnings: Vec<PlanWarning>,
    /// Cyberpunk `archive/pc/mod` file names. `None` when the manifest has no
    /// `archiveLoadOrder`, so applying the plan must not clear a saved order.
    pub archive_order: Option<Vec<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Phase {
    pub index: u32,
    pub mods: Vec<PlannedMod>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlannedMod {
    pub key: ModKey,
    pub name: String,
    pub source: Source,
    pub fomod_choices: Option<FomodChoices>,
    pub optional: bool,
    pub hashes: Vec<FileHash>,
    pub instructions: Option<String>,
    pub domain_name: String,
    pub logical_name: Option<String>,
    pub version: String,
    pub md5: Option<String>,
    pub download_size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
pub enum Source {
    Nexus {
        mod_id: u64,
        file_id: u64,
        md5: Option<String>,
        size: Option<u64>,
    },
    Bundle {
        path: String,
    },
    Browse {
        url: String,
        instructions: Option<String>,
    },
    Direct {
        url: String,
    },
    Manual {
        url: Option<String>,
        instructions: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum PluginRule {
    Plugin(PluginRuleEntry),
    Group(PluginRuleEntry),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodChoices {
    pub steps: Vec<FomodStep>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodStep {
    pub name: String,
    pub groups: Vec<FomodGroup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FomodGroup {
    pub name: String,
    pub options: Vec<String>,
    /// Original installer indices in the same order as `options`.
    pub indices: Vec<Option<u32>>,
}

/// Build install phases and a separate deployment order for the selected entries.
pub fn plan(
    manifest: &Manifest,
    include_optional: &HashSet<ModKey>,
) -> Result<InstallPlan, CollectionError> {
    let keys = manifest.mod_keys();
    let mut selected = Vec::new();
    let mut phases = BTreeMap::<u32, Vec<PlannedMod>>::new();
    let mut optional = Vec::new();
    for (index, (entry, key)) in manifest.mods.iter().zip(&keys).enumerate() {
        if entry.optional && !include_optional.contains(key) {
            continue;
        }
        selected.push(index);
        let planned = planned_mod(manifest, entry, key.clone())?;
        if entry.optional {
            optional.push(planned);
        } else {
            phases.entry(entry.phase).or_default().push(planned);
        }
    }
    if !optional.is_empty() {
        let last_required = phases.last_key_value().map_or(0, |(&index, _)| index);
        // Use Vortex's optional phase when it sorts after the authored phases.
        let trailing = last_required
            .checked_add(1)
            .ok_or(CollectionError::OptionalPhaseOverflow {
                index: last_required,
            })?
            .max(OPTIONAL_PHASE);
        phases.insert(trailing, optional);
    }

    let (mod_order, warnings) = order::sort(manifest, &keys, &selected);
    Ok(InstallPlan {
        phases: phases
            .into_iter()
            .map(|(index, mods)| Phase { index, mods })
            .collect(),
        mod_order,
        plugin_order: manifest
            .plugins
            .as_ref()
            .map(|plugins| plugins.iter().map(|plugin| plugin.name.clone()).collect()),
        plugins: manifest.plugins.clone(),
        plugin_rules: manifest
            .plugin_rules
            .plugins
            .iter()
            .cloned()
            .map(PluginRule::Plugin)
            .chain(
                manifest
                    .plugin_rules
                    .groups
                    .iter()
                    .cloned()
                    .map(PluginRule::Group),
            )
            .collect(),
        mod_rules: manifest.mod_rules.clone(),
        warnings,
        archive_order: manifest.archive_load_order.clone(),
    })
}

fn planned_mod(
    manifest: &Manifest,
    entry: &CollectionMod,
    key: ModKey,
) -> Result<PlannedMod, CollectionError> {
    let metadata = &entry.source;
    let missing = |field: &str| CollectionError::MissingSourceField {
        name: entry.name.clone(),
        field: field.into(),
    };
    let url = present(metadata.url.as_deref());
    let md5 = present(metadata.md5.as_deref()).map(str::to_owned);
    let source = match metadata.kind {
        SourceKind::Nexus => Source::Nexus {
            mod_id: metadata
                .mod_id
                .filter(|&id| id > 0)
                .ok_or_else(|| missing("source.modId"))?,
            file_id: metadata
                .file_id
                .filter(|&id| id > 0)
                .ok_or_else(|| missing("source.fileId"))?,
            md5: md5.clone(),
            size: metadata.file_size,
        },
        SourceKind::Bundle => {
            let expression = present(metadata.file_expression.as_deref())
                .ok_or_else(|| missing("source.fileExpression"))?;
            Source::Bundle {
                path: bundle_path(&entry.name, expression)?,
            }
        }
        SourceKind::Browse => Source::Browse {
            url: url.ok_or_else(|| missing("source.url"))?.into(),
            instructions: metadata.instructions.clone(),
        },
        SourceKind::Direct => Source::Direct {
            url: url.ok_or_else(|| missing("source.url"))?.into(),
        },
        SourceKind::Manual | SourceKind::Unknown => Source::Manual {
            url: url.map(str::to_owned),
            instructions: metadata.instructions.clone(),
        },
    };
    let instructions = present(entry.instructions.as_deref())
        .map(str::to_owned)
        .or_else(|| match metadata.kind {
            SourceKind::Manual | SourceKind::Unknown => metadata.instructions.clone(),
            _ => None,
        });
    Ok(PlannedMod {
        key,
        name: entry.name.clone(),
        source,
        fomod_choices: entry
            .choices
            .as_ref()
            .filter(|choices| choices.kind == "fomod")
            .and_then(|choices| choices.options.as_deref())
            .map(fomod_choices),
        optional: entry.optional,
        hashes: entry.hashes.clone(),
        instructions,
        domain_name: domain(manifest, entry).into(),
        logical_name: metadata.logical_filename.clone(),
        version: entry.version.clone(),
        md5,
        download_size: if metadata.kind == SourceKind::Bundle {
            None
        } else {
            metadata.file_size
        },
    })
}

pub(crate) fn bundle_path(name: &str, expression: &str) -> Result<String, CollectionError> {
    let path = expression.replace('\\', "/");
    if path
        .split('/')
        .any(|part| part.is_empty() || part.ends_with(['.', ' ']) || part.contains([':', '\0']))
    {
        return Err(CollectionError::InvalidBundlePath {
            name: name.into(),
            path: expression.into(),
        });
    }
    Ok(format!("bundled/{path}"))
}

fn fomod_choices(steps: &[InstallerStep]) -> FomodChoices {
    FomodChoices {
        steps: steps
            .iter()
            .map(|step| FomodStep {
                name: step.name.clone(),
                groups: step
                    .groups
                    .iter()
                    .map(|group| FomodGroup {
                        name: group.name.clone(),
                        options: group
                            .choices
                            .iter()
                            .map(|choice| choice.name.clone())
                            .collect(),
                        indices: group.choices.iter().map(|choice| choice.idx).collect(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstalledModInfo {
    pub mod_id: ModId,
    pub md5: Option<String>,
    pub nexus_mod_id: Option<u64>,
    pub nexus_file_id: Option<u64>,
    pub logical_name: Option<String>,
    pub version: Option<String>,
}

/// Matches selected entries in phase order. Equal matches use the first installed entry.
pub fn match_existing(plan: &InstallPlan, installed: &[InstalledModInfo]) -> Vec<(ModKey, ModId)> {
    let mut by_md5 = HashMap::new();
    let mut by_nexus = HashMap::new();
    let mut by_name = HashMap::<&str, Vec<(&str, ModId)>>::new();
    for entry in installed {
        if let Some(hash) = present(entry.md5.as_deref()) {
            by_md5
                .entry(hash.to_ascii_lowercase())
                .or_insert(entry.mod_id);
        }
        if let Some(ids) = entry.nexus_mod_id.zip(entry.nexus_file_id) {
            by_nexus.entry(ids).or_insert(entry.mod_id);
        }
        if let Some((name, version)) =
            present(entry.logical_name.as_deref()).zip(present(entry.version.as_deref()))
        {
            by_name
                .entry(name)
                .or_default()
                .push((version, entry.mod_id));
        }
    }
    plan.phases
        .iter()
        .flat_map(|phase| &phase.mods)
        .filter_map(|entry| {
            let installed_id = entry
                .md5
                .as_deref()
                .and_then(|hash| by_md5.get(&hash.to_ascii_lowercase()).copied())
                .or_else(|| {
                    if let Source::Nexus {
                        mod_id, file_id, ..
                    } = entry.source
                    {
                        by_nexus.get(&(mod_id, file_id)).copied()
                    } else {
                        None
                    }
                })
                .or_else(|| {
                    let candidates = by_name.get(entry.logical_name.as_deref()?)?;
                    candidates.iter().find_map(|&(version, id)| {
                        same_version(version, &entry.version).then_some(id)
                    })
                })?;
            Some((entry.key.clone(), installed_id))
        })
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Summary {
    pub total_mods: usize,
    pub nexus_mods: usize,
    pub bundled: usize,
    pub external: usize,
    pub total_download_bytes: u64,
    pub optional_count: usize,
}

/// Summarizes selected entries and known download sizes. Bundles arrive with the collection.
pub fn requirements_summary(plan: &InstallPlan) -> Summary {
    let mut summary = Summary::default();
    for entry in plan.phases.iter().flat_map(|phase| &phase.mods) {
        summary.total_mods += 1;
        summary.optional_count += usize::from(entry.optional);
        let download_size = match entry.source {
            Source::Nexus { size, .. } => {
                summary.nexus_mods += 1;
                size
            }
            Source::Bundle { .. } => {
                summary.bundled += 1;
                None
            }
            _ => {
                summary.external += 1;
                entry.download_size
            }
        };
        summary.total_download_bytes = summary
            .total_download_bytes
            .saturating_add(download_size.unwrap_or(0));
    }
    summary
}
