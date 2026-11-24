use std::collections::HashMap;

use globset::{GlobBuilder, GlobMatcher};
use semver::{Comparator, Op, Version, VersionReq};
use serde::{Deserialize, Serialize};

use crate::{CollectionMod, Manifest, ModReference, SourceKind};

/// Identifies an entry across optional selection and plan rebuilds for a manifest.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ModKey(pub String);

impl Manifest {
    /// Returns one key per mod in manifest order, including unselected optional mods.
    pub fn mod_keys(&self) -> Vec<ModKey> {
        let identities: Vec<_> = self.mods.iter().map(key_candidates).collect();
        let mut counts = HashMap::new();
        for candidate in identities.iter().flatten() {
            *counts.entry(candidate.as_str()).or_insert(0_usize) += 1;
        }

        let mut allocated = HashMap::new();
        identities
            .iter()
            .map(|candidates| {
                if let Some(unique) = candidates.iter().find(|key| counts[key.as_str()] == 1) {
                    return ModKey(unique.clone());
                }
                let base = &candidates[0];
                let ordinal = allocated.entry(base).or_insert(0_usize);
                loop {
                    *ordinal += 1;
                    let key = format!("{base}#{}", *ordinal);
                    if !counts.contains_key(key.as_str()) {
                        break ModKey(key);
                    }
                }
            })
            .collect()
    }

    /// Resolves a portable Vortex reference to a member, including optional entries.
    pub fn resolve_reference(&self, reference: &ModReference) -> Option<ModKey> {
        let index = resolve(self, reference)?;
        self.mod_keys().into_iter().nth(index)
    }
}

fn key_candidates(entry: &CollectionMod) -> Vec<String> {
    let source = &entry.source;
    let mut candidates = Vec::new();
    if let Some(name) = present(source.logical_filename.as_deref()) {
        candidates.push(format!("logical:{name}"));
    }
    if let Some(file) = source.file_id.filter(|id| *id != 0) {
        candidates.push(format!("file:{file}"));
    }
    if let Some(hash) = present(source.md5.as_deref()) {
        candidates.push(format!("md5:{}", hash.to_ascii_lowercase()));
    }
    if let Some(tag) = present(source.tag.as_deref()) {
        candidates.push(format!("tag:{tag}"));
    }
    if let Some(expression) = present(source.file_expression.as_deref()) {
        candidates.push(format!("archive:{expression}"));
    }
    candidates.push(format!("name:{}", entry.name));
    if !entry.version.is_empty() {
        candidates.push(format!(
            "release:{}:{}:{}",
            entry.name.len(),
            entry.name,
            entry.version
        ));
    }
    candidates
}

pub(crate) fn present(value: Option<&str>) -> Option<&str> {
    value.filter(|value| !value.trim().is_empty())
}

pub(crate) fn domain<'a>(manifest: &'a Manifest, entry: &'a CollectionMod) -> &'a str {
    present(Some(&entry.domain_name)).unwrap_or(&manifest.info.domain_name)
}

