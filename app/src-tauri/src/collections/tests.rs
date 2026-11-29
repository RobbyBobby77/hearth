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
        paused: false,
        active: None,
        notify: Arc::new(Notify::new()),
        cancel: Arc::default(),
        guide_total: 0,
    }
}

#[test]
fn persists_checkpoints_and_failure_details() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("collections.json");
    let cols = Collections::load(file.clone());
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

    let restored = Collections::load(file);
    let sessions = lock(&restored.sessions);
    let s = &sessions["active"];
    assert_eq!(s.stage, CollectionStage::Deploying);
    assert_eq!(progress(s).stage, CollectionStage::Paused);
    assert_eq!(s.phase_pos, 1);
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
fn prunes_old_history_and_keeps_recent_and_unfinished_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("collections.json");
    let cols = Collections::load(file.clone());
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

    let restored = Collections::load(file);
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
