//! Nexus Mods collections over the v2 GraphQL API.
//!
//! Field names follow `Nexus-Mods/node-nexus-api` `src/types.ts` and the
//! revision selection in Vortex's `graphQueries.ts`. `modFiles.optional` is
//! `ICollectionRevisionMod.optional` (a bool). `file.size` is `IModFile.size`;
//! that comment does not state a unit, while REST v1 `IFileInfo.size` is
//! kilobytes. Vortex's `transformGraphQLFileToIFileInfo` treats a missing
//! `sizeInBytes` as bytes. `sizeInBytes` itself is documented as bytes and
//! typed as a string. `IRevision.fileSize` has no unit. `IMod.fileSize` is a
//! different field and is documented as kilobytes.
//!
//! Search sends no `sort`. The node client builds
//! `{ endorsements: { direction: "DESC" } }` while the variable type is
//! `[CollectionsSearchSort!]`, and that object-versus-list encoding is not
//! confirmed.

use crate::error::{NexusError, join_graphql};
use crate::types::de;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const REVISION_SELECTION: &str = r#"
    id
    revisionNumber
    adultContent
    fileSize
    downloadLink
    status
    gameVersions {
      reference
    }
    collection {
      id
      slug
      name
      summary
      tileImage {
        url
      }
      user {
        name
        memberId
      }
      game {
        domainName
      }
    }
    modFiles {
      fileId
      optional
      file {
        fileId
        modId
        name
        version
        size
        sizeInBytes
        uri
        mod {
          name
          author
          version
          pictureUrl
          summary
        }
        game {
          domainName
        }
      }
    }
"#;

const SEARCH_QUERY: &str = r#"query collectionsV2($count: Int, $offset: Int, $filter: CollectionsSearchFilter) {
  collectionsV2(count: $count, offset: $offset, filter: $filter) {
    totalCount
    nodes {
      slug
      name
      summary
      endorsements
      totalDownloads
      tileImage {
        url
      }
      user {
        name
      }
      latestPublishedRevision {
        revisionNumber
        adultContent
      }
    }
  }
}"#;

/// A collection identified by a site url, an `nxm://` link, or a bare slug.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionRef {
    /// Game domain from the url, lowercased. `None` for a bare slug.
    pub domain: Option<String>,
    pub slug: String,
    /// Revision from the url. `None` means latest, including `revisions/latest`.
    pub revision: Option<u64>,
}

/// One collection revision from GraphQL `collectionRevision`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionRevision {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub id: u64,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub revision_number: Option<u64>,
    /// `IRevision.adultContent`. The TypeScript type says `string`; responses
    /// also use a bool. Both are accepted.
    #[serde(default, deserialize_with = "de::adult_flag")]
    pub adult_content: bool,
    /// `IRevision.fileSize`. `types.ts` does not state the unit.
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub file_size: Option<u64>,
    /// Relative path. Pass it to [`crate::NexusClient::collection_download_links`].
    #[serde(default)]
    pub download_link: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "de::null_default")]
    pub game_versions: Vec<CollectionGameVersion>,
    #[serde(default, deserialize_with = "de::null_default")]
    pub collection: CollectionInfo,
    #[serde(default, deserialize_with = "de::null_default")]
    pub mod_files: Vec<CollectionModFile>,
}

/// Collection page fields nested under a revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionInfo {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub id: u64,
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub slug: String,
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub tile_image: Option<CollectionImage>,
    #[serde(default)]
    pub user: Option<CollectionUser>,
    #[serde(default)]
    pub game: Option<CollectionGame>,
}

/// `tileImage` on a collection. The query asks for `url`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CollectionImage {
    #[serde(default)]
    pub url: Option<String>,
}

/// `user` on a collection. `memberId` is `IGraphUser.memberId`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionUser {
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub member_id: Option<u64>,
}

/// `game.domainName` on a collection or a mod file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionGame {
    #[serde(default)]
    pub domain_name: Option<String>,
}

/// One entry of `gameVersions`. The query asks for `reference`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CollectionGameVersion {
    #[serde(default)]
    pub reference: Option<String>,
}

