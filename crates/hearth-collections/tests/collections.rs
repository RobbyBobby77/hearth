use std::collections::HashSet;

use hearth_collections::{
    CollectionError, InstalledModInfo, Manifest, ModKey, ModReference, PlanWarning,
    PluginReference, PluginRule, RepositoryReference, RuleKind, Source, Summary, UpdatePolicy,
    match_existing, order_mods, order_mods_with_warnings, parse_manifest, plan,
    requirements_summary,
};

const GRAPHICS: &[u8] = include_bytes!("fixtures/skyrim-graphics.json");
const ORDERING: &[u8] = include_bytes!("fixtures/fallout-ordering.json");

#[test]
fn parses_vortex_fields_and_roundtrips_typed_data() {
    let manifest = parse_manifest(GRAPHICS).unwrap();
    assert_eq!(manifest.info.name, "Shader Workshop");
    assert!(
        manifest
            .collection_config
            .as_ref()
            .unwrap()
            .recommend_new_profile
    );
    assert_eq!(
        manifest.mods[0].source.update_policy,
        Some(UpdatePolicy::Prefer)
    );
    assert_eq!(
        manifest.mods[0].hashes[1].xxh64.as_deref(),
        Some("YXNkZmdoams=")
    );
    assert_eq!(manifest.mods[2].phase, 0);
    assert_eq!(manifest.mod_rules[0].kind, RuleKind::After);
    assert_eq!(
        manifest.mod_rules[2].reference.file_md5.as_deref(),
        Some("0224270375039fec82cd633f5e74f4ab")
    );
    let json = serde_json::to_value(&manifest).unwrap();
    assert_eq!(
        json["mods"][0]["source"]["logicalFilename"],
        "Community Shaders"
    );
    assert_eq!(
        json["modRules"][0]["source"]["logicalFileName"],
        "Community Shaders"
    );
    assert_eq!(
        json["modRules"][2]["reference"]["fileMD5"],
        "0224270375039fec82cd633f5e74f4ab"
    );
    assert!(json["mods"][0].get("futureField").is_none());
    let reparsed = parse_manifest(&serde_json::to_vec(&json).unwrap()).unwrap();
    assert_eq!(reparsed.mod_keys(), manifest.mod_keys());
}

#[test]
fn defaults_missing_fields_and_rejects_invalid_json() {
    let manifest = parse_manifest(b"\xef\xbb\xbf{}").unwrap();
    assert!(manifest.mods.is_empty());
    assert!(manifest.mod_rules.is_empty());
    assert!(manifest.plugins.is_none());
    assert!(matches!(
        parse_manifest(b"{"),
        Err(CollectionError::InvalidManifest { .. })
    ));
    assert!(matches!(
        parse_manifest(b"[]"),
        Err(CollectionError::InvalidManifest { .. })
    ));
}

#[test]
fn plans_sources_and_trailing_optional_phase() {
    let manifest = parse_manifest(GRAPHICS).unwrap();
    let keys = manifest.mod_keys();
    let required = plan(&manifest, &HashSet::new()).unwrap();
    assert_eq!(
        required
            .phases
            .iter()
            .map(|phase| phase.index)
            .collect::<Vec<_>>(),
        [0, 1, 2]
    );
    assert_eq!(required.phases[0].mods[0].key, keys[2]);
    assert_eq!(
        required.phases[1].mods[0].source,
        Source::Browse {
            url: "https://example.org/textures".into(),
            instructions: Some("Choose the 2K archive.".into()),
        }
    );
    assert_eq!(
        required.phases[1].mods[0].instructions.as_deref(),
        Some("Keep the default texture format.")
    );
    assert_eq!(
        required.phases[2].mods[1].source,
        Source::Bundle {
            path: "bundled/Bundled - Particle Patch 1.0".into(),
        }
    );
    assert!(matches!(
        required.phases[2].mods[2].source,
        Source::Direct { .. }
    ));
    let shader = &required.phases[2].mods[0];
    assert!(matches!(
        shader.source,
        Source::Nexus {
            mod_id: 86492,
            file_id: 700012,
            ..
        }
    ));
    let rendering = &shader.fomod_choices.as_ref().unwrap().steps[0];
    assert_eq!(rendering.name, "Rendering");
    assert_eq!(rendering.groups[1].name, "Compatibility");
    assert_eq!(rendering.groups[1].options, ["Wet Surfaces", "Terrain"]);
    assert_eq!(rendering.groups[1].indices, [Some(0), Some(3)]);

    let included = plan(&manifest, &HashSet::from([keys[6].clone()])).unwrap();
    let trailing = included.phases.last().unwrap();
    assert_eq!(trailing.index, 666);
    assert_eq!(trailing.mods.len(), 1);
    assert!(trailing.mods[0].optional);
    assert_eq!(
        trailing.mods[0].source,
        Source::Manual {
            url: None,
            instructions: Some("Import the supplied preset.".into()),
        }
    );
    assert!(!included.mod_order.contains(&keys[4]));
    assert!(included.mod_order.contains(&keys[6]));
}

