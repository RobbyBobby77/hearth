use super::*;
use hearth_core::{DeployTarget, NexusRef};

const MANIFEST: &[u8] = br#"{
    "info": {"name":"Test Collection"},
    "mods": [
        {"name":"Armor","version":"1","source":{"type":"nexus","modId":23,"fileId":42}},
        {"name":"Lighting","phase":1,"source":{"type":"nexus","modId":24,"fileId":43}},
        {"name":"Bundle","phase":1,"source":{"type":"bundle","fileExpression":"Tweaks.zip"}},
        {"name":"Manual","phase":1,"source":{"type":"manual"}},
        {"name":"Optional","optional":true,"source":{"type":"nexus","modId":25,"fileId":44}}
    ]
}"#;

fn session(id: &str) -> Session {
    let manifest = hearth_collections::parse_manifest(MANIFEST).unwrap();
    let selection = HashSet::from([manifest.mod_keys()[4].clone()]);
    let plan = hearth_collections::plan(&manifest, &selection).unwrap();
    let game = hearth_games::find_game(&GameId::new("skyrimse")).unwrap();
    let phases = plan.phases.iter().map(|p| p.index).collect();
    let items = plan
        .phases
        .iter()
        .flat_map(|p| {
            p.mods.iter().map(|m| Item {
                key: m.key.0.clone(),
                planned: m.clone(),
                phase: p.index,
                state: CollectionItemState::Pending,
                received: 0,
                total: m.download_size,
                error: None,
                url: None,
                download: None,
                installed_mod: None,
                root: None,
            })
        })
        .collect();
    Session {
        id: id.into(),
        prepared: Arc::new(Prepared {
            slug: "testcol".into(),
            revision: 3,
            domain: game.nexus_domain.clone(),
            game,
            name: manifest.info.name.clone(),
            author: "Tester".into(),
            summary: String::new(),
            image: None,
            adult: false,
            manifest,
            extracted: PathBuf::from("collection/x"),
        }),
        plan,
        items,
        phases,
        phase_pos: 1,
        stage: CollectionStage::Deploying,
        error: None,
        updated_at: persistence::now(),
        target_profile: Some(17),
        paused: false,
        driving: false,
        active: None,
        notify: Arc::new(Notify::new()),
        cancel: Arc::default(),
        guide_total: 0,
        limited_until: None,
    }
}

#[test]
fn persists_checkpoints_and_failure_details() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("collections.json");
    let store = hearth_core::store::Store::open_in_memory().unwrap();
    let cols = Collections::load(file.clone(), &store);
    let mut s = session("active");
    s.items[0].state = CollectionItemState::Installed;
    s.items[0].installed_mod = Some(17);
    lock(&cols.sessions).insert(s.id.clone(), s);
    cols.save().unwrap();

    let mut s = session("terminal");
    s.stage = CollectionStage::Failed;
    s.items[1].state = CollectionItemState::Failed;
    s.items[1].error = Some("Archive was corrupt".into());
    lock(&cols.sessions).insert(s.id.clone(), s);
    cols.save().unwrap(); // Replaces an existing book atomically.

    let restored = Collections::load(file, &store);
    let sessions = lock(&restored.sessions);
    let s = &sessions["active"];
    assert_eq!(s.stage, CollectionStage::Deploying);
    assert_eq!(progress(s).stage, CollectionStage::Paused);
    assert_eq!(s.phase_pos, 1);
    assert_eq!(s.target_profile, Some(17));
    assert_eq!(s.items[0].installed_mod, Some(17));
    assert_eq!(s.prepared.extracted, PathBuf::from("collection/x"));
    assert_eq!(s.prepared.revision, 3);
    assert_eq!(s.prepared.manifest.mods.len(), 5);
    assert!(s.plan.phases[2].mods[0].optional);
    assert_eq!(
        progress(&sessions["terminal"]).stage,
        CollectionStage::Failed
    );
    assert_eq!(
        sessions["terminal"].items[1].error.as_deref(),
        Some("Archive was corrupt")
    );
}

#[test]
fn blocks_profile_changes_for_running_sessions_and_pauses_on_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let store = hearth_core::store::Store::open_in_memory().unwrap();
    let cols = Collections::load(dir.path().join("collections.json"), &store);
    let mut s = session("running");
    let game = s.prepared.game.id.clone();
    assert!(s.check_profile(17).is_ok());
    s.driving = true;
    lock(&cols.sessions).insert(s.id.clone(), s);
    assert!(cols.allow_profile_change(&game).is_err());
    assert!(cols.allow_profile_change(&GameId::new("fallout4")).is_ok());
    {
        let mut sessions = lock(&cols.sessions);
        let s = sessions.get_mut("running").unwrap();
        assert!(s.check_profile(18).is_err());
        assert_eq!(progress(s).stage, CollectionStage::Paused);
        assert!(s.error.is_some());
        assert_eq!(s.target_profile, Some(17));
    }
    assert!(cols.allow_profile_change(&game).is_err());
    drop(DriverGuard(&cols, "running"));
    assert!(cols.allow_profile_change(&game).is_ok());
}