/// One row of `modFiles` (`ICollectionRevisionMod`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionModFile {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub file_id: u64,
    /// `ICollectionRevisionMod.optional`.
    #[serde(default, deserialize_with = "de::bool_lenient")]
    pub optional: bool,
    #[serde(default)]
    pub file: Option<CollectionFile>,
}

/// `modFiles.file` (`IModFile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionFile {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub file_id: u64,
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub mod_id: u64,
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    /// `IModFile.size`. Unit is not documented. Prefer [`Self::size_in_bytes`]
    /// when it is present. Vortex uses this number as bytes when `sizeInBytes`
    /// is missing.
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub size: Option<u64>,
    /// `IModFile.sizeInBytes`, documented as bytes and delivered as a string.
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub size_in_bytes: Option<u64>,
    #[serde(default)]
    pub uri: Option<String>,
    #[serde(default, rename = "mod")]
    pub mod_info: Option<CollectionMod>,
    #[serde(default)]
    pub game: Option<CollectionGame>,
}

/// `modFiles.file.mod`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionMod {
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub picture_url: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

/// Page of collection search hits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionSearch {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub total_count: u64,
    #[serde(default, deserialize_with = "de::null_default")]
    pub nodes: Vec<CollectionSummary>,
}

/// One collection from `collectionsV2`, flattened for a browse list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct CollectionSummary {
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub slug: String,
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub tile_image_url: Option<String>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub endorsements: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub total_downloads: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub latest_revision_number: Option<u64>,
    /// `latestPublishedRevision.adultContent`. The collection type itself has
    /// no adult flag; the revision does.
    #[serde(default, deserialize_with = "de::adult_flag")]
    pub adult: bool,
    #[serde(default)]
    pub author_name: Option<String>,
}

/// Parse a collection link.
///
/// Accepted forms:
/// - `nxm://<domain>/collections/<slug>/revisions/<n>` (`latest` means no revision)
/// - `https://www.nexusmods.com/games/<domain>/collections/<slug>` with optional
///   `/revisions/<n>`, a trailing `/mods`, and a query string. `nexusmods.com`
///   without `www` is accepted too
/// - `https://next.nexusmods.com/<domain>/collections/<slug>` with the same
///   optional revision suffix
/// - a bare slug of 6 or more lowercase letters and digits
pub fn parse_collection_url(input: &str) -> Option<CollectionRef> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    match reqwest::Url::parse(trimmed) {
        Ok(url) => parse_collection_url_parts(&url),
        Err(_) => parse_bare_slug(trimmed),
    }
}

pub(crate) fn revision_query(revision: Option<u64>) -> String {
    if revision.is_some() {
        format!(
            "query collectionRevision($slug: String!, $viewAdultContent: Boolean, $revision: Int!) {{
  collectionRevision(slug: $slug, viewAdultContent: $viewAdultContent, revision: $revision) {{{REVISION_SELECTION}  }}
}}"
        )
    } else {
        format!(
            "query collectionRevision($slug: String!, $viewAdultContent: Boolean) {{
  collectionRevision(slug: $slug, viewAdultContent: $viewAdultContent) {{{REVISION_SELECTION}  }}
}}"
        )
    }
}

pub(crate) fn revision_variables(slug: &str, revision: Option<u64>, view_adult: bool) -> Value {
    let mut variables = serde_json::Map::new();
    variables.insert("slug".to_owned(), json!(slug));
    variables.insert("viewAdultContent".to_owned(), json!(view_adult));
    if let Some(revision) = revision {
        variables.insert("revision".to_owned(), json!(revision));
    }
    Value::Object(variables)
}

pub(crate) fn parse_revision(value: Value) -> Result<CollectionRevision, NexusError> {
    decode(value)
}

pub(crate) fn search_query() -> &'static str {
    SEARCH_QUERY
}

