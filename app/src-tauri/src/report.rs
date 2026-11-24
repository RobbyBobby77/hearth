//! Problem reports: a zip of version, game, mods, health, logs, the last deploy
//! summary and settings. Every text file passes through [`crate::redact`].
//!
//! The zip never contains `downloads.json` (signed download URLs), the Windows
//! credential store, or the database file.

use crate::ctx::{Ctx, blocking, lock};
use crate::dto::{DeploySummary, ReportItem, ReportPreview, ReportSaved};
use crate::error::{CmdError, CmdResult};
use crate::health::{Health, IssueView, issue_views};
use crate::redact::{Identity, redact};
use hearth_core::{GameId, ModId, ModSource};
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;
use tauri::State;
use tauri_plugin_opener::OpenerExt;

const LOG_LINES: usize = 2_000;
const LOG_BYTE_CAP: u64 = 2_000_000;

static PREPARED: Mutex<Option<Vec<(String, String)>>> = Mutex::new(None);

struct ReportMod {
    name: String,
    version: Option<String>,
    enabled: bool,
    nexus_mod_id: Option<u64>,
    nexus_file_id: Option<u64>,
}

struct ReportIssue {
    severity: String,
    title: String,
    detail: String,
    plugin: Option<String>,
}

struct ReportFacts {
    version: String,
    windows: String,
    game_id: Option<String>,
    store: Option<String>,
    mods: Vec<ReportMod>,
    health: Vec<ReportIssue>,
    deploy: Option<DeploySummary>,
    settings: Vec<(String, String)>,
    logs: Vec<(String, String)>,
}

struct BuiltReport {
    items: Vec<ReportItem>,
    text: String,
    files: Vec<(String, String)>,
}

fn is_secret_setting(key: &str) -> bool {
    let key = key.to_ascii_lowercase().replace('-', "_");
    [
        "api_key",
        "apikey",
        "token",
        "secret",
        "password",
        "credential",
        "keyring",
        "authorization",
        "bearer",
    ]
    .iter()
    .any(|marker| key.contains(marker))
}

fn build_report(facts: &ReportFacts, identity: &Identity) -> BuiltReport {
    let mut files = vec![
        (
            "system.txt".to_string(),
            redact(&system_text(facts), identity),
        ),
        (
            "mods.txt".to_string(),
            redact(&mods_text(&facts.mods), identity),
        ),
        (
            "health.txt".to_string(),
            redact(&health_text(&facts.health), identity),
        ),
        (
            "deploy.json".to_string(),
            redact(&deploy_text(&facts.deploy), identity),
        ),
        (
            "settings.json".to_string(),
            redact(&settings_text(&facts.settings), identity),
        ),
    ];
    if facts.logs.is_empty() {
        files.push((
            "logs/none.txt".to_string(),
            redact("No log files were found.\n", identity),
        ));
    } else {
        for (name, body) in &facts.logs {
            let safe = redact(name, identity).replace(['/', '\\'], "_");
            files.push((format!("logs/{safe}"), redact(body, identity)));
        }
    }

    let items = report_items(facts, &files)
        .into_iter()
        .map(|item| ReportItem {
            name: item.name,
            summary: redact(&item.summary, identity),
        })
        .collect::<Vec<_>>();
    let text = files
        .iter()
        .map(|(name, body)| format!("===== {name} =====\n{body}"))
        .collect::<Vec<_>>()
        .join("\n");
    BuiltReport { items, text, files }
}

