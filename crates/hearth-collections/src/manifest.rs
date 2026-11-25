use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Manifest {
    pub info: CollectionInfo,
    pub mods: Vec<CollectionMod>,
    pub mod_rules: Vec<ModRule>,
    pub plugins: Option<Vec<Plugin>>,
    pub plugin_rules: PluginRules,
    pub collection_config: Option<CollectionConfig>,
    /// Cyberpunk archive file names, first loaded first. Absent on Nexus
    /// `collection.json`; `plugins` and `modRules` are not this list.
    pub archive_load_order: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CollectionInfo {
    pub author: String,
    pub author_url: String,
    pub name: String,
    pub description: String,
    pub install_instructions: String,
    pub domain_name: String,
    pub game_versions: Vec<String>,
    /// Collection version from an authored export. Older manifests omit it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CollectionConfig {
    pub recommend_new_profile: bool,
    pub exclude_plugin_rules: bool,
    pub reference_tag_scheme: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CollectionMod {
    pub name: String,
    pub version: String,
    pub optional: bool,
    pub domain_name: String,
    pub source: ManifestSource,
    pub hashes: Vec<FileHash>,
    pub choices: Option<InstallerChoices>,
    pub patches: BTreeMap<String, String>,
    pub instructions: Option<String>,
    pub author: Option<String>,
    pub details: Option<ModDetails>,
    pub phase: u32,
    pub file_overrides: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModDetails {
    #[serde(rename = "type")]
    pub kind: Option<String>,
    pub category: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ManifestSource {
    #[serde(rename = "type")]
    pub kind: SourceKind,
    pub url: Option<String>,
    pub instructions: Option<String>,
    pub mod_id: Option<u64>,
    pub file_id: Option<u64>,
    pub update_policy: Option<UpdatePolicy>,
    pub adult_content: Option<bool>,
    pub md5: Option<String>,
    #[serde(alias = "logicalFileName")]
    pub logical_filename: Option<String>,
    pub file_size: Option<u64>,
    pub file_expression: Option<String>,
    pub tag: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Nexus,
    Bundle,
    Browse,
    Direct,
    #[default]
    Manual,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UpdatePolicy {
    Exact,
    Latest,
    Prefer,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FileHash {
    pub path: String,
    pub md5: Option<String>,
    pub xxh64: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstallerChoices {
    #[serde(rename = "type")]
    pub kind: String,
    pub options: Option<Vec<InstallerStep>>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstallerStep {
    pub name: String,
    pub groups: Vec<InstallerGroup>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstallerGroup {
    pub name: String,
    pub choices: Vec<InstallerOption>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InstallerOption {
    pub name: String,
    pub idx: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModRule {
    pub source: ModReference,
    #[serde(rename = "type")]
    pub kind: RuleKind,
    pub reference: ModReference,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleKind {
    Before,
    After,
    Requires,
    Conflicts,
    Recommends,
    Provides,
    #[default]
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModReference {
    #[serde(rename = "fileMD5", alias = "fileMd5")]
    pub file_md5: Option<String>,
    pub file_size: Option<u64>,
    pub game_id: Option<String>,
    pub version_match: Option<String>,
    #[serde(alias = "logicalFilename")]
    pub logical_file_name: Option<String>,
    pub file_expression: Option<String>,
    pub id: Option<String>,
    pub id_hint: Option<String>,
    pub md5_hint: Option<String>,
    pub tag: Option<String>,
    pub archive_id: Option<String>,
    pub repo: Option<RepositoryReference>,
    pub description: Option<String>,
    pub instructions: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepositoryReference {
    pub repository: String,
    pub game_id: Option<String>,
    pub mod_id: Option<String>,
    pub file_id: Option<String>,
    pub campaign: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Plugin {
    pub name: String,
    pub enabled: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginRules {
    pub plugins: Vec<PluginRuleEntry>,
    pub groups: Vec<PluginRuleEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PluginRuleEntry {
    pub name: String,
    pub group: Option<String>,
    pub after: Vec<PluginReference>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PluginReference {
    Name(String),
    Detailed {
        name: String,
        #[serde(default)]
        display: Option<String>,
        #[serde(default)]
        condition: Option<String>,
    },
}
