use super::*;
use hearth_core::noop_sink;
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
    backup: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("Game");
        fs::create_dir_all(root.join("Data")).unwrap();
        let backup = temp.path().join("Backup");
        Self { temp, root, backup }
    }

    fn staged(&self, id: ModId, files: &[(&str, &str)]) -> DeployMod {
        let staging_dir = self.temp.path().join(format!("mod-{id}"));
        for (path, bytes) in files {
            write(&staging_dir.join(path), bytes);
        }
        DeployMod {
            id,
            name: format!("Mod {id}"),
            staging_dir,
            target: DeployTarget::ModDir,
        }
    }

    fn plan(&self, mods: Vec<DeployMod>) -> DeployPlan {
        plan(&DeployInput {
            game_root: self.root.clone(),
            mod_dir: "Data".into(),
            mods,
            generated: Vec::new(),
        })
        .unwrap()
    }

    fn deploy(&self, plan: &DeployPlan, previous: Option<&Manifest>) -> Manifest {
        deploy(plan, previous, &self.backup, noop_sink()).unwrap()
    }

    fn purge(&self, manifest: &Manifest) -> PurgeReport {
        purge(manifest, &self.backup, noop_sink()).unwrap()
    }
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn tree(path: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    walkdir::WalkDir::new(path)
        .min_depth(1)
        .into_iter()
        .map(|entry| {
            let entry = entry.unwrap();
            let bytes = entry
                .file_type()
                .is_file()
                .then(|| fs::read(entry.path()).unwrap());
            (entry.path().strip_prefix(path).unwrap().into(), bytes)
        })
        .collect()
}

#[test]
fn audit_detects_drift_without_repairing_or_following_another_root() {
    let f = Fixture::new();
    let a = f.staged(1, &[("Example.esp", "plugin"), ("Other.esp", "data")]);
    let manifest = f.deploy(&f.plan(vec![a]), None);
    let mut audit = crate::Audit::default();
    manifest.audit(&f.root, &mut audit).unwrap();
    assert!(audit.missing.is_empty() && audit.changed.is_empty());
    assert!(manifest.audit(f.temp.path(), &mut audit).is_err());
    // Simulate changes outside Hearth in the temporary fixture.
    let missing = f.root.join("Data/Example.esp");
    let changed = f.root.join("Data/Other.esp");
    std::fs::remove_file(&missing).unwrap();
    std::fs::write(&changed, "edited").unwrap();
    manifest.audit(&f.root, &mut audit).unwrap();
    assert_eq!(audit.missing[&1].0, 1);
    assert_eq!(audit.changed[&1].0, 1);
    assert!(audit.changed[&1].1.ends_with("Other.esp"));
    assert!(!missing.exists());
    assert_eq!(read(&changed), "edited");
}

#[test]
fn basic_deploy_and_atomic_manifest_round_trip() {
    let f = Fixture::new();
    let a = f.staged(1, &[("Meshes/Example.nif", "mod"), ("Extra.esp", "plugin")]);
    let mut root = f.staged(2, &[("loader.dll", "loader")]);
    root.target = DeployTarget::GameRoot;
    let manifest = f.deploy(&f.plan(vec![a, root]), None);
    assert_eq!(manifest.files().count(), 3);
    assert!(
        manifest
            .files()
            .all(|file| file.method == DeployMethod::Hardlink)
    );
    assert_eq!(read(&f.root.join("Data/Meshes/Example.nif")), "mod");
    assert_eq!(read(&f.root.join("loader.dll")), "loader");
    let saved = f.temp.path().join("test.json");
    manifest.save(&saved).unwrap();
    manifest.save(&saved).unwrap();
    assert_eq!(Manifest::load(&saved).unwrap(), manifest);
    let report = f.purge(&manifest);
    assert_eq!(report.removed.len(), 3);
    assert!(f.root.join("Data").exists());
    assert!(!f.root.join("Data/Meshes").exists());
}

#[cfg(target_os = "linux")]
#[test]
fn arbitrary_case_variants_share_destinations_across_redeploy_and_purge() {
    fn vary(path: &str, state: &mut u64) -> String {
        path.chars().map(|ch| {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            if *state & 1 == 0 { ch.to_ascii_uppercase() } else { ch.to_ascii_lowercase() }
        }).collect()
    }

    for mut state in 1..=32 {
        let f = Fixture::new();
        write(&f.root.join("Data/TeXtures/Base.DDS"), "vanilla");
        let baseline = tree(&f.root);
        let mut low = f.staged(1, &[
            (&vary("Data/Textures/Base.dds", &mut state), "low"),
            (&vary("data/textures/New/First.dds", &mut state), "first"),
        ]);
        low.target = DeployTarget::GameRoot;
        let mut high = f.staged(2, &[
            (&vary("data/textures/base.dds", &mut state), "high"),
            (&vary("data/textures/new/Second.dds", &mut state), "second"),
        ]);
        high.target = DeployTarget::GameRoot;
        let plan = f.plan(vec![low.clone(), high]);
        assert_eq!(plan.conflicts().len(), 1);
        let both = f.deploy(&plan, None);
        assert_eq!(read(&f.root.join("Data/TeXtures/Base.DDS")), "high");
        let installed = tree(&f.root);
        assert_eq!(installed.len(), baseline.len() + 3);
        let folded: BTreeSet<_> = installed.keys().map(|path| key(path)).collect();
        assert_eq!(folded.len(), installed.len());
        assert!(folded.contains("data/textures/new/first.dds"));
        assert!(folded.contains("data/textures/new/second.dds"));

        let only_low = f.deploy(&f.plan(vec![low]), Some(&both));
        assert_eq!(read(&f.root.join("Data/TeXtures/Base.DDS")), "low");
        let both = f.deploy(&plan, Some(&only_low));
        assert_eq!(tree(&f.root), installed);
        let report = f.purge(&both);
        assert!(report.preserved.is_empty());
        assert_eq!(tree(&f.root), baseline);
    }
}

#[test]
fn a_different_install_can_deploy_after_a_clean_purge() {
    let first = Fixture::new();
    let second = Fixture::new();
    let staged = first.staged(1, &[("Example.esp", "mod")]);
    let original = first.deploy(&first.plan(vec![staged.clone()]), None);
    let other = second.plan(vec![staged]);
    assert!(matches!(
        deploy(&other, None, &first.backup, noop_sink()),
        Err(DeployError::WrongGame(_))
    ));
    first.purge(&original);
    deploy(&other, None, &first.backup, noop_sink()).unwrap();
    assert!(!first.root.join("Data/Example.esp").exists());
    assert_eq!(read(&second.root.join("Data/Example.esp")), "mod");
}