pub(crate) fn search_variables(domain: &str, text: Option<&str>, count: u32, offset: u32) -> Value {
    let mut filter = serde_json::Map::new();
    filter.insert(
        "gameDomain".to_owned(),
        json!([{ "op": "EQUALS", "value": domain }]),
    );
    if let Some(text) = text.map(str::trim).filter(|text| !text.is_empty()) {
        filter.insert(
            "generalSearch".to_owned(),
            json!([{ "op": "WILDCARD", "value": text }]),
        );
    }
    filter.insert("op".to_owned(), json!("AND"));
    json!({
        "count": count,
        "offset": offset,
        "filter": Value::Object(filter),
    })
}

pub(crate) fn parse_search(value: Value) -> Result<CollectionSearch, NexusError> {
    let payload: SearchPayload = decode(value)?;
    Ok(CollectionSearch {
        total_count: payload.total_count,
        nodes: payload
            .nodes
            .into_iter()
            .map(CollectionSummary::from_node)
            .collect(),
    })
}

/// Pull `data[field]` out of a GraphQL JSON body.
///
/// A null field with an `errors` array becomes [`NexusError::Graphql`], or
/// [`NexusError::NotFound`] / [`NexusError::Forbidden`] when the text says so.
/// Data wins when the field is present alongside errors.
pub(crate) fn graphql_data(body: &str, field: &str) -> Result<Value, NexusError> {
    let value: Value =
        serde_json::from_str(body).map_err(|err| NexusError::Decode(err.to_string()))?;
    let (messages, codes) = graphql_problems(&value);
    let pointer = format!("/data/{field}");
    let field_value = value.pointer(&pointer).cloned().unwrap_or(Value::Null);
    if !field_value.is_null() {
        return Ok(field_value);
    }
    if messages.is_empty() && codes.is_empty() {
        return Err(NexusError::NotFound(format!("{field} was null")));
    }
    Err(map_graphql(&messages, &codes))
}

fn decode<T: DeserializeOwned>(value: Value) -> Result<T, NexusError> {
    serde_json::from_value(value).map_err(|err| NexusError::Decode(err.to_string()))
}

fn graphql_problems(value: &Value) -> (Vec<String>, Vec<String>) {
    let Some(errors) = value.get("errors").and_then(Value::as_array) else {
        return (Vec::new(), Vec::new());
    };
    let mut messages = Vec::new();
    let mut codes = Vec::new();
    for err in errors {
        match err {
            Value::String(message) => push_message(&mut messages, message),
            Value::Object(_) => {
                if let Some(message) = err.get("message").and_then(Value::as_str) {
                    push_message(&mut messages, message);
                }
                if let Some(code) = err.pointer("/extensions/code").and_then(Value::as_str) {
                    push_message(&mut codes, code);
                }
            }
            other => push_message(&mut messages, &other.to_string()),
        }
    }
    (messages, codes)
}

fn push_message(out: &mut Vec<String>, message: &str) {
    let trimmed = message.trim();
    if !trimmed.is_empty() {
        out.push(trimmed.to_owned());
    }
}

fn map_graphql(messages: &[String], codes: &[String]) -> NexusError {
    let mut blob = messages.join("\n");
    if !codes.is_empty() {
        if !blob.is_empty() {
            blob.push('\n');
        }
        blob.push_str(&codes.join("\n"));
    }
    let blob = blob.to_ascii_lowercase();
    let detail = if !messages.is_empty() {
        join_graphql(messages)
    } else if !codes.is_empty() {
        join_graphql(codes)
    } else {
        "graphql request failed".to_owned()
    };
    if contains_any(
        &blob,
        &[
            "not found",
            "not_found",
            "does not exist",
            "doesn't exist",
            "could not find",
        ],
    ) {
        return NexusError::NotFound(detail);
    }
    if contains_any(
        &blob,
        &[
            "permission",
            "forbidden",
            "unauthorized",
            "unauthorised",
            "not authorized",
            "not authorised",
            "access denied",
        ],
    ) {
        return NexusError::Forbidden(detail);
    }
    let messages = if !messages.is_empty() {
        messages.to_vec()
    } else if !codes.is_empty() {
        codes.to_vec()
    } else {
        vec!["graphql request failed".to_owned()]
    };
    NexusError::Graphql { messages }
}

