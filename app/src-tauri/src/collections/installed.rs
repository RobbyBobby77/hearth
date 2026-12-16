//! Collections the player has installed: grouped from each mod's collection
//! records, with what "Remove collection" would uninstall and what it keeps.

use super::Collections;
use crate::ctx::{Ctx, lock};
use crate::dto::{CollectionStage, InstalledCollectionView, KeptModView, RemoveModsResult};
use crate::error::{CmdError, CmdResult};
use hearth_core::store::CollectionMembership;
use hearth_core::{GameId, ModId, ModRecord};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use tauri::{Manager, State};

/// Setting: the newest revision Nexus Mods reported for each collection slug.
/// Written by the mod update check, read here, so listing makes no requests.
pub(crate) const LATEST_REVISIONS: &str = "collection_latest_revisions";

/// Slugs Hearth gives collections opened from a file. They have no Nexus page.
pub(crate) fn on_nexus(slug: &str) -> bool {
    !slug.is_empty() && !slug.starts_with("local-")
}

/// What one install session (finished or not) says about a collection.
#[derive(Debug, Clone)]
pub(crate) struct SessionRecord {
    pub slug: String,
    pub name: String,
    pub revision: u64,
    pub updated_at: u64,
    pub done: bool,
    pub running: bool,
    /// One entry per item the session planned; `None` when nothing was installed for it.
    pub items: Vec<Option<ModId>>,
}

impl Collections {
    pub(crate) fn records(&self, game: &GameId) -> Vec<SessionRecord> {
        lock(&self.sessions)
            .values()
            .filter(|s| &s.prepared.game.id == game)
            .map(|s| SessionRecord {
                slug: s.prepared.slug.clone(),
                name: s.prepared.name.clone(),
                revision: s.prepared.revision,
                updated_at: s.updated_at,
                done: s.stage == CollectionStage::Done,
                running: s.running() || s.driving,
                items: s.items.iter().map(|i| i.installed_mod).collect(),
            })
            .collect()
    }
}

/// Everything the list is built from, read beforehand so this stays pure.
pub(crate) struct Inputs<'a> {
    pub mods: &'a [ModRecord],
    pub enabled: &'a HashSet<ModId>,
    /// The collection that installed each mod (`mod_collection_memberships`).
    pub owned: &'a [(ModId, CollectionMembership)],
    /// Every mod each collection install used (`collection_mods`).
    pub used: &'a [(ModId, CollectionMembership)],
    pub sessions: &'a [SessionRecord],
    pub latest: &'a HashMap<String, u64>,
}

pub(crate) fn key_of(slug: Option<&str>, name: &str) -> String {
    match slug {
        Some(slug) if !slug.is_empty() => slug.to_string(),
        _ => format!("name:{name}"),
    }
}

#[derive(Default)]
struct Group {
    slug: Option<String>,
    name: String,
    revision: Option<u64>,
    owned: BTreeSet<ModId>,
    mods: BTreeSet<ModId>,
}

impl Group {
    fn take(&mut self, id: ModId, m: &CollectionMembership) {
        // The newest revision names the collection.
        if self.name.is_empty() || m.revision > self.revision {
            self.name = m.name.clone();
            self.revision = m.revision.or(self.revision);
        }
        self.slug = self.slug.take().or_else(|| m.slug.clone().filter(|s| !s.is_empty()));
        self.mods.insert(id);
    }
}

/// Who else uses a mod: the collection's key, and the record to move the mod
/// to if the collection that installed it is removed.
type OtherUsers = HashMap<ModId, BTreeMap<String, CollectionMembership>>;

fn other_users(inputs: &Inputs) -> OtherUsers {
    let mut users: OtherUsers = HashMap::new();
    for (id, m) in inputs.owned.iter().chain(inputs.used) {
        users.entry(*id).or_default().entry(key_of(m.slug.as_deref(), &m.name)).or_insert_with(|| m.clone());
    }
    // Installs from before `collection_mods` existed only have their session.
    for s in inputs.sessions {
        for id in s.items.iter().flatten() {
            users.entry(*id).or_default().entry(s.slug.clone()).or_insert_with(|| CollectionMembership {
                slug: Some(s.slug.clone()),
                revision: Some(s.revision),
                name: s.name.clone(),
                tested_version: None,
            });
        }
    }
    users
}

/// An installed collection and how to remove it.
pub(crate) struct Installed {
    pub view: InstalledCollectionView,
    /// Mods this collection installed that another collection still uses:
    /// they move to that collection when this one is removed.
    pub reassign: Vec<(ModId, CollectionMembership)>,
}