#[test]
fn manager_redating_keeps_ownership_but_content_edits_are_preserved() {
    let f = Fixture::new();
    let mod_files = f.staged(1, &[("Ordered.esp", "original"), ("Changed.esp", "before")]);
    let manifest = f.deploy(&f.plan(vec![mod_files]), None);
    let ordered = f.root.join("Data/Ordered.esp");
    let changed = f.root.join("Data/Changed.esp");
    record_plugin_timestamps(&f.root, Path::new("Data"), &f.backup, || {
        set_modified(&ordered, 1);
        write(&changed, "edited");
        set_modified(&changed, 2);
    })
    .unwrap();
    let report = f.purge(&manifest);
    assert_eq!(report.removed.len(), 1);
    assert!(!ordered.exists());
    assert_eq!(read(&changed), "edited");
    assert_eq!(report.preserved.len(), 1);
}

#[test]
fn redating_after_an_interrupted_deploy_survives_its_recovery() {
    let f = Fixture::new();
    let first = f.staged(1, &[("Ordered.esp", "plugin")]);
    let manifest = f.deploy(&f.plan(vec![first.clone()]), None);
    let second = f.staged(2, &[("extra/a", "a"), ("extra/b", "b")]);
    let plan = f.plan(vec![first, second]);
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = deploy(
            &plan,
            Some(&manifest),
            &f.backup,
            Arc::new(|event| {
                assert!(
                    event.stage != "Updating game files" || event.done == 0,
                    "simulated process interruption"
                );
            }),
        );
    }));
    assert!(interrupted.is_err());
    assert!(f.backup.join("pending.json").exists());

    let ordered = f.root.join("Data/Ordered.esp");
    record_plugin_timestamps(&f.root, Path::new("Data"), &f.backup, || {
        set_modified(&ordered, 1);
    })
    .unwrap();
    assert!(!f.backup.join("pending.json").exists());
    let manifest = f.deploy(&plan, Some(&manifest));
    let report = f.purge(&manifest);
    assert!(!ordered.exists(), "the redated plugin is still Hearth's to remove");
    assert!(report.preserved.is_empty(), "{:?}", report.preserved);
}

#[test]
fn conflicts_are_case_insensitive_and_later_mods_win() {
    let f = Fixture::new();
    let a = f.staged(1, &[("Textures/Test.dds", "first")]);
    let b = f.staged(2, &[("textures/TEST.dds", "second")]);
    let c = f.staged(
        3,
        &[("TEXTURES/test.dds", "third"), ("textures2/other", "other")],
    );
    let plan = f.plan(vec![a, b, c]);
    assert_eq!(plan.winners().len(), 2);
    assert_eq!(
        plan.conflicts(),
        &[ConflictWinner {
            path: "textures/test.dds".into(),
            winner: 3,
            losers: vec![1, 2],
        }]
    );
    f.deploy(&plan, None);
    assert_eq!(read(&f.root.join("Data/TEXTURES/test.dds")), "third");
}

fn destinations(plan: &DeployPlan) -> Vec<(String, ModId, Vec<ModId>)> {
    plan.conflict_destinations()
        .map(|(c, path)| (path.to_string_lossy().replace('\\', "/"), c.winner, c.losers.clone()))
        .collect()
}

#[test]
fn conflict_destinations_are_the_winners_deployed_paths() {
    let f = Fixture::new();
    let a = f.staged(1, &[("Textures/Test.dds", "first"), ("only/a.txt", "a")]);
    let b = f.staged(2, &[("TEXTURES/test.dds", "second")]);
    let plan = f.plan(vec![a, b]);
    assert_eq!(destinations(&plan), [("Data/TEXTURES/test.dds".into(), 2, vec![1])]);

    // Oblivion Remastered on Xbox: game-root files move to WinGDK.
    let root_mod = |id: ModId, text: &str| DeployMod {
        target: DeployTarget::GameRoot,
        ..f.staged(id + 10, &[("OblivionRemastered/Binaries/Win64/dinput8.dll", text)])
    };
    let redirected = plan_with_game_root_redirect(
        &DeployInput {
            game_root: f.root.clone(),
            mod_dir: "Data".into(),
            mods: vec![root_mod(1, "one"), root_mod(2, "two")],
            generated: Vec::new(),
        },
        Some((Path::new("OblivionRemastered/Binaries/Win64"), Path::new("OblivionRemastered/Binaries/WinGDK"))),
    )
    .unwrap();
    assert_eq!(
        destinations(&redirected),
        [("OblivionRemastered/Binaries/WinGDK/dinput8.dll".into(), 12, vec![11])]
    );
}

#[test]
fn conflict_destinations_follow_hogwarts_prefixes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Hogwarts");
    fs::create_dir_all(&root).unwrap();
    let staged = |name: &str, id: ModId| {
        let dir = temp.path().join(name);
        write(&dir.join("Phoenix/Content/Paks/~mods/shared/outfit_P.pak"), name);
        DeployMod { id, name: name.into(), staging_dir: dir, target: DeployTarget::GameRoot }
    };
    let mut planned = plan(&DeployInput {
        game_root: root,
        mod_dir: PathBuf::new(),
        mods: vec![staged("first", 1), staged("second", 2)],
        generated: Vec::new(),
    })
    .unwrap();
    let mut prefixes = std::collections::HashMap::new();
    prefixes.insert("shared".into(), "AAB".into());
    planned.prefix_pak_folders(&prefixes).unwrap();
    assert_eq!(
        destinations(&planned),
        [("Phoenix/Content/Paks/~mods/AAB-shared/outfit_P.pak".into(), 2, vec![1])]
    );
}

#[test]
fn incremental_enable_disable_and_reorder() {
    let f = Fixture::new();
    let a = f.staged(1, &[("Shared", "one"), ("Keep", "unchanged")]);
    let b = f.staged(2, &[("Shared", "two"), ("Extra", "extra")]);
    let first = f.deploy(&f.plan(vec![a.clone()]), None);
    let keep = first
        .files()
        .find(|file| file.rel_path == Path::new("Keep"))
        .unwrap()
        .identity;
    let second = f.deploy(&f.plan(vec![a.clone(), b.clone()]), Some(&first));
    assert_eq!(read(&f.root.join("Data/Shared")), "two");
    assert!(f.root.join("Data/Extra").exists());
    let third = f.deploy(&f.plan(vec![b, a.clone()]), Some(&second));
    assert_eq!(read(&f.root.join("Data/Shared")), "one");
    let last = f.deploy(&f.plan(vec![a]), Some(&third));
    assert!(!f.root.join("Data/Extra").exists());
    assert_eq!(
        last.files()
            .find(|file| file.rel_path == Path::new("Keep"))
            .unwrap()
            .identity,
        keep
    );
    assert_eq!(read(&f.root.join("Data/Shared")), "one");
}