fn report_items(facts: &ReportFacts, files: &[(String, String)]) -> Vec<ReportItem> {
    let game = facts.game_id.as_deref().unwrap_or("none");
    let store = facts.store.as_deref().unwrap_or("none");
    let enabled = facts.mods.iter().filter(|m| m.enabled).count();
    let kept = facts
        .settings
        .iter()
        .filter(|(key, _)| !is_secret_setting(key))
        .count();
    let dropped = facts.settings.len() - kept;
    let settings_summary = if dropped == 0 {
        format!("{kept} settings.")
    } else {
        format!("{kept} settings. {dropped} secret entries left out.")
    };
    let mut items = vec![
        ReportItem {
            name: "system.txt".into(),
            summary: format!(
                "Hearth {} on {}. Active game: {game} ({store}).",
                facts.version, facts.windows
            ),
        },
        ReportItem {
            name: "mods.txt".into(),
            summary: format!(
                "{} mods, {enabled} enabled. Names, versions and Nexus ids.",
                facts.mods.len()
            ),
        },
        ReportItem {
            name: "health.txt".into(),
            summary: format!(
                "{} current health issue{}.",
                facts.health.len(),
                if facts.health.len() == 1 { "" } else { "s" }
            ),
        },
        ReportItem {
            name: "deploy.json".into(),
            summary: match &facts.deploy {
                Some(deploy) => format!(
                    "Last deploy: {} files, {} added, {} removed, {} conflicts.",
                    deploy.files, deploy.added, deploy.removed, deploy.conflicts
                ),
                None => "No deployment has run in this session.".into(),
            },
        },
        ReportItem {
            name: "settings.json".into(),
            summary: settings_summary,
        },
    ];
    for (name, body) in files.iter().filter(|(name, _)| name.starts_with("logs/")) {
        let lines = if body.trim().is_empty() {
            0
        } else {
            body.lines().count()
        };
        items.push(ReportItem {
            name: name.clone(),
            summary: format!("{lines} lines from the newest logs."),
        });
    }
    items
}

fn system_text(facts: &ReportFacts) -> String {
    format!(
        "Hearth {}\nWindows {}\nActive game: {}\nStore: {}\n",
        facts.version,
        facts.windows,
        facts.game_id.as_deref().unwrap_or("none"),
        facts.store.as_deref().unwrap_or("none"),
    )
}

fn mods_text(mods: &[ReportMod]) -> String {
    let enabled = mods.iter().filter(|m| m.enabled).count();
    let mut out = format!("Mods: {}\nEnabled: {enabled}\n\n", mods.len());
    if mods.is_empty() {
        out.push_str("No mods installed.\n");
        return out;
    }
    for m in mods {
        let version = m.version.as_deref().unwrap_or("unknown version");
        let nexus = match (m.nexus_mod_id, m.nexus_file_id) {
            (Some(id), Some(file)) => format!("nexus {id} file {file}"),
            (Some(id), None) => format!("nexus {id}"),
            _ => "not from Nexus".into(),
        };
        let state = if m.enabled { "enabled" } else { "disabled" };
        out.push_str(&format!("- {} {version} ({nexus}) {state}\n", m.name));
    }
    out
}

fn health_text(issues: &[ReportIssue]) -> String {
    if issues.is_empty() {
        return "No health issues.\n".into();
    }
    let mut out = format!("Issues: {}\n\n", issues.len());
    for issue in issues {
        out.push_str(&format!(
            "[{}] {}\n{}\n",
            issue.severity, issue.title, issue.detail
        ));
        if let Some(plugin) = &issue.plugin {
            out.push_str(&format!("Plugin: {plugin}\n"));
        }
        out.push('\n');
    }
    out
}

fn deploy_text(deploy: &Option<DeploySummary>) -> String {
    match deploy {
        Some(summary) => serde_json::to_string_pretty(summary).unwrap_or_else(|_| "{}".into()),
        None => "{\n  \"note\": \"No deployment has run in this session.\"\n}\n".into(),
    }
}

fn settings_text(settings: &[(String, String)]) -> String {
    let mut map = serde_json::Map::new();
    for (key, value) in settings {
        if is_secret_setting(key) {
            continue;
        }
        let parsed = serde_json::from_str::<serde_json::Value>(value)
            .unwrap_or_else(|_| serde_json::Value::String(value.clone()));
        map.insert(key.clone(), parsed);
    }
    serde_json::to_string_pretty(&map).unwrap_or_else(|_| "{}".into())
}

