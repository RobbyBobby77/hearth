//! Build a Vortex-compatible `collection.json` from the current setup.
//!
//! Mod order is expressed as `after` rules on portable Nexus file IDs or
//! bundle tags. Rules skip past optional predecessors to keep the chosen order.

use std::io::{Seek, Write};

use crate::manifest::{
    CollectionInfo, CollectionMod, InstallerChoices, InstallerGroup, InstallerOption,
    InstallerStep, Manifest, ManifestSource, ModDetails, ModReference, ModRule, Plugin,
    RepositoryReference, RuleKind,
    SourceKind, UpdatePolicy,
};
use crate::{CollectionError, FomodChoices, bundle_path};

/// One mod the user chose to put in a collection, lowest priority first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftMod {
    pub name: String,
    pub version: String,
    pub optional: bool,
    pub instructions: Option<String>,
    pub author: Option<String>,
    pub category: Option<String>,
    pub source: DraftSource,
    pub fomod: Option<FomodChoices>,
}

/// Where a recipient gets the mod.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftSource {
    /// A specific Nexus Mods file. The archive is not copied into the collection.
    Nexus {
        mod_id: u64,
        file_id: u64,
        md5: Option<String>,
        file_size: Option<u64>,
    },
    /// A file shipped in the archive's `bundled/` folder. `file_name` is a single
    /// path segment, the name used both as `fileExpression` and as the zip entry.
    Bundle { file_name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftPlugin {
    pub name: String,
    pub enabled: bool,
}

/// The current setup, reduced to what a collection can carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub name: String,
    pub summary: String,
    pub version: String,
    pub author: String,
    pub domain_name: String,
    pub mods: Vec<DraftMod>,
    pub plugins: Option<Vec<DraftPlugin>>,
}

/// Builds `collection.json`. `mods` is deployment order, lowest priority first.
pub fn manifest_from_draft(draft: &Draft) -> Result<Manifest, CollectionError> {
    let name = draft.name.trim();
    if name.is_empty() {
        return Err(authoring("Give the collection a name."));
    }
    let version = draft.version.trim();
    if version.is_empty() {
        return Err(authoring("Give the collection a version."));
    }
    if draft.mods.is_empty() {
        return Err(authoring("Pick at least one mod."));
    }

    let mut mods = Vec::with_capacity(draft.mods.len());
    for entry in &draft.mods {
        let mod_name = entry.name.trim();
        if mod_name.is_empty() {
            return Err(authoring("A selected mod has no name."));
        }
        let version = entry.version.clone();
        let source = match &entry.source {
            DraftSource::Nexus { mod_id, file_id, md5, file_size } => {
                if *mod_id == 0 || *file_id == 0 {
                    return Err(authoring(format!(
                        "{mod_name} needs a Nexus mod id and file id, or it has to be bundled."
                    )));
                }
                ManifestSource {
                    kind: SourceKind::Nexus,
                    mod_id: Some(*mod_id),
                    file_id: Some(*file_id),
                    md5: md5.clone(),
                    file_size: *file_size,
                    update_policy: Some(UpdatePolicy::Exact),
                    ..ManifestSource::default()
                }
            }
            DraftSource::Bundle { file_name } => {
                bundle_path(mod_name, file_name)?;
                ManifestSource {
                    kind: SourceKind::Bundle,
                    file_expression: Some(file_name.clone()),
                    tag: Some(uuid::Uuid::new_v4().to_string()),
                    update_policy: Some(UpdatePolicy::Exact),
                    ..ManifestSource::default()
                }
            }
        };
        let instructions = entry
            .instructions
            .as_deref()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        mods.push(CollectionMod {
            name: mod_name.to_owned(),
            version,
            optional: entry.optional,
            domain_name: draft.domain_name.clone(),
            source,
            choices: entry.fomod.as_ref().map(installer_choices),
            instructions,
            author: entry.author.clone().filter(|author| !author.trim().is_empty()),
            details: entry.category.as_ref().and_then(|category| {
                let category = category.trim();
                (!category.is_empty()).then(|| ModDetails {
                    category: Some(category.to_owned()),
                    ..ModDetails::default()
                })
            }),
            ..CollectionMod::default()
        });
    }

    let mut mod_rules = Vec::new();
    for (index, entry) in mods.iter().enumerate() {
        for earlier in mods[..index].iter().rev() {
            mod_rules.push(ModRule {
                source: reference(entry),
                kind: RuleKind::After,
                reference: reference(earlier),
            });
            if !earlier.optional {
                break;
            }
        }
    }

    Ok(Manifest {
        info: CollectionInfo {
            author: draft.author.trim().to_owned(),
            name: name.to_owned(),
            description: draft.summary.trim().to_owned(),
            domain_name: draft.domain_name.clone(),
            version: version.to_owned(),
            ..CollectionInfo::default()
        },
        mods,
        mod_rules,
        plugins: draft.plugins.as_ref().map(|plugins| {
            plugins
                .iter()
                .map(|plugin| Plugin {
                    name: plugin.name.clone(),
                    enabled: Some(plugin.enabled),
                })
                .collect()
        }),
        ..Manifest::default()
    })
}