#[test]
fn original_files_and_preexisting_directories_survive_purge() {
    let f = Fixture::new();
    let original = f.root.join("Data/Meshes/Original.DAT");
    write(&original, "game content");
    let original_id = transaction_file_id(&original);
    write(&f.root.join("Data/Untouched"), "untouched");
    fs::create_dir(f.root.join("Data/Empty")).unwrap();
    let before = tree(&f.root);
    let a = f.staged(
        1,
        &[
            ("meshes/original.dat", "mod"),
            ("Created/Nested/new", "addition"),
        ],
    );
    let manifest = f.deploy(&f.plan(vec![a]), None);
    assert_eq!(read(&f.root.join("Data/Meshes/Original.DAT")), "mod");
    let backup = f.backup.join("originals/Data/Meshes/Original.DAT");
    assert_eq!(read(&backup), "game content");
    assert_eq!(transaction_file_id(&backup), original_id);
    let report = f.purge(&manifest);
    assert_eq!(
        report.restored,
        [PathBuf::from("Data").join("Meshes").join("Original.DAT")]
    );
    assert_eq!(tree(&f.root), before);
    assert_eq!(transaction_file_id(&original), original_id);
    assert!(f.purge(&manifest).removed.is_empty());
}

#[test]
fn edited_and_replaced_files_are_preserved() {
    let f = Fixture::new();
    write(&f.root.join("Data/replaced"), "original");
    let a = f.staged(1, &[("edited", "mod"), ("replaced", "mod")]);
    let plan = f.plan(vec![a]);
    let initial = f.deploy(&plan, None);
    let edited = f.root.join("Data/edited");
    let edited_id = transaction_file_id(&edited);
    write(&edited, "usr");
    set_modified(&edited, 1);
    assert_eq!(transaction_file_id(&edited), edited_id);
    assert_eq!(read(&plan.winners()[0].source), "usr");
    let replacement = f.root.join("Data/replaced");
    fs::remove_file(&replacement).unwrap();
    write(&replacement, "mod");
    let current = f.deploy(&plan, Some(&initial));
    assert_eq!(current.preserved().count(), 2);
    let report = f.purge(&current);
    assert_eq!(report.preserved.len(), 2);
    assert_eq!(read(&f.root.join("Data/edited")), "usr");
    assert_eq!(read(&replacement), "mod");
    assert_eq!(read(&f.backup.join("originals/Data/replaced")), "original");
    fs::remove_file(replacement).unwrap();
    assert_eq!(
        f.purge(&current).restored,
        [PathBuf::from("Data").join("replaced")]
    );
    assert_eq!(read(&f.root.join("Data/replaced")), "original");
}

#[test]
fn copy_fallback_tracks_its_own_file_and_updates_when_staging_changes() {
    let f = Fixture::new();
    let a = f.staged(1, &[("file", "one")]);
    let plan = f.plan(vec![a.clone()]);
    let deploy_copy = || {
        deploy_with_options(
            &plan,
            None,
            &f.backup,
            noop_sink(),
            DeployOptions { force_copy: true },
        )
        .unwrap()
    };
    let first = deploy_copy();
    let file = first.files().next().unwrap();
    assert_eq!(file.method, DeployMethod::Copy);
    assert_ne!(
        file.identity,
        transaction_file_id(&a.staging_dir.join("file"))
    );
    let source = a.staging_dir.join("file");
    fs::write(&source, "two").unwrap();
    set_modified(&source, 2);
    let second = deploy_copy();
    assert_eq!(read(&f.root.join("Data/file")), "two");
    assert_eq!(second.files().next().unwrap().method, DeployMethod::Copy);
    assert_eq!(
        f.purge(&second).removed,
        [PathBuf::from("Data").join("file")]
    );
}

#[test]
fn unchanged_redeploy_never_copies_or_reads_file_contents() {
    // Route preparation and execution through a single worker so the copy
    // hook counts this deployment alone, even when tests run concurrently.
    rayon::ThreadPoolBuilder::new()
        .num_threads(1)
        .build()
        .unwrap()
        .install(|| {
            for force_copy in [false, true] {
                let f = Fixture::new();
                let a = f.staged(1, &[("textures/keep.dds", "content")]);
                #[cfg(windows)]
                let source = a.staging_dir.join("textures/keep.dds");
                let plan = f.plan(vec![a]);
                let apply = |previous| {
                    deploy_with_options(
                        &plan,
                        previous,
                        &f.backup,
                        noop_sink(),
                        DeployOptions { force_copy },
                    )
                    .unwrap()
                };
                let start = filesystem::copies_on_thread();
                let first = apply(None);
                let copies = filesystem::copies_on_thread();
                assert_eq!(copies - start, usize::from(force_copy));
                #[cfg(windows)]
                let _exclusive = {
                    use std::os::windows::fs::OpenOptionsExt;
                    let deny_data_reads = |path: &Path| {
                        let handle = fs::OpenOptions::new()
                            .read(true)
                            .share_mode(0)
                            .open(path)
                            .unwrap();
                        assert!(fs::read(path).is_err());
                        handle
                    };
                    (
                        deny_data_reads(&source),
                        force_copy.then(|| deny_data_reads(&f.root.join("Data/textures/keep.dds"))),
                    )
                };
                assert_eq!(apply(Some(&first)), first);
                assert_eq!(filesystem::copies_on_thread(), copies);
            }
        });
}