pub(crate) fn resolve(manifest: &Manifest, reference: &ModReference) -> Option<usize> {
    let version = ReferenceVersion::new(reference.version_match.as_deref());
    let fuzzy = matches!(version, ReferenceVersion::Any | ReferenceVersion::Ranges(_))
        || reference
            .version_match
            .as_deref()
            .is_some_and(|version| version.ends_with("+prefer"));
    // Collection exports use a hash as a preference when the rule can match other versions.
    let hash = present(reference.file_md5.as_deref());
    let logical_name = present(reference.logical_file_name.as_deref());
    let expression = present(reference.file_expression.as_deref());
    let hash_hint = if fuzzy && (logical_name.is_some() || expression.is_some()) {
        present(reference.md5_hint.as_deref()).or(hash)
    } else {
        present(reference.md5_hint.as_deref())
    };
    if let Some(index) = hash_hint.and_then(|hint| {
        manifest
            .mods
            .iter()
            .position(|entry| equal_hash(entry.source.md5.as_deref(), hint))
    }) {
        return Some(index);
    }
    if let Some(index) = present(reference.tag.as_deref()).and_then(|tag| {
        manifest
            .mods
            .iter()
            .position(|entry| entry.source.tag.as_deref() == Some(tag))
    }) {
        return Some(index);
    }

    // Older exports retained the versioned archive name alongside fuzzy logical names.
    let expression = expression
        .filter(|_| !fuzzy || logical_name.is_none())
        .map(FileExpression::new);
    manifest.mods.iter().position(|entry| {
        let source = &entry.source;
        let same_hash = hash.is_some_and(|hash| equal_hash(source.md5.as_deref(), hash));
        if !fuzzy && hash.is_some() && !same_hash {
            return false;
        }

        if let Some(repo) = &reference.repo {
            if repo.repository != "nexus"
                || source.kind != SourceKind::Nexus
                || !matches_domain(repo.game_id.as_deref(), domain(manifest, entry))
                || repo
                    .mod_id
                    .as_deref()
                    .is_some_and(|id| !matches_id(id, source.mod_id))
            {
                return false;
            }
            if !fuzzy || repo.mod_id.is_none() {
                return repo
                    .file_id
                    .as_deref()
                    .is_some_and(|id| matches_id(id, source.file_id));
            }
        } else if same_hash {
            return true;
        }

        if let Some(expression) = &expression {
            if !expression.matches(entry, logical_name) {
                return false;
            }
        } else if let Some(name) = logical_name {
            if source.logical_filename.as_deref() != Some(name) {
                return false;
            }
        } else if reference.repo.is_none() {
            // Vortex-local IDs and descriptions cannot identify a collection member.
            return false;
        }

        matches_domain(reference.game_id.as_deref(), domain(manifest, entry))
            && (reference.version_match.as_deref() == Some(entry.version.as_str())
                || version.matches(&entry.version))
    })
}

fn equal_hash(candidate: Option<&str>, hash: &str) -> bool {
    candidate.is_some_and(|candidate| candidate.eq_ignore_ascii_case(hash))
}

fn matches_id(reference: &str, id: Option<u64>) -> bool {
    reference
        .parse::<u64>()
        .is_ok_and(|reference| Some(reference) == id)
}

fn matches_domain(reference: Option<&str>, domain: &str) -> bool {
    fn normalize(domain: &str) -> &str {
        if domain.eq_ignore_ascii_case("skyrimse") {
            "skyrimspecialedition"
        } else {
            domain
        }
    }
    domain.is_empty()
        || present(reference)
            .is_none_or(|reference| normalize(reference).eq_ignore_ascii_case(normalize(domain)))
}

struct FileExpression<'a> {
    pattern: &'a str,
    matcher: Option<GlobMatcher>,
}

impl<'a> FileExpression<'a> {
    fn new(pattern: &'a str) -> Self {
        let matcher = GlobBuilder::new(pattern)
            .literal_separator(true)
            .backslash_escape(true)
            .build()
            .ok()
            .map(|glob| glob.compile_matcher());
        Self { pattern, matcher }
    }

    fn matches(&self, entry: &CollectionMod, logical_name: Option<&str>) -> bool {
        if let Some(archive) = present(entry.source.file_expression.as_deref()) {
            if self.matches_name(archive) {
                return true;
            }
            return archive_stem(archive).is_some_and(|stem| self.matches_name(stem));
        }
        let from_url = if entry.source.kind == SourceKind::Direct {
            entry.source.url.as_deref().and_then(archive_stem)
        } else {
            None
        };
        if let Some(stem) = from_url {
            return self.matches_name(stem);
        }
        // A manifest may have only the logical filename even when the rule also
        // carries an expression for the original archive.
        logical_name.is_some_and(|name| entry.source.logical_filename.as_deref() == Some(name))
            || self.matches_name(&entry.name)
    }

    fn matches_name(&self, name: &str) -> bool {
        self.pattern == name
            || self
                .matcher
                .as_ref()
                .is_some_and(|glob| glob.is_match(name))
    }
}

fn archive_stem(filename: &str) -> Option<&str> {
    let filename = filename
        .split(['?', '#'])
        .next()?
        .rsplit(['/', '\\'])
        .next()?;
    let (stem, extension) = filename.rsplit_once('.')?;
    if !["zip", "7z", "rar"]
        .iter()
        .any(|ext| extension.eq_ignore_ascii_case(ext))
    {
        return None;
    }
    if let Some((stem, _)) = stem.rsplit_once('.').filter(|(_, suffix)| digits(suffix)) {
        return Some(stem);
    }
    if let Some((stem, _)) = stem
        .rsplit_once(" (")
        .filter(|(_, suffix)| suffix.strip_suffix(')').is_some_and(digits))
    {
        return Some(stem);
    }
    Some(stem)
}

