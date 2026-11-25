//! RED4 `.archive` file tables and Cyberpunk 2077 archive load order.
//!
//! Archive layout, from WolvenKit's reader and writer at tag 8.6
//! (`WolvenKit.RED4.Archive/IO/ArchiveReader.cs`, `ArchiveWriter.cs`):
//! a 40-byte header (`RDAR`, version, index position, index size, debug
//! position, debug size, file size), then a `u32` custom-data length, then
//! the index at `IndexPosition`. The index preamble is 28 bytes
//! (file-table offset, file-table size, CRC64, file count, segment count,
//! dependency count). Each file record is 56 bytes and starts with the
//! resource's NameHash64. Paths are not stored in the table.
//! <https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-creators-theory/files-and-what-they-do/file-formats>
//!
//! Load order follows the game and current Vortex: the first archive that
//! carries a hash wins, default order is ASCII of the file name, and
//! `modlist.txt` is omitted when that order needs no file.
//! <https://wiki.redmodding.org/cyberpunk-2077-modding/for-mod-users/users-modding-cyberpunk-2077/load-order>
//! <https://github.com/E1337Kat/cyberpunk2077_ext_redux/blob/main/src/load_order.archive.ts>

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor, Read, Seek, SeekFrom};
use std::path::Path;

const HEADER_LEN: usize = 40;
const INDEX_PREAMBLE: usize = 28;
const ENTRY_LEN: usize = 56;
const MAX_FILES: u32 = 1_000_000;
const MAX_VERSION: u32 = 12;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("not a RED archive")]
    Invalid,
    #[error("archive index is truncated or inconsistent")]
    Truncated,
    #[error("could not read archive")]
    Io(#[from] std::io::Error),
}

/// NameHash64 values in file-table order. Duplicate hashes are kept.
pub fn read_hashes(bytes: &[u8]) -> Result<Vec<u64>, ArchiveError> {
    read_index(Cursor::new(bytes), bytes.len() as u64, MAX_FILES as usize)
}

fn read_index(mut reader: impl Read + Seek, len: u64, limit: usize) -> Result<Vec<u64>, ArchiveError> {
    let mut header = [0; HEADER_LEN + 4];
    read_exact(&mut reader, &mut header)?;
    if &header[..4] != b"RDAR" {
        return Err(ArchiveError::Invalid);
    }
    let version = read_u32(&header, 4)?;
    if version == 0 || version > MAX_VERSION {
        return Err(ArchiveError::Invalid);
    }
    let index_pos = read_u64(&header, 8)?;
    let index_size = u64::from(read_u32(&header, 16)?);
    let Some(index_end) = index_pos.checked_add(index_size) else {
        return Err(ArchiveError::Truncated);
    };
    let data_start = header.len() as u64 + u64::from(read_u32(&header, HEADER_LEN)?);
    if index_pos < data_start || index_size < INDEX_PREAMBLE as u64 || index_end > len {
        return Err(ArchiveError::Truncated);
    }
    reader.seek(SeekFrom::Start(index_pos))?;
    let mut preamble = [0; INDEX_PREAMBLE];
    read_exact(&mut reader, &mut preamble)?;
    let file_count = read_u32(&preamble, 16)?;
    if file_count > MAX_FILES || file_count as usize > limit {
        return Err(ArchiveError::Truncated);
    }
    let table = INDEX_PREAMBLE + (file_count as usize) * ENTRY_LEN;
    if table as u64 > index_size {
        return Err(ArchiveError::Truncated);
    }
    let mut hashes = Vec::with_capacity(file_count as usize);
    let mut entry = [0; ENTRY_LEN];
    for _ in 0..file_count {
        read_exact(&mut reader, &mut entry)?;
        hashes.push(read_u64(&entry, 0)?);
    }
    Ok(hashes)
}

pub fn read_archive(path: &Path) -> Result<Vec<u64>, ArchiveError> {
    read_archive_limited(path, MAX_FILES as usize)
}

pub fn read_archive_limited(path: &Path, limit: usize) -> Result<Vec<u64>, ArchiveError> {
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    read_index(std::io::BufReader::new(file), len, limit)
}