#[test]
fn copies_reach_the_disk_before_the_journal_names_them() {
    for force_copy in [false, true] {
        let f = Fixture::new();
        let plan = f.plan(vec![f.staged(1, &[("textures/a.dds", "a"), ("b.esp", "b")])]);
        let stages = Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = {
            let stages = stages.clone();
            Arc::new(move |event: hearth_core::Progress| stages.lock().unwrap().push(event.stage))
        };
        filesystem::take_durable();
        deploy_with_options(&plan, None, &f.backup, sink, DeployOptions { force_copy }).unwrap();

        // Linux copies don't flush themselves: one flush of the game's
        // filesystem has to land before the journal lists the batch.
        let flushed = force_copy && !filesystem::COPIES_FLUSH_THEMSELVES;
        let mut expected = vec!["pending.json", "pending.json"];
        expected.extend(flushed.then_some("flush"));
        expected.extend(["pending.json", "manifest.json", "pending.json"]);
        assert_eq!(filesystem::take_durable(), expected, "force_copy: {force_copy}");
        let saving = stages.lock().unwrap().iter().any(|stage| stage == "Saving copies to disk");
        assert_eq!(saving, flushed);
        assert_eq!(read(&f.root.join("Data/textures/a.dds")), "a");
    }
}

#[test]
fn edited_copy_is_preserved_even_when_its_source_changes() {
    let f = Fixture::new();
    let a = f.staged(1, &[("file", "one")]);
    let plan = f.plan(vec![a.clone()]);
    let apply = |previous| {
        deploy_with_options(
            &plan,
            previous,
            &f.backup,
            noop_sink(),
            DeployOptions { force_copy: true },
        )
        .unwrap()
    };
    let first = apply(None);
    let destination = f.root.join("Data/file");
    write(&destination, "usr");
    set_modified(&destination, 3);
    write(&a.staging_dir.join("file"), "two");
    let current = apply(Some(&first));
    assert_eq!(current.preserved().count(), 1);
    assert_eq!(read(&destination), "usr");
    assert_eq!(f.purge(&current).preserved.len(), 1);
}

fn set_modified(path: &Path, seconds: u64) {
    fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_secs(seconds))
        .unwrap();
}

#[test]
fn unversioned_deployment_state_is_rejected() {
    let f = Fixture::new();
    let manifest = f.deploy(&f.plan(vec![]), None);
    let mut value = serde_json::to_value(manifest).unwrap();
    assert_eq!(
        value.as_object_mut().unwrap().remove("format_version"),
        Some(2.into())
    );
    let path = f.backup.join("manifest.json");
    save_json(&path, &value).unwrap();
    assert!(matches!(
        Manifest::load(&path),
        Err(DeployError::UnversionedState(_))
    ));

    let journal = f.backup.join("pending.json");
    let mut value = serde_json::json!({
        "game_root": f.root,
        "root_identity": { "volume": 0, "index": 0 },
        "game_scratch": ".hearth-deploy-old",
        "game_scratch_id": null,
        "backup_scratch": { "path": ".hearth-deploy-old", "identity": { "volume": 0, "index": 0 } },
        "ready": {
            "jobs": [{ "before": { "path": "Data/old", "protected": false } }],
            "existing_dirs": [],
            "new_dirs": []
        }
    });
    save_json(&journal, &value).unwrap();
    let plan = f.plan(vec![]);
    let error = deploy(&plan, None, &f.backup, noop_sink()).unwrap_err();
    assert!(matches!(error, DeployError::UnversionedState(_)));
    assert!(journal.exists());

    value["format_version"] = 1.into();
    save_json(&journal, &value).unwrap();
    let error = deploy(&plan, None, &f.backup, noop_sink()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("unsupported deployment format version 1")
    );
}

#[test]
#[ignore = "deploys 20,000 files"]
fn benchmark_deploy_20k_files() {
    const MODS: ModId = 50;
    const FILES_PER_MOD: usize = 400;
    let f = Fixture::new();
    let mut mods = Vec::new();
    for id in 1..=MODS {
        let staging_dir = f.temp.path().join(format!("mod-{id}"));
        let dir = staging_dir.join(format!("textures/packs/pack-{id}"));
        fs::create_dir_all(&dir).unwrap();
        for index in 0..FILES_PER_MOD {
            fs::write(dir.join(format!("{index}.dds")), [0_u8; 256]).unwrap();
        }
        mods.push(DeployMod {
            id,
            name: format!("Mod {id}"),
            staging_dir,
            target: DeployTarget::ModDir,
        });
    }
    let full = f.plan(mods.clone());
    mods.pop();
    let toggled = f.plan(mods);

    let start = Instant::now();
    let first = deploy(
        &full,
        None,
        &f.backup,
        Arc::new(move |event| {
            if event.done == 0 || Some(event.done) == event.total {
                println!(
                    "{} {}/{} at {:.3?}",
                    event.stage,
                    event.done,
                    event.total.unwrap(),
                    start.elapsed()
                );
            }
        }),
    )
    .unwrap();
    let initial = start.elapsed();
    let start = Instant::now();
    let second = f.deploy(&full, Some(&first));
    let unchanged = start.elapsed();
    let start = Instant::now();
    let third = f.deploy(&toggled, Some(&second));
    let toggle = start.elapsed();
    assert_eq!(first.files().count(), MODS as usize * FILES_PER_MOD);
    assert_eq!(first, second);
    assert_eq!(third.files().count(), (MODS as usize - 1) * FILES_PER_MOD);
    println!(
        "20,000 files across 50 mods: initial {initial:.3?}, unchanged {unchanged:.3?}, one mod disabled {toggle:.3?}"
    );
}

fn transaction_file_id(path: &Path) -> FileIdentity {
    let filesystem::Observed::File(stamp) = filesystem::observe(path).unwrap() else {
        panic!("expected a file");
    };
    stamp.identity
}

#[test]
fn retry_recovers_a_batch_interrupted_before_manifest_commit() {
    let f = Fixture::new();
    write(&f.root.join("Data/original"), "original");
    let original_tree = tree(&f.root);
    let a = f.staged(1, &[("original", "override"), ("new/extra", "new")]);
    let plan = f.plan(vec![a]);
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = deploy(
            &plan,
            None,
            &f.backup,
            Arc::new(|event| {
                assert!(
                    event.stage != "Updating game files" || event.done != 2,
                    "simulated process interruption"
                );
            }),
        );
    }));
    assert!(interrupted.is_err());
    assert_eq!(read(&f.root.join("Data/original")), "override");
    assert!(f.backup.join("pending.json").exists());
    assert!(!f.backup.join("manifest.json").exists());
    let manifest = f.deploy(&plan, None);
    assert_eq!(manifest.files().count(), 2);
    assert!(!f.backup.join("pending.json").exists());
    f.purge(&manifest);
    assert_eq!(tree(&f.root), original_tree);
}