/// True when `file_name` can be a `bundled/` entry (`collection.json` will point at it).
pub fn valid_bundle_file_name(file_name: &str) -> bool {
    bundle_path("mod", file_name).is_ok()
}

/// Packs `collection.json` and `bundled/<file name>` into a zip Vortex and Hearth can read.
/// The collection image stays out of this archive so an installer does not deploy it.
pub fn write_collection_zip<W: Write + Seek>(
    manifest: &Manifest,
    bundles: &[(&str, &[u8])],
    writer: W,
) -> Result<W, CollectionError> {
    write_zip(manifest, bundles, writer, |bytes| Ok(*bytes))
}

/// Opens each bundled file only when the ZIP writer is ready for its contents.
pub fn write_collection_zip_from_files<W: Write + Seek>(
    manifest: &Manifest,
    bundles: &[(&str, &std::path::Path)],
    writer: W,
) -> Result<W, CollectionError> {
    write_zip(manifest, bundles, writer, |path| std::fs::File::open(path))
}

fn write_zip<W: Write + Seek, B, R: std::io::Read>(
    manifest: &Manifest,
    bundles: &[(&str, B)],
    writer: W,
    mut open: impl FnMut(&B) -> std::io::Result<R>,
) -> Result<W, CollectionError> {
    for (file_name, _) in bundles {
        bundle_path("collection", file_name)?;
    }
    let mut zip = zip::ZipWriter::new(writer);
    let manifest_options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated);
    // Bundles are the zip, 7z or rar archives mods were installed from, so
    // they're already compressed: deflating them again takes minutes for
    // large ones and saves almost nothing.
    let bundle_options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(true);
    zip.start_file("collection.json", manifest_options).map_err(zip_error)?;
    serde_json::to_writer_pretty(&mut zip, manifest).map_err(|error| authoring(error.to_string()))?;
    for (file_name, source) in bundles {
        let mut file = open(source).map_err(|error| authoring(error.to_string()))?;
        zip.start_file(format!("bundled/{file_name}"), bundle_options).map_err(zip_error)?;
        std::io::copy(&mut file, &mut zip).map_err(|error| authoring(error.to_string()))?;
    }
    zip.finish().map_err(zip_error)
}

fn reference(entry: &CollectionMod) -> ModReference {
    let source = &entry.source;
    let repo = (source.kind == SourceKind::Nexus).then(|| RepositoryReference {
        repository: "nexus".into(),
        game_id: Some(entry.domain_name.clone()),
        mod_id: source.mod_id.map(|id| id.to_string()),
        file_id: source.file_id.map(|id| id.to_string()),
        ..RepositoryReference::default()
    });
    ModReference {
        file_md5: source.md5.clone(),
        repo,
        tag: source.tag.clone(),
        ..ModReference::default()
    }
}