#[test]
fn older_checkpoints_adopt_the_selected_profile_at_load() {
    use hearth_core::store::GameInstall;
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("collections.json");
    let store = hearth_core::store::Store::open_in_memory().unwrap();
    let s = session("legacy");
    let game = s.prepared.game.id.clone();
    let first = store.create_profile(&game, "First").unwrap().id;
    let second = store.create_profile(&game, "Second").unwrap().id;
    let mut install = GameInstall {
        game,
        path: dir.path().join("game"),
        store: hearth_core::GameStore::Manual,
        staging_dir: None,
        active_profile: Some(second),
    };
    store.upsert_install(&install).unwrap();
    let mut json = serde_json::to_value(&s).unwrap();
    json.as_object_mut().unwrap().remove("target_profile");
    std::fs::write(&file, serde_json::json!({"legacy": json}).to_string()).unwrap();
    let restored = Collections::load(file.clone(), &store);
    assert_eq!(lock(&restored.sessions)["legacy"].target_profile, Some(second));
    install.active_profile = Some(first);
    store.upsert_install(&install).unwrap();
    let restored = Collections::load(file, &store);
    assert_eq!(lock(&restored.sessions)["legacy"].target_profile, Some(second));
}

#[test]
fn prunes_old_history_and_keeps_recent_and_unfinished_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("collections.json");
    let store = hearth_core::store::Store::open_in_memory().unwrap();
    let cols = Collections::load(file.clone(), &store);
    let old = persistence::now() - 8 * 24 * 60 * 60 * 1_000;
    let mut sessions = lock(&cols.sessions);
    for i in 0..10 {
        let mut s = session(&format!("old-{i}"));
        s.stage = CollectionStage::Cancelled;
        s.updated_at = old + i;
        sessions.insert(s.id.clone(), s);
    }
    let mut recent = session("recent");
    recent.stage = CollectionStage::Done;
    sessions.insert(recent.id.clone(), recent);
    let mut unfinished = session("unfinished");
    unfinished.updated_at = old;
    sessions.insert(unfinished.id.clone(), unfinished);
    drop(sessions);
    cols.save().unwrap();

    let restored = Collections::load(file, &store);
    let sessions = lock(&restored.sessions);
    assert_eq!(sessions.len(), 6);
    assert!(sessions.contains_key("old-9"));
    assert!(!sessions.contains_key("old-0"));
    assert!(sessions["unfinished"].paused);
    assert!(!sessions["recent"].paused);
}

#[test]
fn resumes_with_present_mods_and_rewinds_for_missing_ones() {
    let mut s = session("resume");
    s.phase_pos = 2;
    s.stage = CollectionStage::Ordering;
    s.items[0].state = CollectionItemState::Installed;
    s.items[0].installed_mod = Some(17);
    s.items[1].state = CollectionItemState::Installing;
    s.items[2].state = CollectionItemState::Installing;
    s.items[3].state = CollectionItemState::Skipped;
    s.items[4].state = CollectionItemState::Downloading;
    s.items[4].download = Some(80);
    s.items[4].received = 5;

    let installed = |id, source| ModRecord {
        id,
        game: s.prepared.game.id.clone(),
        name: "Fixture mod".into(),
        version: None,
        author: None,
        source: Some(source),
        staging_dir: "staging".into(),
        target: DeployTarget::ModDir,
        installed_at: 0,
        category_id: None,
    };
    let mods = [
        installed(17, ModSource::Nexus(NexusRef {
            domain: s.prepared.domain.clone(),
            mod_id: 23,
            file_id: Some(999),
        })),
        installed(
            31,
            ModSource::Nexus(NexusRef {
                domain: s.prepared.domain.clone(),
                mod_id: 24,
                file_id: Some(43),
            }),
        ),
        installed(
            32,
            ModSource::Archive {
                path: s.prepared.extracted.join("bundled/Tweaks.zip"),
            },
        ),
    ];
    reconcile(&mut s, &mods);

    assert_eq!(s.phase_pos, 0);
    assert_eq!(s.stage, CollectionStage::Downloading);
    assert_eq!(s.items[0].state, CollectionItemState::Pending);
    assert_eq!(s.items[0].installed_mod, None);
    assert_eq!(s.items[1].state, CollectionItemState::Installed);
    assert_eq!(s.items[1].installed_mod, Some(31));
    assert_eq!(s.items[2].installed_mod, Some(32));
    assert_eq!(s.items[3].state, CollectionItemState::Skipped);
    assert_eq!(s.items[4].state, CollectionItemState::Pending);
    assert_eq!(s.items[4].download, None);
    assert_eq!(s.items[4].received, 0);
}