#[test]
fn recover_finishes_an_interrupted_batch_without_deploying_anything_new() {
    let f = Fixture::new();
    write(&f.root.join("Data/original"), "original");
    let plan = f.plan(vec![f.staged(1, &[("original", "override"), ("new/extra", "new")])]);
    assert!(!has_pending(&f.backup));
    recover(&f.root, &f.backup, noop_sink()).unwrap();
    assert!(checkpoint(&f.backup).unwrap().is_none());

    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = deploy(
            &plan,
            None,
            &f.backup,
            Arc::new(|event| {
                assert!(
                    event.stage != "Updating game files" || event.done != 0,
                    "simulated process interruption"
                );
            }),
        );
    }));
    assert!(interrupted.is_err());
    assert!(has_pending(&f.backup));
    let wrong_root = tempfile::tempdir().unwrap();
    assert!(matches!(
        recover(wrong_root.path(), &f.backup, noop_sink()),
        Err(DeployError::WrongGame(_))
    ));
    assert!(has_pending(&f.backup));

    recover(&f.root, &f.backup, noop_sink()).unwrap();
    assert!(!has_pending(&f.backup));
    assert_eq!(read(&f.root.join("Data/original")), "override");
    assert_eq!(read(&f.root.join("Data/new/extra")), "new");
    let checkpoint = checkpoint(&f.backup).unwrap().unwrap();
    assert_eq!(checkpoint.files().count(), 2);
    f.purge(&checkpoint);
    assert_eq!(read(&f.root.join("Data/original")), "original");
}

#[test]
fn purge_recovers_first_deploy_without_a_caller_manifest() {
    for interrupted in [false, true] {
        let f = Fixture::new();
        write(&f.root.join("Data/original"), "original");
        let original_tree = tree(&f.root);
        let plan = f.plan(vec![f.staged(1, &[("original", "override"), ("new", "mod")])]);
        if interrupted {
            let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                deploy(&plan, None, &f.backup, Arc::new(|event| {
                    assert!(event.stage != "Updating game files" || event.done != 2,
                        "simulated process interruption");
                }))
            }));
            assert!(run.is_err());
            assert!(!f.backup.join("manifest.json").exists());
        } else {
            f.deploy(&plan, None);
        }
        assert_eq!(read(&f.root.join("Data/original")), "override");
        assert!(has_state(&f.backup));
        let wrong_root = tempfile::tempdir().unwrap();
        assert!(matches!(purge_state(wrong_root.path(), &f.backup, Arc::new(|_| {})),
            Err(DeployError::WrongGame(_))));
        purge_state(&f.root, &f.backup, Arc::new(|_| {})).unwrap();
        assert_eq!(tree(&f.root), original_tree);
        assert!(!f.backup.join("pending.json").exists());
    }
}

#[cfg(windows)]
#[test]
fn retry_recovers_partially_published_direct_links_and_preserves_foreign_files() {
    let f = Fixture::new();
    let staged = f.staged(
        1,
        &[("created", "mod"), ("occupied", "mod"), ("pending", "mod")],
    );
    let staging = staged.staging_dir.clone();
    let plan = f.plan(vec![staged]);
    let pending = f.backup.join("pending.json");
    let game_data = f.root.join("Data");
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = deploy(
            &plan,
            None,
            &f.backup,
            Arc::new({
                let game_data = game_data.clone();
                let pending = pending.clone();
                move |event| {
                    if event.stage == "Updating game files" && event.done == 0 {
                        let journal: serde_json::Value =
                            serde_json::from_slice(&fs::read(&pending).unwrap()).unwrap();
                        assert_eq!(journal["format_version"], 3);
                        let jobs = journal["ready"]["jobs"].as_array().unwrap();
                        assert_eq!(jobs.len(), 3);
                        assert!(jobs.iter().all(|job| job["change"]["direct"].is_string()));
                        // Simulate a process exit after the first exclusive link.
                        fs::hard_link(staging.join("created"), game_data.join("created")).unwrap();
                        panic!("simulated process interruption");
                    }
                }
            }),
        );
    }))
    .unwrap_err();
    assert_eq!(
        interrupted.downcast_ref::<&str>(),
        Some(&"simulated process interruption")
    );
    let foreign = game_data.join("occupied");
    write(&foreign, "mod");
    let foreign_id = transaction_file_id(&foreign);
    assert!(!game_data.join("pending").exists());

    let manifest = f.deploy(&plan, None);
    assert_eq!(manifest.files().count(), 2);
    assert_eq!(
        manifest.preserved().collect::<Vec<_>>(),
        [Path::new("Data").join("occupied")]
    );
    assert_eq!(read(&game_data.join("pending")), "mod");
    assert!(!pending.exists());
    assert_eq!(f.deploy(&plan, Some(&manifest)), manifest);
    assert_eq!(f.purge(&manifest).removed.len(), 2);
    assert_eq!(read(&foreign), "mod");
    assert_eq!(transaction_file_id(&foreign), foreign_id);
}

#[cfg(windows)]
#[test]
fn direct_link_checks_the_journaled_source_before_publishing() {
    let f = Fixture::new();
    let staged = f.staged(1, &[("file", "old")]);
    let source = staged.staging_dir.join("file");
    let plan = f.plan(vec![staged]);
    let result = deploy(
        &plan,
        None,
        &f.backup,
        Arc::new(move |event| {
            if event.stage == "Updating game files" && event.done == 0 {
                fs::rename(&source, source.with_file_name("old")).unwrap();
                write(&source, "new");
            }
        }),
    );
    assert!(matches!(result, Err(DeployError::RecoveryFileChanged(_))));
    let destination = f.root.join("Data/file");
    assert!(!destination.exists());
    let manifest = f.deploy(&plan, None);
    assert_eq!(manifest.files().count(), 1);
    assert_eq!(read(&destination), "new");
}

#[cfg(windows)]
#[test]
fn direct_link_refuses_a_junction_added_after_journaling() {
    let f = Fixture::new();
    let staged = f.staged(1, &[("assets/file", "mod")]);
    let parent = f.root.join("Data").join("assets");
    let outside = f.temp.path().join("outside");
    fs::create_dir(&parent).unwrap();
    fs::create_dir(&outside).unwrap();
    let plan = f.plan(vec![staged]);
    let manifest = deploy(
        &plan,
        None,
        &f.backup,
        Arc::new({
            let outside = outside.clone();
            move |event| {
                if event.stage == "Updating game files" && event.done == 0 {
                    fs::remove_dir(&parent).unwrap();
                    let output = std::process::Command::new("cmd")
                        .args(["/c", "mklink", "/J"])
                        .arg(&parent)
                        .arg(&outside)
                        .output()
                        .unwrap();
                    assert!(output.status.success(), "{output:?}");
                }
            }
        }),
    )
    .unwrap();
    assert_eq!(manifest.files().count(), 0);
    assert_eq!(manifest.preserved().count(), 1);
    assert!(!outside.join("file").exists());
}