fn read_exact(reader: &mut impl Read, bytes: &mut [u8]) -> Result<(), ArchiveError> {
    reader.read_exact(bytes).map_err(|error| match error.kind() {
        std::io::ErrorKind::UnexpectedEof => ArchiveError::Truncated,
        _ => ArchiveError::Io(error),
    })
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, ArchiveError> {
    let end = at.checked_add(4).ok_or(ArchiveError::Truncated)?;
    let slice = bytes.get(at..end).ok_or(ArchiveError::Truncated)?;
    let array: [u8; 4] = slice.try_into().map_err(|_| ArchiveError::Truncated)?;
    Ok(u32::from_le_bytes(array))
}

fn read_u64(bytes: &[u8], at: usize) -> Result<u64, ArchiveError> {
    let end = at.checked_add(8).ok_or(ArchiveError::Truncated)?;
    let slice = bytes.get(at..end).ok_or(ArchiveError::Truncated)?;
    let array: [u8; 8] = slice.try_into().map_err(|_| ArchiveError::Truncated)?;
    Ok(u64::from_le_bytes(array))
}

/// Where Vortex inserts an archive that the saved list does not name.
///
/// Among names already in the list, insert after the greatest one that sorts
/// before `name`. Otherwise insert at the lexicographic minimum (or at 0 when
/// the list is empty). Comparisons are byte order, which matches ASCII.
pub fn slot_for(order: &[impl AsRef<str>], name: &str) -> usize {
    let mut predecessor: Option<&str> = None;
    for entry in order {
        let entry = entry.as_ref();
        if entry < name && predecessor.is_none_or(|latest| entry > latest) {
            predecessor = Some(entry);
        }
    }
    if let Some(predecessor) = predecessor {
        return order
            .iter()
            .position(|entry| entry.as_ref() == predecessor)
            .map_or(order.len(), |index| index + 1);
    }
    if order.is_empty() {
        return 0;
    }
    let mut index = 0;
    let mut successor = order[0].as_ref();
    for (candidate, entry) in order.iter().enumerate().skip(1) {
        if entry.as_ref() < successor {
            successor = entry.as_ref();
            index = candidate;
        }
    }
    index
}

/// Merge a saved or on-disk list with the archives that are present.
///
/// `explicit == None` is the game's default: ASCII of `present`. Saved names
/// that are still present keep their order and on-disk spelling. Missing
/// present names are inserted with [`slot_for`], in ASCII order.
pub fn resolve_order(explicit: Option<&[String]>, present: &[String]) -> Vec<String> {
    let Some(explicit) = explicit else {
        let mut names = present.to_vec();
        names.sort();
        return names;
    };
    let on_disk: HashMap<String, String> = present
        .iter()
        .map(|name| (name.to_lowercase(), name.clone()))
        .collect();
    let mut seen = HashSet::new();
    let mut listed = Vec::new();
    for name in explicit {
        let Some(disk) = on_disk.get(&name.to_lowercase()) else {
            continue;
        };
        if seen.insert(disk.to_lowercase()) {
            listed.push(disk.clone());
        }
    }
    let mut unlisted: Vec<String> = present
        .iter()
        .filter(|name| !seen.contains(&name.to_lowercase()))
        .cloned()
        .collect();
    unlisted.sort();
    if listed.is_empty() {
        return unlisted;
    }
    let positions: BTreeMap<_, _> = listed.iter().enumerate().map(|(index, name)| (name, index)).collect();
    let first = positions.first_key_value().map(|(_, index)| *index).unwrap_or(0);
    let mut insertions = vec![Vec::new(); listed.len() + 1];
    for name in unlisted {
        let index = positions.range::<String, _>(..&name).next_back().map_or(first, |(_, index)| index + 1);
        insertions[index].push(name);
    }
    let mut order = Vec::with_capacity(present.len());
    let mut insertions = insertions.into_iter();
    for name in listed {
        order.extend(insertions.next().into_iter().flatten());
        order.push(name);
    }
    order.extend(insertions.flatten());
    order
}

/// True when `names` is already the order the game uses with no modlist.
pub fn is_default_order(names: &[String]) -> bool {
    names.windows(2).all(|pair| pair[0] <= pair[1])
}

/// `modlist.txt` body, or `None` when the default ASCII order needs no file.
///
/// Vortex joins names with `\r\n` and writes no trailing newline.
pub fn modlist_text(names: &[String]) -> Option<String> {
    if is_default_order(names) {
        None
    } else {
        Some(names.join("\r\n"))
    }
}

pub fn parse_modlist(text: &str) -> Vec<String> {
    text.trim_start_matches('\u{feff}').lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub name: String,
    pub owner: String,
    pub hashes: Vec<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverrideOf {
    pub owner: String,
    pub count: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModOverride {
    pub winner: String,
    pub loser: String,
    pub count: u64,
}

/// For each archive, later owners it beats, one unique hash counted once.
///
/// The first archive that contains a hash wins it. A later archive of the
/// same owner does not take the hash from the earlier one, and it does not
/// win that hash against archives after it.
pub fn archive_overrides(entries: &[ArchiveEntry]) -> Vec<Vec<OverrideOf>> {
    let mut first: HashMap<u64, usize> = HashMap::new();
    let mut hits: Vec<HashMap<String, HashSet<u64>>> = vec![HashMap::new(); entries.len()];
    for (index, entry) in entries.iter().enumerate() {
        let mut unique = HashSet::new();
        for hash in &entry.hashes {
            if !unique.insert(*hash) {
                continue;
            }
            if let Some(&winner) = first.get(hash) {
                hits[winner].entry(entry.owner.clone()).or_default().insert(*hash);
            } else {
                first.insert(*hash, index);
            }
        }
    }
    hits.into_iter()
        .map(|owners| {
            let mut rows: Vec<OverrideOf> = owners
                .into_iter()
                .map(|(owner, hashes)| OverrideOf {
                    count: hashes.len() as u64,
                    owner,
                })
                .collect();
            rows.sort_by(|left, right| left.owner.cmp(&right.owner));
            rows
        })
        .collect()
}

/// One row per ordered pair of different owners, unique hashes summed.
pub fn mod_overrides(entries: &[ArchiveEntry]) -> Vec<ModOverride> {
    let mut first: HashMap<u64, usize> = HashMap::new();
    let mut pairs: BTreeMap<(String, String), HashSet<u64>> = BTreeMap::new();
    for (index, entry) in entries.iter().enumerate() {
        let mut unique = HashSet::new();
        for hash in &entry.hashes {
            if !unique.insert(*hash) {
                continue;
            }
            if let Some(&winner) = first.get(hash) {
                let winner_owner = &entries[winner].owner;
                if winner_owner != &entry.owner {
                    pairs
                        .entry((winner_owner.clone(), entry.owner.clone()))
                        .or_default()
                        .insert(*hash);
                }
            } else {
                first.insert(*hash, index);
            }
        }
    }
    pairs
        .into_iter()
        .map(|((winner, loser), hashes)| ModOverride {
            winner,
            loser,
            count: hashes.len() as u64,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn archive(hashes: &[u64], version: u32, custom: &[u8]) -> Vec<u8> {
        let index_pos = HEADER_LEN + 4 + custom.len();
        let mut index = Vec::new();
        index.extend_from_slice(&8u32.to_le_bytes());
        index.extend_from_slice(&((hashes.len() as u32) * ENTRY_LEN as u32).to_le_bytes());
        index.extend_from_slice(&0u64.to_le_bytes());
        index.extend_from_slice(&(hashes.len() as u32).to_le_bytes());
        index.extend_from_slice(&0u32.to_le_bytes());
        index.extend_from_slice(&0u32.to_le_bytes());
        for hash in hashes {
            index.extend_from_slice(&hash.to_le_bytes());
            index.extend_from_slice(&[0; 48]);
        }
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"RDAR");
        bytes.extend_from_slice(&version.to_le_bytes());
        bytes.extend_from_slice(&(index_pos as u64).to_le_bytes());
        bytes.extend_from_slice(&(index.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&(custom.len() as u32).to_le_bytes());
        bytes.extend_from_slice(custom);
        bytes.extend_from_slice(&index);
        bytes
    }

    #[test]
    fn reads_hashes_past_custom_data_and_rejects_bad_files() {
        assert_eq!(read_hashes(&archive(&[1, 100], 12, &[])).unwrap(), [1, 100]);
        assert_eq!(read_hashes(&archive(&[7], 1, b"TEST")).unwrap(), [7]);
        assert!(matches!(read_hashes(b"RDAR archive"), Err(ArchiveError::Invalid) | Err(ArchiveError::Truncated)));
        let mut wrong = archive(&[1], 12, &[]);
        wrong[0] = b'X';
        assert!(matches!(read_hashes(&wrong), Err(ArchiveError::Invalid)));
        assert!(matches!(read_hashes(&archive(&[1], 0, &[])), Err(ArchiveError::Invalid)));
        assert!(matches!(read_hashes(&archive(&[1], 13, &[])), Err(ArchiveError::Invalid)));

        let mut short = archive(&[1, 2], 12, &[]);
        let declared = u32::from_le_bytes(short[16..20].try_into().unwrap());
        short.truncate(short.len() - ENTRY_LEN);
        short[16..20].copy_from_slice(&(declared - ENTRY_LEN as u32).to_le_bytes());
        assert!(matches!(read_hashes(&short), Err(ArchiveError::Truncated)));
    }

    #[test]
    fn inserts_unlisted_archives_the_way_vortex_does() {
        assert_eq!(slot_for(&["z", "a"], "b"), 2);
        assert_eq!(slot_for(&["z", "a"], "A"), 1);
        let present = vec!["Alpha.archive".into(), "Middle.archive".into(), "Zebra.archive".into()];
        assert_eq!(
            resolve_order(Some(&["Zebra.archive".into(), "Alpha.archive".into()]), &present),
            ["Zebra.archive", "Alpha.archive", "Middle.archive"]
        );
        // Alpha sorts before the only listed name, so it is inserted in front
        // and the result is the default order again.
        assert_eq!(
            resolve_order(Some(&["zebra.archive".into()]), &["Zebra.archive".into(), "Alpha.archive".into()]),
            ["Alpha.archive", "Zebra.archive"]
        );
        assert_eq!(resolve_order(None, &present), present);
        assert!(modlist_text(&present).is_none());
        assert_eq!(
            modlist_text(&["Zebra.archive".into(), "Alpha.archive".into()]).unwrap(),
            "Zebra.archive\r\nAlpha.archive"
        );
        assert_eq!(
            parse_modlist("Zebra.archive\r\n\r\nAlpha.archive\n"),
            ["Zebra.archive", "Alpha.archive"]
        );
    }

    #[test]
    fn first_archive_wins_each_hash_once() {
        let entries = vec![
            ArchiveEntry { name: "a1".into(), owner: "Alpha".into(), hashes: vec![1, 2, 1] },
            ArchiveEntry { name: "b".into(), owner: "Beta".into(), hashes: vec![1] },
            ArchiveEntry { name: "a2".into(), owner: "Alpha".into(), hashes: vec![2, 3] },
            ArchiveEntry { name: "c".into(), owner: "Gamma".into(), hashes: vec![2, 3] },
        ];
        let rows = archive_overrides(&entries);
        assert_eq!(
            rows[0],
            [
                OverrideOf { owner: "Alpha".into(), count: 1 },
                OverrideOf { owner: "Beta".into(), count: 1 },
                OverrideOf { owner: "Gamma".into(), count: 1 },
            ]
        );
        assert!(rows[1].is_empty());
        assert_eq!(rows[2], [OverrideOf { owner: "Gamma".into(), count: 1 }]);
        assert_eq!(
            mod_overrides(&entries),
            [
                ModOverride { winner: "Alpha".into(), loser: "Beta".into(), count: 1 },
                ModOverride { winner: "Alpha".into(), loser: "Gamma".into(), count: 2 },
            ]
        );
    }
}
