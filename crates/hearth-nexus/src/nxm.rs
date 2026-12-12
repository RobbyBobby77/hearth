use crate::error::NexusError;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Key and expiry carried by a site-generated `nxm://` link.
///
/// Free accounts must pass this to [`crate::NexusClient::download_links`].
/// Premium requests omit it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NxmKey {
    /// Secret: never logged or serialized.
    #[serde(skip_serializing)]
    pub key: String,
    /// Unix seconds from the `expires` query, when the link has one.
    pub expires: Option<u64>,
}

impl fmt::Debug for NxmKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NxmKey")
            .field("key", &"<redacted>")
            .field("expires", &self.expires)
            .finish()
    }
}

/// A parsed `nxm://` mod-file link.
///
/// The domain is stored lowercased. Parsing accepts any case in the scheme
/// and the `mods`/`files` path, and ignores trailing slashes.
///
/// Collection links (`nxm://domain/collections/{slug}/revisions/{n}`) are
/// recognized and rejected with [`NexusError::Unsupported`]. Parse those with
/// [`crate::parse_collection_url`]. The same rejection applies to
/// `nxm://premium` and `nxm://oauth/callback`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NxmLink {
    pub domain: String,
    pub mod_id: u64,
    pub file_id: u64,
    pub key: Option<NxmKey>,
    pub user_id: Option<u64>,
}

impl From<&NxmLink> for hearth_core::NexusRef {
    fn from(link: &NxmLink) -> Self {
        Self {
            domain: link.domain.clone(),
            mod_id: link.mod_id,
            file_id: Some(link.file_id),
        }
    }
}

impl From<NxmLink> for hearth_core::NexusRef {
    fn from(link: NxmLink) -> Self {
        Self::from(&link)
    }
}

impl FromStr for NxmLink {
    type Err = NexusError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        parse_nxm(input)
    }
}

impl fmt::Display for NxmLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "nxm://{}/mods/{}/files/{}",
            self.domain, self.mod_id, self.file_id
        )?;
        let mut pairs = Vec::new();
        if let Some(key) = &self.key {
            pairs.push(format!("key={}", urlencoding::encode(&key.key)));
            if let Some(expires) = key.expires {
                pairs.push(format!("expires={expires}"));
            }
        }
        if let Some(user_id) = self.user_id {
            pairs.push(format!("user_id={user_id}"));
        }
        if !pairs.is_empty() {
            write!(f, "?{}", pairs.join("&"))?;
        }
        Ok(())
    }
}

fn parse_nxm(input: &str) -> Result<NxmLink, NexusError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(NexusError::InvalidNxm("empty".into()));
    }
    let url = reqwest::Url::parse(trimmed).map_err(|_| NexusError::InvalidNxm(short(trimmed)))?;
    if url.scheme() != "nxm" {
        return Err(NexusError::InvalidNxm(format!(
            "scheme is {}",
            url.scheme()
        )));
    }
    let domain = url.host_str().unwrap_or("").to_ascii_lowercase();
    let segments: Vec<&str> = url
        .path()
        .split('/')
        .filter(|segment| !segment.is_empty())
        .collect();

    if domain == "premium" && segments.is_empty() {
        return Err(NexusError::Unsupported("premium membership link".into()));
    }
    if domain == "oauth" {
        return Err(NexusError::Unsupported("oauth callback".into()));
    }
    if segments.len() == 4
        && segments[0].eq_ignore_ascii_case("collections")
        && segments[2].eq_ignore_ascii_case("revisions")
    {
        return Err(NexusError::Unsupported(format!(
            "collection revision {domain}/collections/{}/revisions/{}",
            segments[1], segments[3]
        )));
    }
    if domain.is_empty()
        || segments.len() != 4
        || !segments[0].eq_ignore_ascii_case("mods")
        || !segments[2].eq_ignore_ascii_case("files")
    {
        return Err(NexusError::InvalidNxm(short(trimmed)));
    }

    let mod_id = parse_id(segments[1], "mod id")?;
    let file_id = parse_id(segments[3], "file id")?;
    let key = query(&url, "key");
    let expires = optional_u64(&url, "expires")?;
    let user_id = optional_u64(&url, "user_id")?;
    let key = key.map(|key| NxmKey { key, expires });

    Ok(NxmLink {
        domain,
        mod_id,
        file_id,
        key,
        user_id,
    })
}

fn query(url: &reqwest::Url, name: &str) -> Option<String> {
    url.query_pairs()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
}

fn optional_u64(url: &reqwest::Url, name: &str) -> Result<Option<u64>, NexusError> {
    match query(url, name) {
        None => Ok(None),
        Some(value) => value
            .parse::<u64>()
            .map(Some)
            .map_err(|_| NexusError::InvalidNxm(format!("{name} is not an integer"))),
    }
}