#[cfg(windows)]
#[test]
fn direct_link_limit_falls_back_to_a_journaled_copy() {
    use windows_sys::Win32::Foundation::ERROR_TOO_MANY_LINKS;

    let f = Fixture::new();
    let staged = f.staged(1, &[("file", "mod")]);
    let source = staged.staging_dir.join("file");
    let mut link_limit = false;
    for index in 0..=1024 {
        if let Err(error) = fs::hard_link(&source, f.temp.path().join(format!("link-{index}"))) {
            assert_eq!(error.raw_os_error(), Some(ERROR_TOO_MANY_LINKS as i32));
            link_limit = true;
            break;
        }
    }
    assert!(link_limit);

    let manifest = f.deploy(&f.plan(vec![staged]), None);
    let copy = manifest.files().next().unwrap();
    assert_eq!(copy.method, DeployMethod::Copy);
    assert_ne!(copy.identity, transaction_file_id(&source));
    assert_eq!(read(&f.root.join("Data/file")), "mod");
    assert_eq!(f.purge(&manifest).removed.len(), 1);
    assert_eq!(read(&source), "mod");
}

#[test]
fn retries_a_version_two_journal_with_prepared_files() {
    let f = Fixture::new();
    let staged = f.staged(1, &[("file", "mod")]);
    let plan = f.plan(vec![staged]);
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = deploy_with_options(
            &plan,
            None,
            &f.backup,
            Arc::new(|event| {
                if event.stage == "Updating game files" && event.done == 0 {
                    panic!("simulated process interruption");
                }
            }),
            DeployOptions { force_copy: true },
        );
    }));
    assert!(interrupted.is_err());
    let pending = f.backup.join("pending.json");
    let mut journal: serde_json::Value = load_json(&pending).unwrap();
    assert!(
        journal["ready"]["jobs"][0]["change"]
            .get("direct")
            .is_none()
    );
    journal["format_version"] = 2.into();
    save_json(&pending, &journal).unwrap();

    let manifest = f.deploy(&plan, None);
    assert_eq!(manifest.files().next().unwrap().method, DeployMethod::Copy);
    assert_eq!(read(&f.root.join("Data/file")), "mod");
    assert!(!pending.exists());
}

#[test]
fn purge_restores_an_original_whose_folder_was_deleted() {
    let f = Fixture::new();
    let original = f.root.join("Data/Textures/a.dds");
    write(&original, "game content");
    let plan = f.plan(vec![f.staged(1, &[("Textures/a.dds", "mod")])]);
    let manifest = f.deploy(&plan, None);
    assert_eq!(read(&original), "mod");
    // A game repair or update removes the whole folder.
    fs::remove_dir_all(f.root.join("Data/Textures")).unwrap();

    let report = f.purge(&manifest);
    assert_eq!(read(&original), "game content");
    assert_eq!(
        report.restored,
        [PathBuf::from("Data").join("Textures").join("a.dds")]
    );
    assert!(!f.backup.join("pending.json").exists());
    assert!(!f.backup.join("originals/Data/Textures/a.dds").exists());
    let again = f.deploy(&plan, None);
    assert_eq!(read(&original), "mod");
    f.purge(&again);
    assert_eq!(read(&original), "game content");
}

#[test]
fn replaying_a_restore_into_a_deleted_folder_keeps_the_backup_and_finishes() {
    let f = Fixture::new();
    let original = f.root.join("Data/Textures/a.dds");
    write(&original, "game content");
    let manifest = f.deploy(&f.plan(vec![f.staged(1, &[("Textures/a.dds", "mod")])]), None);
    // The purge journals its restore while the folder still exists, as every
    // journal written before restores planned their folders did.
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = purge(
            &manifest,
            &f.backup,
            Arc::new(|event| {
                if event.stage == "Updating game files" && event.done == 0 {
                    panic!("simulated process interruption");
                }
            }),
        );
    }));
    assert!(interrupted.is_err());
    let pending = f.backup.join("pending.json");
    assert!(pending.exists());
    fs::remove_dir_all(f.root.join("Data/Textures")).unwrap();

    f.purge(&manifest);
    assert_eq!(read(&original), "game content");
    assert!(!pending.exists());
    assert!(!f.backup.join("originals/Data/Textures/a.dds").exists());
}

#[test]
fn disabling_a_winner_restores_the_original() {
    let f = Fixture::new();
    write(&f.root.join("Data/original"), "base");
    let a = f.staged(1, &[("original", "override")]);
    let deployed = f.deploy(&f.plan(vec![a]), None);
    let inactive = f.deploy(&f.plan(vec![]), Some(&deployed));
    assert_eq!(inactive.files().count(), 0);
    assert_eq!(read(&f.root.join("Data/original")), "base");
}

#[test]
fn incremental_deploy_handles_file_and_directory_layout_changes() {
    let f = Fixture::new();
    let leaf = f.staged(1, &[("Asset", "file")]);
    let directory = f.staged(2, &[("asset/content", "nested")]);
    let first = f.deploy(&f.plan(vec![leaf.clone()]), None);
    let next = f.deploy(&f.plan(vec![directory]), Some(&first));
    let nested = next.files().next().unwrap();
    assert_eq!(nested.mod_id, 2);
    let last = f.deploy(&f.plan(vec![leaf]), Some(&next));
    assert_eq!(last.files().count(), 1);
    assert_eq!(read(&f.root.join("Data/Asset")), "file");
}

#[test]
fn rejects_cross_target_destinations_that_alias() {
    let f = Fixture::new();
    let data = f.staged(1, &[("file", "data")]);
    let mut root = f.staged(2, &[("DATA/FILE", "root")]);
    root.target = DeployTarget::GameRoot;
    assert!(matches!(
        plan(&DeployInput {
            game_root: f.root.clone(),
            mod_dir: "Data".into(),
            mods: vec![data, root],
            generated: Vec::new(),
        }),
        Err(DeployError::PathCollision(_))
    ));
}