enum ReferenceVersion<'a> {
    Unspecified,
    Any,
    Exact(&'a str),
    Ranges(Vec<VersionReq>),
}

impl<'a> ReferenceVersion<'a> {
    fn new(requested: Option<&'a str>) -> Self {
        let Some(requested) = present(requested).map(str::trim) else {
            return Self::Unspecified;
        };
        if requested == "*" {
            return Self::Any;
        }
        let range = requested.strip_suffix("+prefer").unwrap_or(requested);
        if parse_version(range).is_some() {
            return Self::Exact(range);
        }
        let ranges = range
            .split("||")
            .filter_map(parse_range)
            .collect::<Vec<_>>();
        if ranges.is_empty() {
            Self::Exact(range)
        } else {
            Self::Ranges(ranges)
        }
    }

    fn matches(&self, version: &str) -> bool {
        if version.trim().is_empty() {
            return true;
        }
        match self {
            Self::Unspecified | Self::Any => true,
            Self::Exact(requested) => same_version(version, requested),
            Self::Ranges(ranges) => parse_version(version)
                .is_some_and(|version| ranges.iter().any(|range| matches_range(range, &version))),
        }
    }
}

pub(crate) fn same_version(left: &str, right: &str) -> bool {
    left.trim() == right.trim()
        || parse_version(left)
            .zip(parse_version(right))
            .is_some_and(|(left, right)| left == right)
}

fn parse_version(value: &str) -> Option<Version> {
    let value = value.trim().trim_start_matches(['v', 'V']);
    if let Ok(version) = Version::parse(value) {
        return Some(version);
    }
    let mut segments = value.splitn(3, '.');
    let major = segments.next()?.parse::<u64>().ok()?;
    let minor = segments.next().unwrap_or("0").parse::<u64>().ok()?;
    let tail = segments.next().unwrap_or("0");
    let suffix_start = tail
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(tail.len());
    let patch = tail[..suffix_start].parse::<u64>().ok()?;
    let suffix = tail[suffix_start..]
        .trim()
        .trim_start_matches(['.', '-', '+']);
    if suffix.is_empty() {
        Some(Version::new(major, minor, patch))
    } else {
        Version::parse(&format!("{major}.{minor}.{patch}-{suffix}")).ok()
    }
}

fn digits(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit())
}

fn parse_range(range: &str) -> Option<VersionReq> {
    let mut comparators = Vec::new();
    let mut tokens = range
        .split(|ch: char| ch.is_whitespace() || ch == ',')
        .filter(|token| !token.is_empty())
        .peekable();
    while let Some(token) = tokens.next() {
        if tokens.next_if_eq(&"-").is_some() {
            comparators.push(parse_comparator(">=", token)?);
            comparators.push(parse_comparator("<=", tokens.next()?)?);
            continue;
        }
        let split = token
            .find(|ch| !matches!(ch, '<' | '>' | '=' | '~' | '^'))
            .unwrap_or(token.len());
        let (op, mut value) = token.split_at(split);
        if value.is_empty() {
            value = tokens.next()?;
        }
        // npm treats a bare comparator as equality (including partial versions).
        if matches!(value, "*" | "x" | "X") && matches!(op, "" | "=") {
            continue;
        }
        comparators.push(parse_comparator(
            if op.is_empty() { "=" } else { op },
            value,
        )?);
    }
    (!range.trim().is_empty()).then_some(VersionReq { comparators })
}

fn parse_comparator(op: &str, value: &str) -> Option<Comparator> {
    let value = value.trim_start_matches(['v', 'V']);
    format!("{op}{value}").parse().ok()
}

fn matches_range(range: &VersionReq, version: &Version) -> bool {
    if version.pre.is_empty() {
        return range.matches(version);
    }
    // Vortex enables includePrerelease. Add a comparator satisfied by this version
    // to opt into semver's prerelease matching without relaxing the authored bounds.
    let mut range = range.clone();
    range.comparators.push(Comparator {
        op: Op::GreaterEq,
        major: version.major,
        minor: Some(version.minor),
        patch: Some(version.patch),
        pre: version.pre.clone(),
    });
    range.matches(version)
}
