//! The interface calls dialog plugin functions directly, and Tauri refuses
//! each one the main window's capability doesn't grant. Without a grant the
//! call fails, so the button seems to do nothing.

use regex::Regex;
use std::collections::BTreeSet;
use std::path::Path;

fn granted() -> BTreeSet<String> {
    let capability: serde_json::Value =
        serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
    capability["permissions"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|permission| permission.as_str().map(str::to_owned))
        .collect()
}

/// Dialog functions imported anywhere in `app/src`, as `open` or `save`.
fn dialog_functions(dir: &Path, found: &mut BTreeSet<String>) {
    let import = Regex::new(
        r#"\{([\w\s:,]*)\}\s*=\s*await import\("@tauri-apps/plugin-dialog"\)|import\s*\{([\w\s:,]*)\}\s*from\s*"@tauri-apps/plugin-dialog""#,
    )
    .unwrap();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            dialog_functions(&path, found);
            continue;
        }
        if !path.extension().is_some_and(|ext| ext == "svelte" || ext == "ts") {
            continue;
        }
        let text = std::fs::read_to_string(&path).unwrap();
        for captures in import.captures_iter(&text) {
            let names = captures.get(1).or(captures.get(2)).unwrap().as_str();
            for name in names.split(',') {
                let name = name.split([':', ' ']).find(|part| !part.is_empty());
                found.extend(name.map(str::to_owned));
            }
        }
    }
}

#[test]
fn every_dialog_the_interface_opens_is_granted() {
    let mut used = BTreeSet::new();
    dialog_functions(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../src"), &mut used);
    // Collection export saves through the native Save dialog.
    assert!(used.contains("save"), "{used:?}");
    let granted = granted();
    for function in used {
        let permission = format!("dialog:allow-{function}");
        assert!(
            granted.contains(&permission) || granted.contains("dialog:default"),
            "capabilities/default.json must grant {permission}"
        );
    }
}