fn installer_choices(choices: &FomodChoices) -> InstallerChoices {
    InstallerChoices {
        kind: "fomod".into(),
        options: Some(
            choices
                .steps
                .iter()
                .map(|step| InstallerStep {
                    name: step.name.clone(),
                    groups: step
                        .groups
                        .iter()
                        .map(|group| InstallerGroup {
                            name: group.name.clone(),
                            choices: group
                                .options
                                .iter()
                                .enumerate()
                                .map(|(index, name)| InstallerOption {
                                    name: name.clone(),
                                    idx: group.indices.get(index).copied().flatten(),
                                })
                                .collect(),
                        })
                        .collect(),
                })
                .collect(),
        ),
    }
}

fn authoring(message: impl Into<String>) -> CollectionError {
    CollectionError::Authoring { message: message.into() }
}

fn zip_error(error: zip::result::ZipError) -> CollectionError {
    authoring(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::io::Cursor;

    use zip::ZipArchive;

    use super::*;
    use crate::{FomodGroup, FomodStep, Source, plan};

    fn fomod() -> FomodChoices {
        FomodChoices {
            steps: vec![FomodStep {
                name: "Lighting".into(),
                groups: vec![FomodGroup {
                    name: "Style".into(),
                    options: vec!["Dark".into(), "Candle smoke".into()],
                    indices: vec![Some(1), Some(0)],
                }],
            }],
        }
    }

    fn sample() -> Draft {
        Draft {
            name: "Riverhold".into(),
            summary: "A small lighting setup.".into(),
            version: "1.2.0".into(),
            author: "Curator".into(),
            domain_name: "skyrimspecialedition".into(),
            mods: vec![
                DraftMod {
                    name: "Address Library".into(),
                    version: "11".into(),
                    optional: false,
                    instructions: Some("  ".into()),
                    author: Some("meh321".into()),
                    category: Some("Utilities".into()),
                    source: DraftSource::Nexus {
                        mod_id: 32444,
                        file_id: 470600,
                        md5: None,
                        file_size: Some(1400),
                    },
                    fomod: None,
                },
                DraftMod {
                    name: "Lighting Overhaul".into(),
                    version: "2.0".into(),
                    optional: false,
                    instructions: Some("Pick the dark preset.".into()),
                    author: Some("Tester".into()),
                    category: Some("Visuals".into()),
                    source: DraftSource::Bundle { file_name: "Lighting FOMOD.zip".into() },
                    fomod: Some(fomod()),
                },
                DraftMod {
                    name: "Optional Snow".into(),
                    version: "1.1".into(),
                    optional: true,
                    instructions: None,
                    author: None,
                    category: None,
                    source: DraftSource::Nexus {
                        mod_id: 3333,
                        file_id: 33,
                        md5: Some("abc".into()),
                        file_size: Some(80),
                    },
                    fomod: None,
                },
            ],
            plugins: Some(vec![
                DraftPlugin { name: "Skyrim.esm".into(), enabled: true },
                DraftPlugin { name: "LightingCore.esm".into(), enabled: true },
                DraftPlugin { name: "Snow.esp".into(), enabled: false },
            ]),
        }
    }

    fn names(manifest: &Manifest, order: &[crate::ModKey]) -> Vec<String> {
        let keys = manifest.mod_keys();
        order
            .iter()
            .map(|key| {
                manifest.mods[keys.iter().position(|candidate| candidate == key).unwrap()]
                    .name
                    .clone()
            })
            .collect()
    }

    #[test]
    fn export_round_trip_keeps_order_fomod_and_optional_mods() {
        let draft = sample();
        let manifest = manifest_from_draft(&draft).unwrap();
        let bytes = serde_json::to_vec(&manifest).unwrap();
        let parsed = crate::parse_manifest(&bytes).unwrap();
        assert_eq!(parsed.info.name, "Riverhold");
        assert_eq!(parsed.info.version, "1.2.0");
        assert_eq!(parsed.info.description, "A small lighting setup.");

        let all = parsed.mod_keys().into_iter().collect::<HashSet<_>>();
        let included = plan(&parsed, &all).unwrap();
        assert_eq!(
            names(&parsed, &included.mod_order),
            ["Address Library", "Lighting Overhaul", "Optional Snow"]
        );
        let lighting = included
            .phases
            .iter()
            .flat_map(|phase| &phase.mods)
            .find(|entry| entry.name == "Lighting Overhaul")
            .unwrap();
        assert_eq!(lighting.fomod_choices, Some(fomod()));
        assert_eq!(lighting.instructions.as_deref(), Some("Pick the dark preset."));
        assert!(matches!(lighting.source, Source::Bundle { ref path } if path == "bundled/Lighting FOMOD.zip"));
        let library = included
            .phases
            .iter()
            .flat_map(|phase| &phase.mods)
            .find(|entry| entry.name == "Address Library")
            .unwrap();
        assert!(matches!(
            library.source,
            Source::Nexus { mod_id: 32444, file_id: 470600, size: Some(1400), .. }
        ));
        assert!(!library.optional);
        let snow = included
            .phases
            .iter()
            .flat_map(|phase| &phase.mods)
            .find(|entry| entry.name == "Optional Snow")
            .unwrap();
        assert!(snow.optional);
        assert_eq!(
            included.plugins.unwrap(),
            vec![
                Plugin { name: "Skyrim.esm".into(), enabled: Some(true) },
                Plugin { name: "LightingCore.esm".into(), enabled: Some(true) },
                Plugin { name: "Snow.esp".into(), enabled: Some(false) },
            ]
        );
        assert_eq!(
            included.plugin_order.unwrap(),
            ["Skyrim.esm", "LightingCore.esm", "Snow.esp"]
        );

        let required = plan(&parsed, &HashSet::new()).unwrap();
        assert_eq!(names(&parsed, &required.mod_order), ["Address Library", "Lighting Overhaul"]);
        assert!(required.phases.iter().flat_map(|phase| &phase.mods).all(|entry| !entry.optional));
    }

    #[test]
    fn dropping_an_optional_mod_in_the_middle_keeps_the_others_in_order() {
        let mut draft = sample();
        draft.mods[1].optional = true;
        draft.mods[2].optional = false;
        let manifest = manifest_from_draft(&draft).unwrap();
        let parsed = crate::parse_manifest(&serde_json::to_vec(&manifest).unwrap()).unwrap();
        let required = plan(&parsed, &HashSet::new()).unwrap();
        assert_eq!(names(&parsed, &required.mod_order), ["Address Library", "Optional Snow"]);
        let all = parsed.mod_keys().into_iter().collect::<HashSet<_>>();
        let included = plan(&parsed, &all).unwrap();
        assert_eq!(
            names(&parsed, &included.mod_order),
            ["Address Library", "Lighting Overhaul", "Optional Snow"]
        );
    }

    #[test]
    fn vortex_export_keeps_bundled_file_expression_and_fresh_install_mode() {
        let manifest = manifest_from_draft(&sample()).unwrap();
        let json = serde_json::to_value(manifest).unwrap();
        let bundled = &json["mods"][1];
        let source = &bundled["source"];
        // Vortex's collectionModToRule drops the file expression when the
        // update policy is not exact and a logical filename is present.
        assert!(source["updatePolicy"] == "exact" || source.get("logicalFilename").is_none());
        assert_eq!(source["fileExpression"], "Lighting FOMOD.zip");
        assert!(bundled.get("hashes").is_none(), "no clone file list was captured");
    }

    #[test]
    fn vortex_rules_identify_renamed_nexus_mods_by_repository_file() {
        let mut draft = sample();
        draft.mods[0].name = "Curator's local name".into();
        let manifest = manifest_from_draft(&draft).unwrap();
        let reference = &manifest.mod_rules[0].reference;
        let repo = reference.repo.as_ref().expect("Vortex can match exact Nexus file IDs independently of display names");
        assert_eq!(repo.repository, "nexus");
        assert_eq!(repo.mod_id.as_deref(), Some("32444"));
        assert_eq!(repo.file_id.as_deref(), Some("470600"));
        assert!(reference.logical_file_name.is_none());
        assert!(reference.version_match.is_none());
    }

    #[test]
    fn vortex_rules_connect_required_mods_across_skipped_optionals() {
        let mut draft = sample();
        draft.mods[1].optional = true;
        draft.mods[2].optional = false;
        let manifest = manifest_from_draft(&draft).unwrap();
        // The installer only attaches an ordering rule when its source is
        // installed. The endpoints must match directly when a middle mod is absent.
        assert!(manifest.mod_rules.iter().any(|rule| {
            crate::reference::resolve(&manifest, &rule.source) == Some(2)
                && crate::reference::resolve(&manifest, &rule.reference) == Some(0)
        }));
    }

    #[test]
    fn vortex_export_omits_absent_optional_fields() {
        let mut draft = sample();
        draft.plugins = None;
        let manifest = manifest_from_draft(&draft).unwrap();
        let json = serde_json::to_value(manifest).unwrap();
        assert!(json.get("plugins").is_none());
        assert!(json.get("collectionConfig").is_none());
        let nexus = &json["mods"][0];
        for key in ["url", "md5", "tag"] {
            assert!(nexus["source"].get(key).is_none(), "{key} must be absent");
        }
        assert!(nexus.get("instructions").is_none());
        assert!(nexus.get("choices").is_none());
        assert!(nexus["details"].get("type").is_none());
        assert!(json["modRules"][0]["reference"].get("fileMD5").is_none());
        assert!(json["mods"][1]["choices"].is_object());
        assert_eq!(json["mods"][2]["source"]["md5"], "abc");
        assert_eq!(json["modRules"][1]["source"]["fileMD5"], "abc");
    }

    #[test]
    fn zip_round_trip_contains_only_the_manifest_and_bundles() {
        let manifest = manifest_from_draft(&sample()).unwrap();
        let packed = write_collection_zip(
            &manifest,
            &[("Lighting FOMOD.zip", b"fomod-bytes")],
            Cursor::new(Vec::new()),
        )
        .unwrap()
        .into_inner();
        let mut archive = ZipArchive::new(Cursor::new(packed)).unwrap();
        let mut names = (0..archive.len())
            .map(|index| archive.by_index(index).unwrap().name().unwrap().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["bundled/Lighting FOMOD.zip", "collection.json"]);
        let mut json = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("collection.json").unwrap(), &mut json).unwrap();
        let parsed = crate::parse_manifest(json.as_bytes()).unwrap();
        let plan = plan(&parsed, &parsed.mod_keys().into_iter().collect()).unwrap();
        assert_eq!(names_of(&parsed, &plan), ["Address Library", "Lighting Overhaul", "Optional Snow"]);
        let mut bundled = Vec::new();
        std::io::Read::read_to_end(
            &mut archive.by_name("bundled/Lighting FOMOD.zip").unwrap(),
            &mut bundled,
        )
        .unwrap();
        assert_eq!(bundled, b"fomod-bytes");
    }

    #[test]
    fn bundles_are_stored_as_is_and_the_manifest_is_compressed() {
        let manifest = manifest_from_draft(&sample()).unwrap();
        let packed = write_collection_zip(
            &manifest,
            &[("Lighting FOMOD.zip", &[7_u8; 64 * 1024][..])],
            Cursor::new(Vec::new()),
        )
        .unwrap()
        .into_inner();
        let mut archive = ZipArchive::new(Cursor::new(packed)).unwrap();
        let bundle = archive.by_name("bundled/Lighting FOMOD.zip").unwrap();
        assert_eq!(bundle.compression(), zip::CompressionMethod::Stored);
        assert_eq!(bundle.compressed_size(), 64 * 1024);
        drop(bundle);
        let json = archive.by_name("collection.json").unwrap();
        assert_eq!(json.compression(), zip::CompressionMethod::Deflated);
    }

    fn names_of(manifest: &Manifest, plan: &crate::InstallPlan) -> Vec<String> {
        names(manifest, &plan.mod_order)
    }

    #[test]
    fn rejects_an_empty_collection_and_an_unsafe_bundle_name() {
        let mut draft = sample();
        draft.mods.clear();
        assert!(manifest_from_draft(&draft).is_err());
        draft = sample();
        draft.mods[1].source = DraftSource::Bundle { file_name: "../escape.zip".into() };
        assert!(manifest_from_draft(&draft).is_err());
        draft.version.clear();
        draft.mods[1].source = DraftSource::Bundle { file_name: "Lighting FOMOD.zip".into() };
        assert!(manifest_from_draft(&draft).is_err());
    }
}