fn parse_id(value: &str, label: &str) -> Result<u64, NexusError> {
    value
        .parse::<u64>()
        .map_err(|_| NexusError::InvalidNxm(format!("{label} is not an integer")))
}

fn short(input: &str) -> String {
    const MAX: usize = 180;
    if input.len() <= MAX {
        input.to_owned()
    } else {
        let mut end = MAX;
        while end > 0 && !input.is_char_boundary(end) {
            end -= 1;
        }
        format!("{}…", &input[..end])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: &str = "nxm://skyrimspecialedition/mods/12604/files/35407?key=abc123&expires=1700000000&user_id=42";

    #[test]
    fn parses_a_site_generated_link() {
        let link: NxmLink = REAL.parse().unwrap();
        assert_eq!(link.domain, "skyrimspecialedition");
        assert_eq!(link.mod_id, 12604);
        assert_eq!(link.file_id, 35407);
        let key = link.key.as_ref().unwrap();
        assert_eq!(key.key, "abc123");
        assert_eq!(key.expires, Some(1_700_000_000));
        assert_eq!(link.user_id, Some(42));
        assert_eq!(link.to_string(), REAL);
        assert_eq!(REAL.parse::<NxmLink>().unwrap(), link);
    }

    #[test]
    fn the_key_is_never_debug_printed_or_serialized() {
        let link: NxmLink = REAL.parse().unwrap();
        let debug = format!("{link:?}");
        assert!(!debug.contains("abc123"), "{debug}");
        assert!(debug.contains("1700000000"), "{debug}");
        let json = serde_json::to_string(&link).unwrap();
        assert!(!json.contains("abc123"), "{json}");
        assert!(json.contains("1700000000"), "{json}");
    }

    #[test]
    fn accepts_any_case_and_trailing_slashes() {
        let link: NxmLink = "NXM://SkyrimSE/Mods/12604/Files/35407/".parse().unwrap();
        assert_eq!(link.domain, "skyrimse");
        assert_eq!(link.mod_id, 12604);
        assert_eq!(link.file_id, 35407);
        assert!(link.key.is_none());
        assert!(link.user_id.is_none());
        assert_eq!(link.to_string(), "nxm://skyrimse/mods/12604/files/35407");
    }

    #[test]
    fn keeps_a_key_without_an_expiry() {
        let link: NxmLink = "nxm://fallout4/mods/1/files/2?key=only".parse().unwrap();
        assert_eq!(link.key.unwrap().expires, None);
    }

    #[test]
    fn round_trips_a_key_that_needs_encoding() {
        let link = NxmLink {
            domain: "fallout4".into(),
            mod_id: 1,
            file_id: 2,
            key: Some(NxmKey {
                key: "a/b+c".into(),
                expires: Some(9),
            }),
            user_id: Some(7),
        };
        let again: NxmLink = link.to_string().parse().unwrap();
        assert_eq!(again, link);
    }

    #[test]
    fn collection_links_are_unsupported() {
        let err = "nxm://skyrimspecialedition/collections/my-list/revisions/3/"
            .parse::<NxmLink>()
            .unwrap_err();
        assert!(matches!(err, NexusError::Unsupported(_)), "{err}");
        let message = err.to_string();
        assert!(message.contains("my-list"), "{message}");
        assert!(message.contains("revisions/3"), "{message}");

        let latest = "nxm://Fallout4/Collections/slug/Revisions/latest"
            .parse::<NxmLink>()
            .unwrap_err();
        assert!(latest.to_string().contains("slug"), "{latest}");
        assert!(latest.to_string().contains("latest"), "{latest}");
    }

    #[test]
    fn premium_and_oauth_are_unsupported() {
        assert!(matches!(
            "nxm://premium".parse::<NxmLink>().unwrap_err(),
            NexusError::Unsupported(_)
        ));
        assert!(matches!(
            "nxm://oauth/callback?code=abc&state=xyz"
                .parse::<NxmLink>()
                .unwrap_err(),
            NexusError::Unsupported(_)
        ));
    }

    #[test]
    fn rejects_other_urls() {
        for input in [
            "",
            "gugu",
            "https://www.nexusmods.com/skyrimspecialedition/mods/1",
            "nxm://fallout4/something/else",
            "nxm://fallout4/mods/1",
        ] {
            assert!(
                matches!(
                    input.parse::<NxmLink>().unwrap_err(),
                    NexusError::InvalidNxm(_)
                ),
                "{input}"
            );
        }
    }

    #[test]
    fn converts_into_a_core_nexus_ref() {
        let link: NxmLink = "nxm://fallout4/mods/8/files/9".parse().unwrap();
        let reference = hearth_core::NexusRef::from(link);
        assert_eq!(reference.domain, "fallout4");
        assert_eq!(reference.mod_id, 8);
        assert_eq!(reference.file_id, Some(9));
    }
}