fn collect(ctx: &crate::ctx::AppCtx, issues: Vec<IssueView>) -> CmdResult<ReportFacts> {
    let (game_id, store_name, mods) = collect_mods(ctx)?;
    let settings = ctx.store().settings()?;
    let deploy = game_id.as_ref().and_then(crate::deploy::last_summary);
    Ok(ReportFacts {
        version: env!("CARGO_PKG_VERSION").to_string(),
        windows: windows_version(),
        game_id: game_id.map(|id| id.to_string()),
        store: store_name,
        mods,
        health: issues
            .into_iter()
            .map(|issue| ReportIssue {
                severity: issue.severity.to_string(),
                title: issue.title,
                detail: issue.detail,
                plugin: issue.plugin,
            })
            .collect(),
        deploy,
        settings,
        logs: read_logs(&ctx.paths.logs()),
    })
}

fn collect_mods(
    ctx: &crate::ctx::AppCtx,
) -> CmdResult<(Option<GameId>, Option<String>, Vec<ReportMod>)> {
    let active = match ctx.active() {
        Ok(active) => active,
        Err(_) => return Ok((None, None, Vec::new())),
    };
    let store_name = serde_json::to_value(active.install.store)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string));
    let mods = ctx.store().mods_for_game(&active.def.id)?;
    let enabled: HashMap<ModId, bool> = ctx
        .store()
        .profile_mods(active.profile)?
        .into_iter()
        .map(|row| (row.mod_id, row.enabled))
        .collect();
    let mut listed = Vec::with_capacity(mods.len());
    for m in mods {
        let (nexus_mod_id, nexus_file_id) = match m.source {
            Some(ModSource::Nexus(nexus)) => (Some(nexus.mod_id), nexus.file_id),
            _ => (None, None),
        };
        listed.push(ReportMod {
            name: m.name,
            version: m.version,
            enabled: enabled.get(&m.id).copied().unwrap_or(false),
            nexus_mod_id,
            nexus_file_id,
        });
    }
    listed.sort_by_key(|mod_row| mod_row.name.to_lowercase());
    Ok((Some(active.def.id), store_name, listed))
}

fn read_logs(dir: &Path) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if skipped_name(&name) {
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        found.push((modified, path, name));
    }
    found.sort_by_key(|row| std::cmp::Reverse(row.0));
    let mut remaining = LOG_LINES;
    let mut chunks = Vec::new();
    for (_, path, name) in found {
        if remaining == 0 {
            break;
        }
        let Ok(text) = read_capped(&path, LOG_BYTE_CAP) else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        let take = lines.len().min(remaining);
        if take == 0 {
            continue;
        }
        let body = lines[lines.len() - take..].join("\n");
        remaining -= take;
        chunks.push((name, body));
    }
    chunks.reverse();
    chunks
}

fn skipped_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower == "downloads.json"
        || lower.ends_with(".db")
        || lower.ends_with(".db-wal")
        || lower.ends_with(".db-shm")
}

fn read_capped(path: &Path, cap: u64) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len > cap {
        file.seek(SeekFrom::End(-(cap as i64)))?;
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if len > cap
        && let Some(index) = text.find('\n')
    {
        return Ok(text[index + 1..].to_string());
    }
    Ok(text)
}

fn windows_version() -> String {
    #[cfg(windows)]
    {
        let Ok(key) =
            windows_registry::LOCAL_MACHINE.open(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")
        else {
            return "Windows".into();
        };
        let product = key
            .get_string("ProductName")
            .unwrap_or_else(|_| "Windows".into());
        let display = key.get_string("DisplayVersion").unwrap_or_default();
        let build = key.get_string("CurrentBuild").unwrap_or_default();
        let mut text = product;
        if !display.is_empty() {
            text.push(' ');
            text.push_str(&display);
        }
        if !build.is_empty() {
            text.push_str(&format!(" (build {build})"));
        }
        text
    }
    #[cfg(not(windows))]
    {
        std::env::consts::OS.to_string()
    }
}

fn desktop_dir() -> String {
    dirs::desktop_dir()
        .map(|path| path.display().to_string())
        .unwrap_or_default()
}

async fn prepare(ctx: Ctx, issues: Vec<IssueView>) -> CmdResult<BuiltReport> {
    blocking(move || {
        let facts = collect(&ctx, issues)?;
        Ok(build_report(&facts, &Identity::from_env()))
    })
    .await
}

fn write_zip(path: &Path, files: &[(String, String)]) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipWriter::new(file);
    for (name, contents) in files {
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(name.replace('\\', "/"), opts)
            .map_err(|e| e.to_string())?;
        zip.write_all(contents.as_bytes())
            .map_err(|e| e.to_string())?;
    }
    zip.finish().map_err(|e| e.to_string())?;
    Ok(())
}