#[test]
fn carries_plugin_order_flags_and_group_rules() {
    let install = plan(&parse_manifest(GRAPHICS).unwrap(), &HashSet::new()).unwrap();
    assert_eq!(
        install.plugin_order.as_ref().unwrap(),
        &["Skyrim.esm", "Particle Patch.esp", "Texture Test.esp"]
    );
    assert_eq!(install.plugins.as_ref().unwrap()[2].enabled, Some(false));
    let [PluginRule::Plugin(plugin), PluginRule::Group(group)] = &install.plugin_rules[..] else {
        panic!("expected a plugin rule and a group rule");
    };
    assert_eq!(plugin.group.as_deref(), Some("Shader Patches"));
    assert!(
        matches!(&plugin.after[1], PluginReference::Detailed { name, condition: Some(_), .. }
        if name == "Update.esm")
    );
    assert_eq!(group.after, [PluginReference::Name("Lighting".into())]);
    let serialized = serde_json::to_vec(&install).unwrap();
    let roundtrip: hearth_collections::InstallPlan = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(roundtrip.plugin_rules, install.plugin_rules);
    assert!(
        plan(&parse_manifest(ORDERING).unwrap(), &HashSet::new())
            .unwrap()
            .plugin_order
            .is_none()
    );
    assert!(install.archive_order.is_none());
}