/// An install of this collection is running (or finishing its last writes).
fn installing(inputs: &Inputs, slug: &str) -> bool {
    inputs.sessions.iter().any(|s| s.running && s.slug == slug)
}

/// An earlier install of this collection finished: it has a finished session,
/// or the list of mods a completed install records.
fn installed_before(inputs: &Inputs, slug: &str) -> bool {
    inputs.sessions.iter().any(|s| s.done && s.slug == slug)
        || inputs.used.iter().any(|(_, m)| m.slug.as_deref() == Some(slug))
}

pub(crate) fn installed(inputs: &Inputs) -> Vec<Installed> {
    let mods: HashMap<ModId, &ModRecord> = inputs.mods.iter().map(|m| (m.id, m)).collect();
    let mut groups: BTreeMap<String, Group> = BTreeMap::new();
    for (id, m) in inputs.owned {
        if mods.contains_key(id) {
            let group = groups.entry(key_of(m.slug.as_deref(), &m.name)).or_default();
            group.take(*id, m);
            group.owned.insert(*id);
        }
    }
    for (id, m) in inputs.used {
        if mods.contains_key(id) {
            groups.entry(key_of(m.slug.as_deref(), &m.name)).or_default().take(*id, m);
        }
    }
    let users = other_users(inputs);
    let tested: HashMap<ModId, Option<String>> =
        inputs.owned.iter().map(|(id, m)| (*id, m.tested_version.clone())).collect();

    let mut out: Vec<Installed> = groups
        .into_iter()
        .filter_map(|(key, group)| {
            let installing = group.slug.as_deref().is_some_and(|slug| installing(inputs, slug));
            // A first install shows as its progress card until it finishes.
            if installing && !installed_before(inputs, group.slug.as_deref().unwrap_or_default()) {
                return None;
            }
            let mut remove = Vec::new();
            let mut keep = Vec::new();
            let mut reassign = Vec::new();
            for id in &group.mods {
                let name = mods.get(id).map(|m| m.name.clone()).unwrap_or_default();
                let other = users.get(id).and_then(|u| u.iter().find(|(k, _)| **k != key)).map(|(_, m)| m);
                match other {
                    Some(other) => {
                        keep.push(KeptModView { mod_id: *id, name, reason: format!("Also in {}", other.name) });
                        if group.owned.contains(id) {
                            let mut moved = other.clone();
                            moved.tested_version = tested.get(id).cloned().flatten();
                            reassign.push((*id, moved));
                        }
                    }
                    None if !group.owned.contains(id) => {
                        keep.push(KeptModView { mod_id: *id, name, reason: "Installed separately".into() });
                    }
                    None => remove.push(*id),
                }
            }
            let latest = group.slug.as_deref().filter(|s| on_nexus(s)).and_then(|s| inputs.latest.get(s)).copied();
            let missing = group.slug.as_deref().and_then(|slug| {
                let last = inputs.sessions.iter().filter(|s| s.done && s.slug == slug).max_by_key(|s| s.updated_at)?;
                Some(last.items.iter().filter(|id| !id.is_some_and(|id| mods.contains_key(&id))).count())
            });
            let view = InstalledCollectionView {
                on_nexus: group.slug.as_deref().is_some_and(on_nexus),
                // An update already installing isn't offered again.
                update_available: !installing && matches!((latest, group.revision), (Some(l), Some(r)) if l > r),
                installing,
                latest_revision: latest,
                enabled: group.mods.iter().filter(|id| inputs.enabled.contains(id)).count(),
                mod_ids: group.mods.into_iter().collect(),
                key,
                slug: group.slug,
                name: group.name,
                revision: group.revision,
                missing,
                remove,
                keep,
            };
            Some(Installed { view, reassign })
        })
        .collect();
    out.sort_by(|a, b| a.view.name.to_lowercase().cmp(&b.view.name.to_lowercase()).then_with(|| a.view.key.cmp(&b.view.key)));
    out
}

pub(crate) fn load(ctx: &Ctx, game: &GameId, profile: hearth_core::ProfileId) -> CmdResult<Vec<Installed>> {
    let sessions = ctx.app.state::<Collections>().records(game);
    let store = ctx.store();
    let mods = store.mods_for_game(game)?;
    let enabled: HashSet<ModId> =
        store.profile_mods(profile)?.into_iter().filter(|r| r.enabled).map(|r| r.mod_id).collect();
    let owned = store.collection_memberships_for_game(game)?;
    let used = store.collection_mods_for_game(game)?;
    let latest: HashMap<String, u64> = store.get_setting(LATEST_REVISIONS)?.unwrap_or_default();
    Ok(installed(&Inputs {
        mods: &mods,
        enabled: &enabled,
        owned: &owned,
        used: &used,
        sessions: &sessions,
        latest: &latest,
    }))
}