fn unique_zip(dir: &Path) -> PathBuf {
    let now = time::OffsetDateTime::now_utc();
    let stem = format!(
        "hearth-report-{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    );
    let direct = dir.join(format!("{stem}.zip"));
    if !direct.exists() {
        return direct;
    }
    for n in 2..1000 {
        let path = dir.join(format!("{stem}-{n}.zip"));
        if !path.exists() {
            return path;
        }
    }
    dir.join(format!("{stem}-{}.zip", std::process::id()))
}

fn write_report(directory: &str, files: &[(String, String)]) -> CmdResult<ReportSaved> {
    let dir = PathBuf::from(directory);
    if !dir.is_dir() {
        return Err(CmdError::user("Choose a folder to save the report in."));
    }
    let path = unique_zip(&dir);
    let partial = dir.join(format!(
        ".{}.partial",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    if let Err(e) = write_zip(&partial, files) {
        let _ = std::fs::remove_file(&partial);
        return Err(CmdError::user(format!("Couldn't write the report: {e}")));
    }
    if let Err(e) = std::fs::rename(&partial, &path) {
        let _ = std::fs::remove_file(&partial);
        return Err(CmdError::user(format!("Couldn't write the report: {e}")));
    }
    Ok(ReportSaved {
        path: path.display().to_string(),
        directory: dir.display().to_string(),
    })
}

#[tauri::command]
pub async fn report_preview(
    ctx: State<'_, Ctx>,
    health: State<'_, Health>,
) -> CmdResult<ReportPreview> {
    let built = prepare(ctx.inner().clone(), issue_views(&health)).await?;
    let preview = ReportPreview {
        items: built.items,
        text: built.text,
        default_directory: desktop_dir(),
    };
    *lock(&PREPARED) = Some(built.files);
    Ok(preview)
}

#[tauri::command]
pub async fn report_save(
    ctx: State<'_, Ctx>,
    health: State<'_, Health>,
    directory: String,
    reveal: Option<bool>,
) -> CmdResult<ReportSaved> {
    let ctx = ctx.inner().clone();
    // Clone the cache out so the mutex guard is dropped before any await.
    let cached = lock(&PREPARED).clone();
    let files = match cached {
        Some(files) => files,
        None => prepare(ctx.clone(), issue_views(&health)).await?.files,
    };
    let saved = blocking(move || write_report(&directory, &files)).await?;
    if reveal.unwrap_or(true)
        && let Err(e) = ctx.app.opener().open_path(&saved.directory, None::<&str>)
    {
        tracing::warn!(error = %e, "couldn't open the report folder");
    }
    *lock(&PREPARED) = None;
    Ok(saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::redact::Identity;

    fn identity() -> Identity {
        Identity {
            user_name: "Casey Quinn".into(),
            profile_path: r"C:\Users\Casey Quinn".into(),
            computer_name: "RYZEN-BOX".into(),
            secrets: vec!["Hearth-E2E-keyring-9f3c2a".into()],
        }
    }

    fn facts() -> ReportFacts {
        ReportFacts {
            version: "0.2.2".into(),
            windows: "Windows 11 Pro 25H2 (build 26200)".into(),
            game_id: Some("skyrimse".into()),
            store: Some("steam".into()),
            mods: vec![ReportMod {
                name: "SkyUI".into(),
                version: Some("5.2".into()),
                enabled: true,
                nexus_mod_id: Some(12604),
                nexus_file_id: Some(35407),
            }],
            health: vec![ReportIssue {
                severity: "error".into(),
                title: "SkyUI needs SKSE".into(),
                detail: r"Looked in C:\Users\Casey Quinn\Games on RYZEN-BOX".into(),
                plugin: Some("SkyUI.esp".into()),
            }],
            deploy: Some(DeploySummary {
                files: 12,
                added: 3,
                removed: 1,
                copied: 0,
                conflicts: 2,
                duration_ms: 40,
                preserved: vec![r"C:\Users\Casey Quinn\Documents\Skyrim\plugins.txt".into()],
            }),
            settings: vec![
                ("active_game".into(), r#""skyrimse""#.into()),
                ("nexus.api_key".into(), r#""SHOULD-NOT-APPEAR-IN-REPORT""#.into()),
                ("nexus.user".into(), r#"{"name":"Dovahkiin","userId":1}"#.into()),
            ],
            logs: vec![(
                "hearth.log".into(),
                "opened C:\\Users\\Casey Quinn\\AppData\\Roaming\\Hearth\\hearth.db on RYZEN-BOX\n\
                 user Casey Quinn mail casey.quinn@example.com\n\
                 nxm://skyrimspecialedition/mods/12604/files/35407?key=a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4&expires=1893456000\n\
                 service Hearth-E2E-keyring-9f3c2a\n\
                 skipped downloads.json"
                    .into(),
            )],
        }
    }

    #[test]
    fn report_lists_public_facts_and_drops_secrets() {
        let built = build_report(&facts(), &identity());
        let names: Vec<&str> = built.files.iter().map(|(name, _)| name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "system.txt",
                "mods.txt",
                "health.txt",
                "deploy.json",
                "settings.json",
                "logs/hearth.log"
            ]
        );
        assert!(
            names
                .iter()
                .all(|name| *name != "downloads.json" && !name.ends_with(".db"))
        );
        let blob = built.text.clone();
        assert!(blob.contains("Hearth 0.2.2"));
        assert!(blob.contains("skyrimse"));
        assert!(blob.contains("steam"));
        assert!(blob.contains("SkyUI 5.2 (nexus 12604 file 35407) enabled"));
        assert!(blob.contains("SkyUI needs SKSE"));
        assert!(blob.contains("active_game"));
        assert!(blob.contains("Dovahkiin"));
        assert!(!blob.contains("SHOULD-NOT-APPEAR-IN-REPORT"));
        assert!(!blob.contains("nexus.api_key"));
        assert!(!blob.contains("Casey Quinn"));
        assert!(!blob.contains("casey quinn"));
        assert!(!blob.to_ascii_lowercase().contains(r"c:\users"));
        assert!(!blob.to_ascii_lowercase().contains("c:/users"));
        assert!(!blob.contains("RYZEN-BOX"));
        assert!(!blob.contains("ryzen-box"));
        assert!(!blob.contains("example.com"));
        assert!(!blob.contains("a1b2c3d4e5f6"));
        assert!(!blob.contains("1893456000"));
        assert!(!blob.contains("Hearth-E2E-keyring-9f3c2a"));
        assert!(blob.contains("<user>"));
        assert!(blob.contains("<pc>"));
        assert!(blob.contains("key=<redacted>"));
        assert!(blob.contains("expires=<redacted>"));
        assert!(built.items.iter().any(|item| item.name == "mods.txt"));
    }

    #[test]
    fn zip_round_trip_keeps_redacted_text_only() {
        let built = build_report(&facts(), &identity());
        let dir = tempfile::tempdir().unwrap();
        let saved = write_report(dir.path().to_str().unwrap(), &built.files).unwrap();
        assert!(saved.path.contains("hearth-report-"));
        assert!(saved.path.ends_with(".zip"));
        let file = std::fs::File::open(&saved.path).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut blob = String::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().to_string();
            assert_ne!(name, "downloads.json");
            assert!(!name.ends_with(".db"));
            entry.read_to_string(&mut blob).unwrap();
        }
        assert!(blob.contains("0.2.2"));
        assert!(!blob.contains("Casey"));
        assert!(!blob.contains("SHOULD-NOT-APPEAR-IN-REPORT"));
    }
}