#[test]
fn archive_load_order_is_optional_and_copied_when_present() {
    let bare = parse_manifest(br#"{"info":{"name":"Bare"},"mods":[]}"#).unwrap();
    assert!(bare.archive_load_order.is_none());
    assert!(plan(&bare, &HashSet::new()).unwrap().archive_order.is_none());
    let ordered = parse_manifest(
        br#"{"mods":[],"archiveLoadOrder":["ZebraClothes.archive","AlphaClothes.archive"]}"#,
    )
    .unwrap();
    assert_eq!(
        plan(&ordered, &HashSet::new()).unwrap().archive_order.unwrap(),
        ["ZebraClothes.archive", "AlphaClothes.archive"]
    );
}

#[test]
fn resolves_vortex_reference_identities_and_versions() {
    let manifest = parse_manifest(GRAPHICS).unwrap();
    let keys = manifest.mod_keys();
    let rules = &manifest.mod_rules;
    assert_eq!(
        manifest.resolve_reference(&rules[0].source),
        Some(keys[0].clone())
    );
    assert_eq!(
        manifest.resolve_reference(&rules[0].reference),
        Some(keys[2].clone())
    );
    assert_eq!(
        manifest.resolve_reference(&rules[1].source),
        Some(keys[1].clone())
    );
    assert_eq!(
        manifest.resolve_reference(&rules[1].reference),
        Some(keys[5].clone())
    );
    assert_eq!(
        manifest.resolve_reference(&rules[2].reference),
        Some(keys[5].clone())
    );
    let install = plan(&manifest, &HashSet::new()).unwrap();
    assert_eq!(install.mod_order, [2, 0, 3, 5, 1].map(|i| keys[i].clone()));

    let mut reference = ModReference {
        logical_file_name: Some("Community Shaders".into()),
        version_match: Some("2.0 - 3.0".into()),
        ..ModReference::default()
    };
    assert_eq!(manifest.resolve_reference(&reference), None);
    reference.md5_hint = manifest.mods[0].source.md5.clone();
    assert_eq!(
        manifest.resolve_reference(&reference),
        Some(keys[0].clone())
    );
    reference.md5_hint = None;
    reference.version_match = None;
    reference.file_md5 = Some("incorrect".into());
    assert_eq!(manifest.resolve_reference(&reference), None);

    let mut reference = ModReference {
        repo: Some(RepositoryReference {
            repository: "nexus".into(),
            mod_id: Some("32444".into()),
            file_id: Some("470600".into()),
            game_id: Some("skyrimse".into()),
            ..RepositoryReference::default()
        }),
        ..ModReference::default()
    };
    assert_eq!(
        manifest.resolve_reference(&reference),
        Some(keys[2].clone())
    );
    reference.repo.as_mut().unwrap().file_id = Some("999999".into());
    assert_eq!(manifest.resolve_reference(&reference), None);
}

#[test]
fn preserves_order_around_cycles_and_reports_removed_edges() {
    let manifest = parse_manifest(ORDERING).unwrap();
    let keys = manifest.mod_keys();
    let install = plan(&manifest, &HashSet::new()).unwrap();
    let expected = [4, 1, 2, 3, 0].map(|i| keys[i].clone());
    assert_eq!(install.mod_order, expected);
    assert_eq!(
        install.warnings,
        [PlanWarning::ModRuleCycle {
            before: keys[3].clone(),
            after: keys[1].clone(),
        }]
    );
    assert_eq!(install.mod_rules[4].kind, RuleKind::Requires);
    let reversed: Vec<_> = keys.iter().rev().cloned().collect();
    assert_eq!(order_mods(&manifest, &reversed).unwrap(), expected);
    assert_eq!(
        order_mods_with_warnings(&manifest, &reversed).unwrap().1,
        install.warnings
    );
}

#[test]
fn picks_exact_name_and_version_only_after_hash_and_nexus_ids() {
    let manifest = parse_manifest(GRAPHICS).unwrap();
    let keys = manifest.mod_keys();
    let install = plan(&manifest, &HashSet::new()).unwrap();
    let installed = [
        InstalledModInfo {
            mod_id: 1,
            nexus_mod_id: Some(86492),
            nexus_file_id: Some(700012),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 2,
            md5: manifest.mods[0]
                .source
                .md5
                .as_ref()
                .map(|hash| hash.to_uppercase()),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 3,
            nexus_mod_id: Some(1),
            nexus_file_id: Some(470600),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 4,
            nexus_mod_id: Some(32444),
            nexus_file_id: Some(470600),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 5,
            logical_name: Some("Texture Pack 2K".into()),
            version: Some("Summer Edition".into()),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 6,
            logical_name: Some("All in one Address Library".into()),
            version: Some("11.0.0".into()),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 7,
            logical_name: Some("Texture Pack 2K".into()),
            version: Some("Winter Edition".into()),
            ..InstalledModInfo::default()
        },
        InstalledModInfo {
            mod_id: 8,
            md5: manifest.mods[5].source.md5.clone(),
            ..InstalledModInfo::default()
        },
    ];
    assert_eq!(
        match_existing(&install, &installed),
        [
            (keys[2].clone(), 4),
            (keys[3].clone(), 5),
            (keys[0].clone(), 2),
            (keys[5].clone(), 8),
        ]
    );
    assert_eq!(
        match_existing(&install, &installed[5..6]),
        [(keys[2].clone(), 6)]
    );
    assert_eq!(match_existing(&install, &installed[6..7]), []);
}

#[test]
fn counts_selected_mods_and_reports_known_download_bytes() {
    let manifest = parse_manifest(GRAPHICS).unwrap();
    let install = plan(&manifest, &manifest.mod_keys().into_iter().collect()).unwrap();
    assert_eq!(install.phases.last().unwrap().mods.len(), 2);
    assert_eq!(
        requirements_summary(&install),
        Summary {
            total_mods: 7,
            nexus_mods: 3,
            bundled: 1,
            external: 3,
            total_download_bytes: 11_300,
            optional_count: 2,
        }
    );
}

#[test]
fn handles_duplicate_keys_and_excludes_the_correct_optional_entry() {
    let base = parse_manifest(br#"{"mods":[
        {"name":"Textures","source":{"type":"nexus","modId":36,"fileId":111,"logicalFilename":"Textures"}},
        {"name":"Textures","optional":true,"source":{"type":"nexus","modId":36,"fileId":112,"logicalFilename":"Textures"}},
        {"name":"Textures","optional":true,"source":{"type":"nexus","modId":36,"fileId":113,"logicalFilename":"Textures"}}
    ]}"#).unwrap();
    let mut manifest = Manifest {
        mod_rules: vec![],
        ..base
    };
    let keys = manifest.mod_keys();
    assert_eq!(keys.iter().collect::<HashSet<_>>().len(), 3);
    manifest.mods.swap(0, 1);
    assert_eq!(
        manifest.mod_keys(),
        [keys[1].clone(), keys[0].clone(), keys[2].clone()]
    );
    let install = plan(&manifest, &HashSet::from([keys[1].clone()])).unwrap();
    assert_eq!(install.phases[0].mods[0].key, keys[0]);
    assert_eq!(install.phases[1].mods[0].key, keys[1]);
    assert!(matches!(
        order_mods(&manifest, &[ModKey("absent".into())]),
        Err(CollectionError::UnknownModKey { .. })
    ));
}

#[test]
fn validates_required_source_fields_and_bundle_paths() {
    for (source, expected_path_error) in [
        (r#"{"type":"bundle","fileExpression":"..\\escaped"}"#, true),
        (r#"{"type":"bundle","fileExpression":"C:/elsewhere"}"#, true),
        (r#"{"type":"nexus","modId":32}"#, false),
        (r#"{"type":"browse"}"#, false),
    ] {
        let manifest =
            parse_manifest(format!(r#"{{"mods":[{{"source":{source}}}]}}"#).as_bytes()).unwrap();
        let error = plan(&manifest, &HashSet::new()).unwrap_err();
        assert_eq!(
            matches!(error, CollectionError::InvalidBundlePath { .. }),
            expected_path_error
        );
    }
}

#[test]
fn keeps_optional_phase_after_large_required_phase() {
    let manifest = parse_manifest(br#"{"mods":[{"phase":666},{"optional":true}]}"#).unwrap();
    let install = plan(&manifest, &manifest.mod_keys().into_iter().collect()).unwrap();
    assert_eq!(
        install
            .phases
            .iter()
            .map(|phase| phase.index)
            .collect::<Vec<_>>(),
        [666, 667]
    );
}