/// Collections with mods installed in the active game, for the current profile.
#[tauri::command]
pub fn list_installed_collections(ctx: State<'_, Ctx>) -> CmdResult<Vec<InstalledCollectionView>> {
    let Ok(active) = ctx.active() else { return Ok(Vec::new()) };
    Ok(load(ctx.inner(), &active.def.id, active.profile)?.into_iter().map(|c| c.view).collect())
}

/// Uninstalls a collection's mods through the normal removal path (which
/// updates the game folder through the deploy engine), keeping mods that
/// another collection uses or that were installed separately.
#[tauri::command]
pub async fn collection_remove(ctx: State<'_, Ctx>, key: String) -> CmdResult<RemoveModsResult> {
    let ctx = ctx.inner().clone();
    let active = ctx.active()?;
    let sessions = ctx.app.state::<Collections>().records(&active.def.id);
    if sessions.iter().any(|s| s.running && key_of(Some(&s.slug), &s.name) == key) {
        return Err(CmdError::user("Finish, pause or cancel this collection's install before removing it."));
    }
    let found = load(&ctx, &active.def.id, active.profile)?
        .into_iter()
        .find(|c| c.view.key == key)
        .ok_or_else(|| CmdError::user("That collection isn't installed any more. Check the Collections page."))?;
    let result = crate::mods::remove_mod_batch(&ctx, found.view.remove.clone()).await?;
    let store = ctx.store();
    for (id, membership) in &found.reassign {
        store.set_collection_membership(*id, membership)?;
    }
    // Mods that couldn't be removed are still this collection's.
    if result.failures.is_empty()
        && let Some(slug) = &found.view.slug
    {
        store.forget_collection_mods(slug)?;
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hearth_core::{DeployTarget, ModSource};

    fn record(id: ModId, name: &str) -> ModRecord {
        ModRecord {
            id,
            game: GameId::new("skyrimse"),
            name: name.into(),
            version: None,
            author: None,
            source: None::<ModSource>,
            staging_dir: format!("mods/{name}").into(),
            target: DeployTarget::ModDir,
            installed_at: 1,
            category_id: None,
        }
    }

    fn member(slug: Option<&str>, name: &str, revision: u64) -> CollectionMembership {
        CollectionMembership {
            slug: slug.map(str::to_string),
            revision: Some(revision),
            name: name.into(),
            tested_version: Some("1.0".into()),
        }
    }

    fn session(slug: &str, name: &str, done: bool, updated_at: u64, items: Vec<Option<ModId>>) -> SessionRecord {
        SessionRecord { slug: slug.into(), name: name.into(), revision: 1, updated_at, done, running: false, items }
    }

    struct Fixture {
        mods: Vec<ModRecord>,
        enabled: HashSet<ModId>,
        owned: Vec<(ModId, CollectionMembership)>,
        used: Vec<(ModId, CollectionMembership)>,
        sessions: Vec<SessionRecord>,
        latest: HashMap<String, u64>,
    }

    impl Fixture {
        fn run(&self) -> Vec<Installed> {
            installed(&Inputs {
                mods: &self.mods,
                enabled: &self.enabled,
                owned: &self.owned,
                used: &self.used,
                sessions: &self.sessions,
                latest: &self.latest,
            })
        }
    }

    /// Essentials (rev 2) installed Armor, Light and Water and reused the
    /// separately installed Banners. Lights (a later install) reused Light.
    fn fixture() -> Fixture {
        let essentials = member(Some("essentials"), "Essentials", 2);
        let lights = member(Some("lights"), "Lights", 1);
        Fixture {
            mods: vec![record(1, "Armor"), record(2, "Light"), record(3, "Banners"), record(4, "Water"), record(5, "Lamp")],
            enabled: HashSet::from([1, 2, 3]),
            owned: vec![(1, essentials.clone()), (2, essentials.clone()), (4, essentials.clone()), (5, lights.clone())],
            used: vec![(1, essentials.clone()), (2, essentials.clone()), (3, essentials.clone()), (2, lights.clone()), (5, lights)],
            sessions: vec![
                session("essentials", "Essentials", true, 10, vec![Some(1), Some(2), Some(3), Some(4), None]),
                session("essentials", "Essentials", false, 20, vec![Some(1)]),
            ],
            latest: HashMap::from([("essentials".to_string(), 3), ("lights".to_string(), 1)]),
        }
    }

    #[test]
    fn groups_mods_by_collection_with_counts_and_updates() {
        let list = fixture().run();
        let views: Vec<_> = list.iter().map(|c| &c.view).collect();
        assert_eq!(views.iter().map(|v| v.name.as_str()).collect::<Vec<_>>(), ["Essentials", "Lights"]);
        let essentials = views[0];
        assert_eq!(essentials.key, "essentials");
        assert_eq!(essentials.revision, Some(2));
        assert_eq!(essentials.mod_ids, [1, 2, 3, 4]);
        assert_eq!(essentials.enabled, 3);
        // The last finished install listed five entries; one was skipped.
        assert_eq!(essentials.missing, Some(1));
        assert!(essentials.update_available && essentials.on_nexus);
        assert_eq!(essentials.latest_revision, Some(3));
        let lights = views[1];
        assert_eq!((lights.mod_ids.as_slice(), lights.enabled, lights.missing), (&[2, 5][..], 1, None));
        assert!(!lights.update_available);
    }

    #[test]
    fn removal_keeps_shared_and_separately_installed_mods() {
        let list = fixture().run();
        let essentials = &list[0];
        assert_eq!(essentials.view.remove, [1, 4]);
        assert_eq!(essentials.view.keep, [
            KeptModView { mod_id: 2, name: "Light".into(), reason: "Also in Lights".into() },
            KeptModView { mod_id: 3, name: "Banners".into(), reason: "Installed separately".into() },
        ]);
        // Light moves to Lights, keeping the version Essentials tested.
        let mut moved = member(Some("lights"), "Lights", 1);
        moved.tested_version = Some("1.0".into());
        assert_eq!(essentials.reassign, [(2, moved)]);

        // Lights installed Lamp itself and reused Light from Essentials.
        let lights = &list[1];
        assert_eq!(lights.view.remove, [5]);
        assert_eq!(lights.view.keep[0].reason, "Also in Essentials");
        assert!(lights.reassign.is_empty());
    }

    #[test]
    fn older_installs_are_protected_by_their_session() {
        // Before collection_mods existed only the session shows that Lights
        // reused Light.
        let mut f = fixture();
        f.used.clear();
        f.sessions.push(session("lights", "Lights", true, 30, vec![Some(2), Some(5)]));
        let list = f.run();
        assert_eq!(list[0].view.remove, [1, 4]);
        assert_eq!(list[0].view.keep.iter().map(|k| k.mod_id).collect::<Vec<_>>(), [2]);
        assert_eq!(list[0].reassign[0].1.slug.as_deref(), Some("lights"));
    }

    #[test]
    fn records_without_a_slug_group_by_name_and_local_files_have_no_updates() {
        let mut f = fixture();
        f.owned = vec![(1, member(None, "a collection", 0)), (4, member(Some("local-abc"), "Folder Pick", 1))];
        f.owned[0].1.revision = None;
        f.used.clear();
        f.sessions.clear();
        f.latest.insert("local-abc".into(), 9);
        let list = f.run();
        let keys: Vec<_> = list.iter().map(|c| (c.view.key.as_str(), c.view.on_nexus, c.view.update_available)).collect();
        assert_eq!(keys, [("name:a collection", false, false), ("local-abc", false, false)]);
        assert_eq!(list[0].view.revision, None);
        assert_eq!(list[1].view.latest_revision, None);
    }

    #[test]
    fn an_update_in_progress_is_not_offered_again() {
        let mut f = fixture();
        f.sessions.push(SessionRecord { running: true, ..session("essentials", "Essentials", false, 40, vec![]) });
        let list = f.run();
        let essentials = &list[0].view;
        assert!(essentials.installing && !essentials.update_available);
        assert_eq!(essentials.latest_revision, Some(3));
        assert!(!list[1].view.installing);
    }

    #[test]
    fn a_first_install_shows_no_card_until_it_finishes() {
        // Lights' first install is still running: only its own records exist.
        let mut f = fixture();
        f.used.retain(|(_, m)| m.slug.as_deref() != Some("lights"));
        f.sessions.push(SessionRecord { running: true, ..session("lights", "Lights", false, 40, vec![Some(5)]) });
        let list = f.run();
        assert_eq!(list.iter().map(|c| c.view.name.as_str()).collect::<Vec<_>>(), ["Essentials"]);

        f.sessions.last_mut().unwrap().running = false;
        assert_eq!(f.run().len(), 2);
    }

    #[test]
    fn removed_mods_drop_out_and_empty_collections_are_not_listed() {
        let mut f = fixture();
        f.mods.retain(|m| m.id != 5);
        let list = f.run();
        assert_eq!(list[1].view.mod_ids, [2]);
        f.mods.retain(|m| m.id != 2);
        let list = f.run();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].view.name, "Essentials");
        assert_eq!(list[0].view.missing, Some(2));
    }
}