#[test]
fn folder_choices_end_when_nothing_can_finish_them() {
    let root = |session: &str| {
        Some(crate::dto::RootChoiceView {
            session: session.into(),
            name: "Bundle".into(),
            tree: vec!["Data/".into()],
        })
    };
    let mut s = session("roots");
    s.items[0].state = CollectionItemState::WaitingUser;
    s.items[0].root = root("waiting");
    s.items[1].state = CollectionItemState::Skipped;
    s.items[1].root = root("skipped");
    assert_eq!(take_abandoned_roots(&mut s), ["skipped"]);
    assert!(s.items[0].root.is_some());
    assert!(progress(&s).items[0].needs_root);

    s.stage = CollectionStage::Cancelled;
    assert_eq!(take_abandoned_roots(&mut s), ["waiting"]);
    assert!(s.items.iter().all(|i| i.root.is_none()));

    let mut paused = session("paused");
    paused.items[0].state = CollectionItemState::WaitingUser;
    paused.items[0].root = root("paused");
    paused.paused = true;
    assert_eq!(take_abandoned_roots(&mut paused), ["paused"]);
}

#[test]
fn a_new_revision_finds_the_bundled_mod_an_earlier_revision_installed() {
    let record = |id, name: &str, path: &str| ModRecord {
        id,
        game: GameId::new("skyrimse"),
        name: name.into(),
        version: Some("1".into()),
        author: None,
        source: Some(ModSource::Archive { path: PathBuf::from(path) }),
        staging_dir: "staging".into(),
        target: DeployTarget::ModDir,
        installed_at: 0,
        category_id: None,
    };
    let member = |slug: &str, name: &str| CollectionMembership {
        slug: Some(slug.into()),
        revision: Some(1),
        name: name.into(),
        tested_version: None,
    };
    let mods = [
        record(5, "Bundled Tweaks", "tmp/collections/testcol-1/gen/x/bundled/BundledTweaks.zip"),
        record(6, "Bundled Tweaks (copy)", "tmp/collections/testcol-1/gen/x/bundled/BundledTweaks.zip"),
        record(7, "Other Tweaks", "tmp/collections/othercol-1/gen/x/bundled/BundledTweaks.zip"),
        record(8, "Picked", "tmp/collections/local-aaaa/x/bundled/Choices.zip"),
    ];
    let members = [
        (6, member("testcol", "Test Collection")),
        (5, member("testcol", "Test Collection")),
        (7, member("othercol", "Other Collection")),
        (8, member("local-aaaa", "Folder Pick")),
    ];
    let revision_2 = std::path::Path::new("tmp/collections/testcol-2/gen/x/bundled/bundledtweaks.zip");
    let found = |slug, name, archive| earlier_bundle(&mods, &members, (slug, name), archive).map(|m| m.id);
    assert_eq!(found("testcol", "Test Collection", revision_2), Some(5));
    // Another collection's bundle of the same name is not this one.
    assert_eq!(found("thirdcol", "Test Collection", revision_2), None);
    // A collection opened from a file again gets a new slug: its name identifies it.
    let reopened = std::path::Path::new("tmp/collections/local-bbbb/x/bundled/Choices.zip");
    assert_eq!(found("local-bbbb", "Folder Pick", reopened), Some(8));
    assert_eq!(found("local-bbbb", "Another File", reopened), None);
    assert_eq!(found("testcol", "Test Collection", std::path::Path::new("x/bundled/Other.zip")), None);
}

#[test]
fn only_nexus_items_wait_for_a_download_click() {
    let mut s = session("clicks");
    // Armor (Nexus) waits for Slow download, Manual waits for the player to
    // get it elsewhere, and Lighting (Nexus) waits for a folder choice.
    for i in [0, 1, 3] {
        s.items[i].state = CollectionItemState::WaitingUser;
    }
    s.items[1].root = Some(crate::dto::RootChoiceView { session: "root".into(), name: "Lighting".into(), tree: vec![] });
    let clicks: Vec<bool> = progress(&s).items.iter().map(|i| i.needs_click).collect();
    assert_eq!(clicks, [true, false, false, false, false]);
    assert_eq!(s.items[3].planned.name, "Manual");

    s.paused = true;
    assert!(progress(&s).items.iter().all(|i| !i.needs_click));
}