fn contains_any(haystack: &str, needles: &[&str]) -> bool {
    needles.iter().any(|needle| haystack.contains(needle))
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SearchPayload {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    total_count: u64,
    #[serde(default, deserialize_with = "de::null_default")]
    nodes: Vec<SearchNode>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct SearchNode {
    #[serde(default, deserialize_with = "de::string_lenient")]
    slug: String,
    #[serde(default, deserialize_with = "de::string_lenient")]
    name: String,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    tile_image: Option<CollectionImage>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    endorsements: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    total_downloads: Option<u64>,
    #[serde(default)]
    latest_published_revision: Option<LatestRevision>,
    #[serde(default)]
    user: Option<CollectionUser>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct LatestRevision {
    #[serde(default, deserialize_with = "de::opt_u64")]
    revision_number: Option<u64>,
    #[serde(default, deserialize_with = "de::adult_flag")]
    adult_content: bool,
}

impl CollectionSummary {
    fn from_node(node: SearchNode) -> Self {
        let latest = node.latest_published_revision;
        Self {
            slug: node.slug,
            name: node.name,
            summary: node.summary.filter(|text| !text.is_empty()),
            tile_image_url: node
                .tile_image
                .and_then(|image| image.url)
                .filter(|url| !url.is_empty()),
            endorsements: node.endorsements,
            total_downloads: node.total_downloads,
            latest_revision_number: latest.as_ref().and_then(|rev| rev.revision_number),
            adult: latest.as_ref().is_some_and(|rev| rev.adult_content),
            author_name: node
                .user
                .map(|user| user.name)
                .filter(|name| !name.is_empty()),
        }
    }
}

fn parse_bare_slug(input: &str) -> Option<CollectionRef> {
    if input.len() >= 6
        && input
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    {
        Some(CollectionRef {
            domain: None,
            slug: input.to_owned(),
            revision: None,
        })
    } else {
        None
    }
}

fn parse_collection_url_parts(url: &reqwest::Url) -> Option<CollectionRef> {
    let segments = path_segments(url);
    match url.scheme() {
        "nxm" => parse_nxm_collection(url, &segments),
        "http" | "https" => parse_web_collection(url, &segments),
        _ => None,
    }
}

fn path_segments(url: &reqwest::Url) -> Vec<String> {
    url.path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect()
}

fn parse_nxm_collection(url: &reqwest::Url, segments: &[String]) -> Option<CollectionRef> {
    let domain = url.host_str().unwrap_or("").to_ascii_lowercase();
    if domain.is_empty()
        || segments.len() < 4
        || !segments[0].eq_ignore_ascii_case("collections")
        || !segments[2].eq_ignore_ascii_case("revisions")
    {
        return None;
    }
    let revision = parse_revision_token(&segments[3])?;
    let tail_ok =
        segments.len() == 4 || (segments.len() == 5 && segments[4].eq_ignore_ascii_case("mods"));
    if !tail_ok || segments[1].is_empty() {
        return None;
    }
    Some(CollectionRef {
        domain: Some(domain),
        slug: segments[1].clone(),
        revision,
    })
}

fn parse_web_collection(url: &reqwest::Url, segments: &[String]) -> Option<CollectionRef> {
    let host = url.host_str().unwrap_or("");
    if host.eq_ignore_ascii_case("www.nexusmods.com") || host.eq_ignore_ascii_case("nexusmods.com")
    {
        if segments.len() < 4
            || !segments[0].eq_ignore_ascii_case("games")
            || !segments[2].eq_ignore_ascii_case("collections")
        {
            return None;
        }
        return collection_ref(&segments[1], &segments[3], &segments[4..]);
    }
    if host.eq_ignore_ascii_case("next.nexusmods.com") {
        if segments.len() < 3 || !segments[1].eq_ignore_ascii_case("collections") {
            return None;
        }
        return collection_ref(&segments[0], &segments[2], &segments[3..]);
    }
    None
}

fn collection_ref(domain: &str, slug: &str, tail: &[String]) -> Option<CollectionRef> {
    if domain.is_empty() || slug.is_empty() {
        return None;
    }
    let revision = tail_revision(tail)?;
    Some(CollectionRef {
        domain: Some(domain.to_ascii_lowercase()),
        slug: slug.to_owned(),
        revision,
    })
}

fn tail_revision(tail: &[String]) -> Option<Option<u64>> {
    let lower: Vec<String> = tail
        .iter()
        .map(|segment| segment.to_ascii_lowercase())
        .collect();
    let refs: Vec<&str> = lower.iter().map(String::as_str).collect();
    match refs.as_slice() {
        [] | ["mods"] => Some(None),
        ["revisions", token] | ["revisions", token, "mods"] => parse_revision_token(token),
        _ => None,
    }
}

fn parse_revision_token(token: &str) -> Option<Option<u64>> {
    if token.eq_ignore_ascii_case("latest") {
        Some(None)
    } else {
        token.parse::<u64>().ok().map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_collection_urls() {
        let nxm = parse_collection_url(
            "nxm://SkyrimSpecialEdition/collections/abcdef/revisions/3?key=abc",
        )
        .unwrap();
        assert_eq!(
            nxm,
            CollectionRef {
                domain: Some("skyrimspecialedition".into()),
                slug: "abcdef".into(),
                revision: Some(3),
            }
        );

        let latest =
            parse_collection_url("NXM://Fallout4/Collections/slug01/Revisions/latest/").unwrap();
        assert_eq!(latest.domain.as_deref(), Some("fallout4"));
        assert_eq!(latest.slug, "slug01");
        assert_eq!(latest.revision, None);

        let web = parse_collection_url(
            "https://www.nexusmods.com/games/SkyrimSpecialEdition/collections/abcdef/mods?foo=1",
        )
        .unwrap();
        assert_eq!(web.domain.as_deref(), Some("skyrimspecialedition"));
        assert_eq!(web.slug, "abcdef");
        assert_eq!(web.revision, None);

        let numbered = parse_collection_url(
            "https://nexusmods.com/games/fallout4/collections/abcdef/revisions/12/mods",
        )
        .unwrap();
        assert_eq!(numbered.domain.as_deref(), Some("fallout4"));
        assert_eq!(numbered.slug, "abcdef");
        assert_eq!(numbered.revision, Some(12));

        let next = parse_collection_url(
            "http://next.nexusmods.com/starfield/collections/abc123/revisions/8?x=1",
        )
        .unwrap();
        assert_eq!(
            next,
            CollectionRef {
                domain: Some("starfield".into()),
                slug: "abc123".into(),
                revision: Some(8),
            }
        );

        let bare = parse_collection_url("  abc123 ").unwrap();
        assert_eq!(
            bare,
            CollectionRef {
                domain: None,
                slug: "abc123".into(),
                revision: None,
            }
        );
    }

    #[test]
    fn rejects_non_collection_urls() {
        for input in [
            "",
            "abc12",
            "ABC123",
            "abc-def",
            "nxm://skyrim/mods/1/files/2",
            "https://www.nexusmods.com/skyrimspecialedition/mods/1",
            "https://www.nexusmods.com/games/skyrim/mods/1",
            "https://example.com/games/skyrim/collections/abcdef",
            "https://www.nexusmods.com/games/skyrim/collections/abcdef/revisions/nope",
            "https://next.nexusmods.com/games/skyrim/collections/abcdef",
        ] {
            assert!(parse_collection_url(input).is_none(), "{input}");
        }
    }

    #[test]
    fn latest_revision_variables_omit_revision() {
        let latest = revision_variables("abcdef", None, true);
        assert!(latest.get("revision").is_none(), "{latest}");
        assert!(!revision_query(None).contains("$revision"));
        let numbered = revision_variables("abcdef", Some(4), false);
        assert_eq!(numbered["revision"], 4);
        assert!(revision_query(Some(4)).contains("$revision: Int!"));
        assert!(revision_query(Some(4)).contains("revision: $revision"));
    }
}
