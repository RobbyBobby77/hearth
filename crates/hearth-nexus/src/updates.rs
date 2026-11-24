use crate::FileInfo;
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug)]
pub enum UpdatePeriod {
    Day,
    Week,
    Month,
}

impl UpdatePeriod {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Day => "1d",
            Self::Week => "1w",
            Self::Month => "1m",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct RecentUpdate {
    pub mod_id: u64,
    pub latest_file_update: Option<u64>,
    pub latest_mod_activity: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub struct FileUpdate {
    pub old_file_id: u64,
    pub new_file_id: u64,
    pub uploaded_timestamp: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
pub struct ModFiles {
    #[serde(default)]
    pub files: Vec<FileInfo>,
    #[serde(default)]
    pub file_updates: Vec<FileUpdate>,
}

impl ModFiles {
    /// Follows author-provided links, even through archived or removed entries.
    pub fn successor(&self, installed_id: u64) -> Option<&FileInfo> {
        let files: HashMap<_, _> = self.files.iter().map(|file| (file.file_id, file)).collect();
        let mut links: HashMap<_, Vec<_>> = HashMap::new();
        for update in &self.file_updates {
            links.entry(update.old_file_id).or_default().push(update);
        }
        let mut visited = HashSet::from([installed_id]);
        let mut pending = vec![installed_id];
        let mut newest = None;
        while let Some(id) = pending.pop() {
            for update in links.get(&id).into_iter().flatten() {
                let next = update.new_file_id;
                if visited.insert(next) {
                    pending.push(next);
                }
                if next != 0
                    && next != installed_id
                    && let Some(&file) = files.get(&next)
                    && !unavailable(file)
                {
                    let key = (file.uploaded_timestamp.or(update.uploaded_timestamp), next);
                    if newest.as_ref().is_none_or(|(current, _)| key > *current) {
                        newest = Some((key, file));
                    }
                }
            }
        }
        if let Some((_, file)) = newest {
            return Some(file);
        }

        let installed = files.get(&installed_id)?;
        let uploaded = installed.uploaded_timestamp?;
        self.files
            .iter()
            .filter(|file| {
                file.file_id != 0
                    && file.file_id != installed_id
                    && is_main(file)
                    && !unavailable(file)
                    && file.uploaded_timestamp.is_some_and(|time| time > uploaded)
                    && (same_name(file, installed) || is_main(installed))
            })
            .max_by_key(|file| {
                (
                    same_name(file, installed),
                    file.uploaded_timestamp,
                    file.file_id,
                )
            })
    }
}

fn same_name(file: &FileInfo, installed: &FileInfo) -> bool {
    !file.name.trim().is_empty() && file.name.trim().eq_ignore_ascii_case(installed.name.trim())
}

fn is_main(file: &FileInfo) -> bool {
    file.category_id == Some(1) || category_is(file, "MAIN")
}

fn unavailable(file: &FileInfo) -> bool {
    matches!(file.category_id, Some(4 | 6 | 7))
        || ["OLD_VERSION", "DELETED", "ARCHIVED"]
            .iter()
            .any(|name| category_is(file, name))
}

fn category_is(file: &FileInfo, category: &str) -> bool {
    file.category_name
        .as_deref()
        .is_some_and(|name| name.eq_ignore_ascii_case(category))
}