#[test]
fn parallel_jobs_can_remove_links_to_the_same_file() {
    let f = Fixture::new();
    let a = f.staged(1, &[("first", "mod")]);
    let first = a.staging_dir.join("first");
    for index in 0..16 {
        fs::hard_link(&first, a.staging_dir.join(format!("also-{index}"))).unwrap();
    }
    let manifest = f.deploy(&f.plan(vec![a]), None);
    assert_eq!(f.purge(&manifest).removed.len(), 17);
}

fn modlist(temp: &Path, text: &str) -> GeneratedFile {
    let source = temp.join("generated").join("modlist.txt");
    // A new inode: rewriting a hardlinked source would change the game file.
    if source.exists() {
        fs::remove_file(&source).unwrap();
    }
    write(&source, text);
    GeneratedFile {
        rel_path: PathBuf::from("archive/pc/mod/modlist.txt"),
        target: DeployTarget::ModDir,
        source,
    }
}

#[test]
fn kingdom_come_order_file_purge_restores_the_players_bytes() {
    let f = Fixture::new();
    let dest = f.root.join("Mods").join("mod_order.txt");
    let original = b"workshop_example\r\n# this is a note\r\nloose";
    fs::create_dir_all(dest.parent().unwrap()).unwrap();
    fs::write(&dest, original).unwrap();
    let generated = |text: &str| {
        let source = f.temp.path().join("generated").join("mod_order.txt");
        if source.exists() {
            fs::remove_file(&source).unwrap();
        }
        write(&source, text);
        GeneratedFile {
            rel_path: PathBuf::from("Mods/mod_order.txt"),
            target: DeployTarget::GameRoot,
            source,
        }
    };
    let input = |text: &str| DeployInput {
        game_root: f.root.clone(),
        mod_dir: PathBuf::new(),
        mods: vec![],
        generated: vec![generated(text)],
    };
    let first = plan(&input("workshop_example\nloose\ntourist_mod")).unwrap();
    let manifest = f.deploy(&first, None);
    assert_eq!(fs::read(&dest).unwrap(), b"workshop_example\nloose\ntourist_mod");
    let second = plan(&input("workshop_example\ntourist_mod\nloose")).unwrap();
    let manifest = f.deploy(&second, Some(&manifest));
    assert_eq!(fs::read(&dest).unwrap(), b"workshop_example\ntourist_mod\nloose");
    let report = f.purge(&manifest);
    assert_eq!(fs::read(&dest).unwrap(), original);
    assert!(report.restored.iter().any(|path| path.ends_with("mod_order.txt")));

    let again = plan(&input("workshop_example\nloose")).unwrap();
    let manifest = f.deploy(&again, None);
    write(&dest, "edited by the player");
    let kept = plan(&input("should not replace the edit")).unwrap();
    let manifest = f.deploy(&kept, Some(&manifest));
    assert_eq!(read(&dest), "edited by the player");
    let report = f.purge(&manifest);
    assert_eq!(read(&dest), "edited by the player");
    assert!(report.preserved.iter().any(|path| path.ends_with("mod_order.txt")));
}

#[test]
fn generated_modlist_round_trip_owns_removes_and_preserves() {
    let f = Fixture::new();
    let rel = PathBuf::from("archive").join("pc").join("mod").join("modlist.txt");
    let dest = f.root.join(&rel);
    let shipped = f.staged(1, &[("archive/pc/mod/modlist.txt", "from a mod"), ("archive/pc/mod/Clothes.archive", "archive")]);
    let input = |generated: Vec<GeneratedFile>, mods: Vec<DeployMod>| DeployInput {
        game_root: f.root.clone(),
        mod_dir: PathBuf::new(),
        mods,
        generated,
    };

    let first = plan(&input(vec![modlist(f.temp.path(), "Zebra.archive\r\nAlpha.archive")], vec![shipped.clone()])).unwrap();
    assert!(first.conflicts().is_empty());
    assert_eq!(first.winners().iter().find(|file| file.rel_path == rel).unwrap().mod_id, ModId::MIN);
    let manifest = f.deploy(&first, None);
    assert_eq!(read(&dest), "Zebra.archive\r\nAlpha.archive");
    assert_eq!(read(&f.root.join("archive/pc/mod/Clothes.archive")), "archive");

    let updated = plan(&input(vec![modlist(f.temp.path(), "Alpha.archive\r\nZebra.archive")], vec![shipped.clone()])).unwrap();
    let manifest = f.deploy(&updated, Some(&manifest));
    assert_eq!(read(&dest), "Alpha.archive\r\nZebra.archive");

    let without = plan(&input(Vec::new(), vec![shipped])).unwrap();
    let manifest = f.deploy(&without, Some(&manifest));
    assert_eq!(read(&dest), "from a mod");
    assert_eq!(manifest.files().find(|file| file.rel_path == rel).unwrap().mod_id, 1);

    let owned = plan(&input(vec![modlist(f.temp.path(), "Zebra.archive")], vec![])).unwrap();
    let manifest = f.deploy(&owned, Some(&manifest));
    assert_eq!(read(&dest), "Zebra.archive");
    write(&dest, "edited by the user");
    let again = plan(&input(vec![modlist(f.temp.path(), "Alpha.archive")], vec![])).unwrap();
    let manifest = f.deploy(&again, Some(&manifest));
    assert_eq!(read(&dest), "edited by the user");
    assert_eq!(manifest.preserved().collect::<Vec<_>>(), [rel.as_path()]);
    let report = f.purge(&manifest);
    assert_eq!(read(&dest), "edited by the user");
    assert!(report.preserved.iter().any(|path| path == &rel));

    let f = Fixture::new();
    let dest = f.root.join(&rel);
    write(&dest, "the player's list");
    let owned = plan(&DeployInput {
        game_root: f.root.clone(),
        mod_dir: PathBuf::new(),
        mods: vec![],
        generated: vec![modlist(f.temp.path(), "managed")],
    })
    .unwrap();
    let manifest = f.deploy(&owned, None);
    assert_eq!(read(&dest), "managed");
    let report = f.purge(&manifest);
    assert_eq!(read(&dest), "the player's list");
    assert!(report.restored.iter().any(|path| path == &rel));

    let f = Fixture::new();
    let dest = f.root.join(&rel);
    let owned = plan(&DeployInput {
        game_root: f.root.clone(),
        mod_dir: PathBuf::new(),
        mods: vec![],
        generated: vec![modlist(f.temp.path(), "managed")],
    })
    .unwrap();
    let manifest = f.deploy(&owned, None);
    assert_eq!(read(&dest), "managed");
    let cleared = plan(&DeployInput {
        game_root: f.root.clone(),
        mod_dir: PathBuf::new(),
        mods: vec![],
        generated: vec![],
    })
    .unwrap();
    let manifest = f.deploy(&cleared, Some(&manifest));
    assert!(!dest.exists());
    assert_eq!(manifest.files().count(), 0);
}

