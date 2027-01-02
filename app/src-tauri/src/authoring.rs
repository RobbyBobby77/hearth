//! Turn the active profile into a collection archive Hearth and Vortex can read.
//!
//! Uploading to Nexus Mods needs an approved Collections app, which Hearth does
//! not have. Saving writes a zip the user can upload on the website.

use crate::ctx::{Ctx, blocking};
use crate::dto::{AuthoredCollectionView, AuthoredExportView, CollectionDraftView, DraftModView, DraftPluginView};
use crate::error::{CmdError, CmdResult};
use crate::plugins;
use hearth_collections::{Draft, DraftMod, DraftSource, FomodChoices, manifest_from_draft, write_collection_zip_from_files};
use hearth_core::store::{AuthoredCollection, NewAuthored, Store};
use hearth_core::{Category, ModId, ModRecord, ModSource, ProfileMod};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::State;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveMod {
    pub mod_id: ModId,
    pub optional: bool,
    pub instructions: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveCollectionInput {
    pub collection_id: Option<i64>,
    pub name: String,
    #[serde(default)]
    pub author: String,
    pub summary: String,
    pub version: String,
    pub image_path: Option<String>,
    pub destination: String,
    pub mods: Vec<SaveMod>,
}

#[derive(Serialize, Deserialize)]
struct StoredDraft {
    #[serde(default)]
    author: String,
    mods: Vec<SaveMod>,
}

#[tauri::command]
pub async fn collection_draft(ctx: State<'_, Ctx>) -> CmdResult<CollectionDraftView> {
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let loaded = plugins::load_for(ctx.clone(), active.clone()).await.ok();
    let plugins_known = loaded.is_some();
    let plugins = loaded
        .unwrap_or_default()
        .into_iter()
        .map(|plugin| DraftPluginView { name: plugin.name, enabled: plugin.active })
        .collect();
    let store = ctx.store();
    let categories = store.categories(&active.def.id)?;
    let records = store.mods_for_game(&active.def.id)?;
    let rows = store.profile_mods(active.profile)?;
    let mut mods = Vec::new();
    for row in &rows {
        let Some(record) = records.iter().find(|record| record.id == row.mod_id) else { continue };
        mods.push(draft_mod(&store, &categories, record, row)?);
    }
    Ok(CollectionDraftView { mods, plugins, plugins_known })
}

#[tauri::command]
pub async fn list_authored_collections(ctx: State<'_, Ctx>) -> CmdResult<Vec<AuthoredCollectionView>> {
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let store = ctx.store();
    let rows = store.authored_collections(&active.def.id)?;
    rows.into_iter().map(|row| view(&store, row)).collect()
}

#[tauri::command]
pub async fn save_authored_collection(ctx: State<'_, Ctx>, input: SaveCollectionInput) -> CmdResult<AuthoredCollectionView> {
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let destination = PathBuf::from(input.destination.trim());
    if destination.as_os_str().is_empty() {
        return Err(CmdError::user("Choose where to save the collection file."));
    }
    if input.mods.is_empty() {
        return Err(CmdError::user("Pick at least one mod."));
    }
    if active.def.nexus_domain.is_empty() {
        return Err(CmdError::user(format!(
            "A collection needs the game's page on Nexus Mods, and Firefellow doesn't know the one for {} yet. Download a mod for it from Nexus Mods, then try again.",
            active.def.name
        )));
    }

    let plugins = plugins::load_for(ctx.clone(), active.clone())
        .await
        .ok()
        .map(|plugins| {
            plugins
                .into_iter()
                .map(|plugin| hearth_collections::DraftPlugin { name: plugin.name, enabled: plugin.active })
                .collect()
        });

    let prepared = {
        let store = ctx.store();
        let records = store.mods_for_game(&active.def.id)?;
        let categories = store.categories(&active.def.id)?;
        let mut used_files = HashSet::new();
        let mut mods = Vec::new();
        let mut bundles = Vec::new();
        for chosen in &input.mods {
            let record = records
                .iter()
                .find(|record| record.id == chosen.mod_id && record.game == active.def.id)
                .ok_or_else(|| CmdError::user("One of the selected mods is no longer installed."))?;
            let choices: Option<FomodChoices> = store.fomod_choices(record.id)?;
            let (source, bundle) = share_source(record, &mut used_files)?;
            if let Some(bundle) = bundle {
                bundles.push(bundle);
            }
            mods.push(DraftMod {
                name: record.name.clone(),
                version: record.version.clone().unwrap_or_default(),
                optional: chosen.optional,
                instructions: Some(chosen.instructions.clone()).filter(|text| !text.trim().is_empty()),
                author: record.author.clone(),
                category: category_label(&categories, record),
                source,
                fomod: choices.filter(|choices| !choices.steps.is_empty()),
            });
        }
        (mods, bundles)
    };

    let draft = Draft {
        name: input.name.clone(),
        summary: input.summary.clone(),
        version: input.version.clone(),
        author: input.author.trim().to_owned(),
        domain_name: active.def.nexus_domain.clone(),
        mods: prepared.0,
        plugins,
    };
    let manifest = manifest_from_draft(&draft)?;
    let bundles = prepared.1;

    let now = now_secs();
    let draft_json = serde_json::to_string(&StoredDraft { author: draft.author.clone(), mods: input.mods.clone() })
        .map_err(|error| CmdError::user(format!("Couldn't remember this collection: {error}")))?;
    // A new row exists only so the history folder has an id. The revision is
    // committed after the archive is on disk, so a failed write does not skip
    // a revision or point at the user's image path.
    let (id, revision, created) = {
        let store = ctx.store();
        if let Some(collection_id) = input.collection_id {
            let row = store
                .authored_by_id(collection_id)?
                .filter(|row| row.game == active.def.id)
                .ok_or_else(|| CmdError::user("That collection is no longer on this game."))?;
            (row.id, row.revision + 1, false)
        } else {
            let row = store.insert_authored(&NewAuthored {
                game: active.def.id.clone(),
                name: input.name.trim().to_owned(),
                summary: input.summary.trim().to_owned(),
                version: input.version.trim().to_owned(),
                image_path: None,
                revision: 1,
                draft_json: draft_json.clone(),
                updated_at: now,
            })?;
            (row.id, row.revision, true)
        }
    };

    let history_dir = ctx.paths.root.join("collections").join("authored").join(id.to_string());
    let history_zip = history_dir.join(format!("r{revision}.zip"));
    let written = blocking({
        let destination = destination.clone();
        let history_zip = history_zip.clone();
        let history_dir = history_dir.clone();
        let source_image = input.image_path.clone();
        move || {
            fs::create_dir_all(&history_dir)?;
            let pairs: Vec<_> = bundles.iter()
                .map(|file| (file.file_name.as_str(), file.path.as_path()))
                .collect();
            let mut history = tempfile::NamedTempFile::new_in(&history_dir)?;
            write_collection_zip_from_files(&manifest, &pairs, history.as_file_mut())?;
            let parent = destination.parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            fs::create_dir_all(parent)?;
            let mut output = tempfile::NamedTempFile::new_in(parent)?;
            std::io::copy(&mut fs::File::open(history.path())?, output.as_file_mut())?;
            let stored = copy_image(source_image.as_deref(), &history_dir)?;
            history.into_temp_path().persist(&history_zip).map_err(|e| e.error)?;
            output.into_temp_path().persist(&destination).map_err(|e| e.error)?;
            Ok(stored)
        }
    })
    .await;
    let saved_image = match written {
        Ok(image) => image,
        Err(error) => {
            if created {
                let _ = ctx.store().delete_authored(id);
            }
            return Err(error);
        }
    };

    let image_path = match saved_image {
        Some(path) => Some(path.to_string_lossy().into_owned()),
        None => ctx.store().authored_by_id(id)?.and_then(|row| row.image_path),
    };
    {
        let store = ctx.store();
        let mut row = store
            .authored_by_id(id)?
            .ok_or_else(|| CmdError::user("The collection was saved, but its record disappeared."))?;
        row.name = input.name.trim().to_owned();
        row.summary = input.summary.trim().to_owned();
        row.version = input.version.trim().to_owned();
        row.revision = revision;
        row.draft_json = draft_json;
        row.image_path = image_path;
        row.updated_at = now;
        store.update_authored(&row)?;
        store.add_authored_export(id, revision, &history_zip.to_string_lossy(), now)?;
    }
    let row = ctx
        .store()
        .authored_by_id(id)?
        .ok_or_else(|| CmdError::user("The collection was saved, but its record disappeared."))?;
    view(&ctx.store(), row)
}

fn view(store: &Store, row: AuthoredCollection) -> CmdResult<AuthoredCollectionView> {
    let exports = store.authored_exports(row.id)?;
    let draft: StoredDraft = serde_json::from_str(&row.draft_json).unwrap_or(StoredDraft { author: String::new(), mods: Vec::new() });
    Ok(AuthoredCollectionView {
        id: row.id,
        name: row.name,
        author: draft.author,
        summary: row.summary,
        version: row.version,
        revision: row.revision.max(0) as u64,
        image_path: row.image_path,
        exports: exports
            .into_iter()
            .map(|export| AuthoredExportView {
                revision: export.revision.max(0) as u64,
                path: export.path,
                created_at: export.created_at,
            })
            .collect(),
        mods: draft
            .mods
            .into_iter()
            .map(|chosen| crate::dto::SavedModView {
                mod_id: chosen.mod_id,
                optional: chosen.optional,
                instructions: chosen.instructions,
            })
            .collect(),
    })
}

fn draft_mod(store: &Store, categories: &[Category], record: &ModRecord, row: &ProfileMod) -> CmdResult<DraftModView> {
    let choices: Option<FomodChoices> = store.fomod_choices(record.id)?;
    let (source, nexus_mod_id, nexus_file_id, archive_name) = match &record.source {
        Some(ModSource::Nexus(nexus)) if nexus.mod_id > 0 && nexus.file_id.unwrap_or(0) > 0 => {
            ("nexus", Some(nexus.mod_id), nexus.file_id, None)
        }
        Some(ModSource::Archive { path }) if path.is_file() => {
            ("bundle", None, None, path.file_name().map(|name| name.to_string_lossy().into_owned()))
        }
        _ => ("missing", None, None, None),
    };
    Ok(DraftModView {
        id: record.id,
        name: record.name.clone(),
        version: record.version.clone().unwrap_or_default(),
        author: record.author.clone(),
        enabled: row.enabled,
        priority: row.priority,
        category_name: category_label(categories, record).unwrap_or_else(|| "Uncategorized".into()),
        source: source.into(),
        nexus_mod_id,
        nexus_file_id,
        archive_name,
        has_fomod: choices.is_some_and(|choices| !choices.steps.is_empty()),
    })
}

fn category_label(categories: &[Category], record: &ModRecord) -> Option<String> {
    record.category_id.and_then(|id| categories.iter().find(|category| category.id == id).map(|category| category.name.clone()))
}

struct BundleFile {
    file_name: String,
    path: PathBuf,
}

fn share_source(record: &ModRecord, used: &mut HashSet<String>) -> CmdResult<(DraftSource, Option<BundleFile>)> {
    match &record.source {
        Some(ModSource::Nexus(nexus)) if nexus.mod_id > 0 && nexus.file_id.unwrap_or(0) > 0 => Ok((
            DraftSource::Nexus {
                mod_id: nexus.mod_id,
                file_id: nexus.file_id.unwrap_or(0),
                md5: None,
                file_size: None,
            },
            None,
        )),
        Some(ModSource::Archive { path }) if path.is_file() => {
            let file_name = bundle_name(path, used)?;
            Ok((DraftSource::Bundle { file_name: file_name.clone() }, Some(BundleFile { file_name, path: path.clone() })))
        }
        _ => Err(CmdError::user(format!(
            "{} can't be shared. It has no Nexus file id and Firefellow doesn't have its archive. Leave it out, or reinstall it from a file.",
            record.name
        ))),
    }
}

fn bundle_name(path: &Path, used: &mut HashSet<String>) -> CmdResult<String> {
    let raw = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "mod.zip".into());
    let cleaned: String = raw
        .chars()
        .map(|ch| if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { ch })
        .collect();
    let mut cleaned = cleaned.trim().trim_end_matches(['.', ' ']).to_owned();
    if cleaned.is_empty() {
        cleaned = "mod.zip".into();
    }
    let mut candidate = cleaned.clone();
    let mut n = 2;
    let (stem, extension) = match Path::new(&cleaned).file_stem().and_then(|stem| stem.to_str()) {
        Some(stem) => (stem, &cleaned[stem.len()..]),
        None => (cleaned.as_str(), ""),
    };
    while !used.insert(candidate.to_lowercase()) {
        candidate = format!("{stem}-{n}{extension}");
        n += 1;
    }
    if !hearth_collections::valid_bundle_file_name(&candidate) {
        return Err(CmdError::user(format!(
            "Can't bundle {} under a safe file name.",
            record_name(path)
        )));
    }
    Ok(candidate)
}

fn record_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "that archive".into())
}

fn copy_image(source: Option<&str>, history_dir: &Path) -> CmdResult<Option<PathBuf>> {
    let Some(source) = source.map(str::trim).filter(|path| !path.is_empty()) else { return Ok(None) };
    let source = Path::new(source);
    if !source.is_file() {
        return Err(CmdError::user("The collection image is missing."));
    }
    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if !matches!(extension.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif") {
        return Err(CmdError::user("The collection image needs to be a PNG, JPEG, WEBP or GIF."));
    }
    let dest = history_dir.join(format!("image.{extension}"));
    fs::copy(source, &dest)?;
    Ok(Some(dest))
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|elapsed| elapsed.as_secs() as i64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_names_are_unique_on_case_insensitive_filesystems() {
        let mut used = HashSet::new();
        let first = bundle_name(Path::new("one/\u{00c9}clair.ZIP"), &mut used).unwrap();
        let second = bundle_name(Path::new("two/\u{00e9}clair.zip"), &mut used).unwrap();
        assert_eq!(first, "\u{00c9}clair.ZIP");
        assert_ne!(first.to_lowercase(), second.to_lowercase());
        assert_eq!(Path::new(&second).extension().unwrap(), "zip");
    }
}