#[test]
fn hogwarts_prefixes_are_applied_after_conflicts() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Hogwarts");
    fs::create_dir_all(&root).unwrap();
    let lanterns = temp.path().join("lanterns");
    let robes = temp.path().join("robes");
    write(&lanterns.join("Phoenix/Content/Paks/~mods/lanterns/outfit_P.pak"), "lantern");
    write(&lanterns.join("Phoenix/Content/Paks/LogicMods/spell.pak"), "logic");
    write(&robes.join("Phoenix/Content/Paks/~mods/robes/outfit_P.pak"), "robe");
    let mut planned = plan(&DeployInput {
        game_root: root,
        mod_dir: PathBuf::new(),
        mods: vec![
            DeployMod {
                id: 1,
                name: "Lanterns".into(),
                staging_dir: lanterns,
                target: DeployTarget::GameRoot,
            },
            DeployMod {
                id: 2,
                name: "Robes".into(),
                staging_dir: robes,
                target: DeployTarget::GameRoot,
            },
        ],
        generated: Vec::new(),
    })
    .unwrap();
    assert!(planned.conflicts().is_empty(), "distinct folders are not conflicts");
    let mut prefixes = std::collections::HashMap::new();
    prefixes.insert("lanterns".into(), "AAA".into());
    prefixes.insert("robes".into(), "AAB".into());
    planned.prefix_pak_folders(&prefixes).unwrap();
    let paths: Vec<String> = planned
        .winners()
        .iter()
        .map(|file| file.rel_path.to_string_lossy().replace('\\', "/"))
        .collect();
    assert!(paths.iter().any(|path| path == "Phoenix/Content/Paks/~mods/AAA-lanterns/outfit_P.pak"));
    assert!(paths.iter().any(|path| path == "Phoenix/Content/Paks/~mods/AAB-robes/outfit_P.pak"));
    assert!(paths.iter().any(|path| path == "Phoenix/Content/Paks/LogicMods/spell.pak"));
}

#[test]
fn a_hogwarts_prefix_that_lands_on_another_mods_folder_is_a_collision() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Hogwarts");
    fs::create_dir_all(&root).unwrap();
    let lanterns = temp.path().join("lanterns");
    let copy = temp.path().join("copy");
    write(&lanterns.join("Phoenix/Content/Paks/~mods/lanterns/outfit_P.pak"), "lantern");
    // A folder already named like a prefixed one.
    write(&copy.join("Phoenix/Content/Paks/~mods/AAA-lanterns/outfit_P.pak"), "copy");
    let mods = [(1, "Lanterns", lanterns), (2, "Copy", copy)]
        .into_iter()
        .map(|(id, name, staging_dir)| DeployMod {
            id,
            name: name.into(),
            staging_dir,
            target: DeployTarget::GameRoot,
        })
        .collect();
    let mut planned = plan(&DeployInput {
        game_root: root,
        mod_dir: PathBuf::new(),
        mods,
        generated: Vec::new(),
    })
    .unwrap();
    let prefixes = std::collections::HashMap::from([("lanterns".to_string(), "AAA".to_string())]);
    let error = planned.prefix_pak_folders(&prefixes).unwrap_err();
    assert!(matches!(error, DeployError::PathCollision(path)
        if path.to_string_lossy().replace('\\', "/") == "Phoenix/Content/Paks/~mods/AAA-lanterns/outfit_P.pak"));
}

#[test]
fn deploy_refuses_two_winners_for_one_path() {
    let fixture = Fixture::new();
    let mut planned = fixture.plan(vec![fixture.staged(1, &[("Meshes/A.nif", "one")])]);
    let mut twin = planned.winners[0].clone();
    twin.rel_path = "MESHES/a.nif".into();
    planned.winners.push(twin);
    let error = deploy(&planned, None, &fixture.backup, noop_sink()).unwrap_err();
    assert!(matches!(error, DeployError::PathCollision(_)), "{error:?}");
    assert!(!fixture.root.join("Data/Meshes/A.nif").exists());
    planned.winners.pop();
    fixture.deploy(&planned, None);
    assert_eq!(read(&fixture.root.join("Data/Meshes/A.nif")), "one");
}

#[test]
fn file_stamps_tell_a_replaced_file_from_the_recorded_one() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("archive.zip");
    fs::write(&path, b"archive").unwrap();
    let recorded = file_stamp(&path).unwrap().unwrap();
    assert_eq!(file_stamp(&path).unwrap(), Some(recorded));

    // Same name, same size, different file.
    let moved = temp.path().join("kept.zip");
    fs::rename(&path, &moved).unwrap();
    fs::write(&path, b"another").unwrap();
    assert_ne!(file_stamp(&path).unwrap(), Some(recorded));
    assert_eq!(file_stamp(&moved).unwrap(), Some(recorded));

    assert_eq!(file_stamp(temp.path()).unwrap(), None);
    assert_eq!(file_stamp(&temp.path().join("missing.zip")).unwrap(), None);
}

#[test]
fn ownership_follows_deployed_files_not_preserved_ones() {
    let f = Fixture::new();
    let mut root = f.staged(1, &[("Starfield.ini", "[General]\nmod=1\n")]);
    root.target = DeployTarget::GameRoot;
    let data = f.staged(2, &[("Plugin.esp", "plugin")]);
    let plan = f.plan(vec![root, data]);
    let manifest = f.deploy(&plan, None);
    assert!(manifest.owns(Path::new("Starfield.ini")));
    assert!(manifest.owns(Path::new("starfield.INI")));
    assert!(manifest.owns(Path::new("Data/Plugin.esp")));
    assert!(!manifest.owns(Path::new("Plugin.esp")));
    assert!(!manifest.owns(Path::new("StarfieldPrefs.ini")));

    // An edited deployed file is the player's now, not the mod's.
    let ini = f.root.join("Starfield.ini");
    fs::remove_file(&ini).unwrap();
    write(&ini, "[General]\nplayer=1\n");
    let current = f.deploy(&plan, Some(&manifest));
    assert!(!current.owns(Path::new("Starfield.ini")));
}
