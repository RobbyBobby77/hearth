use serde::{Deserialize, Serialize};

/// Quotas from the last Nexus response that sent `x-rl-*` headers.
///
/// Fields stay `None` until a response includes that header. A later response
/// that omits a header leaves the previous value in place.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateLimits {
    pub hourly_remaining: Option<u64>,
    pub hourly_limit: Option<u64>,
    pub hourly_reset: Option<String>,
    pub daily_remaining: Option<u64>,
    pub daily_limit: Option<u64>,
    pub daily_reset: Option<String>,
}

/// Account behind the API key, from `users/validate.json`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(from = "RawUser")]
pub struct User {
    pub user_id: u64,
    pub name: String,
    pub is_premium: bool,
    pub profile_url: String,
    pub is_supporter: bool,
    pub email: Option<String>,
    /// Echo of the key, when the API includes it. Never logged or serialized.
    #[serde(skip_serializing)]
    pub key: Option<String>,
}

impl std::fmt::Debug for User {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("User")
            .field("user_id", &self.user_id)
            .field("name", &self.name)
            .field("is_premium", &self.is_premium)
            .field("profile_url", &self.profile_url)
            .field("is_supporter", &self.is_supporter)
            .field("email", &self.email)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// The wire shape of `users/validate.json`. The live API sends each flag
/// twice, as `is_premium?` and `is_premium` (same for supporter), so both
/// spellings are separate fields here rather than aliases (serde rejects an
/// alias that appears alongside its main name as a duplicate).
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawUser {
    #[serde(deserialize_with = "de::u64_lenient")]
    user_id: u64,
    #[serde(deserialize_with = "de::string_lenient")]
    name: String,
    #[serde(rename = "is_premium?", deserialize_with = "de::bool_lenient")]
    is_premium_q: bool,
    #[serde(deserialize_with = "de::bool_lenient")]
    is_premium: bool,
    #[serde(deserialize_with = "de::string_lenient")]
    profile_url: String,
    #[serde(rename = "is_supporter?", deserialize_with = "de::bool_lenient")]
    is_supporter_q: bool,
    #[serde(deserialize_with = "de::bool_lenient")]
    is_supporter: bool,
    email: Option<String>,
    key: Option<String>,
}

impl From<RawUser> for User {
    fn from(r: RawUser) -> Self {
        User {
            user_id: r.user_id,
            name: r.name,
            is_premium: r.is_premium_q || r.is_premium,
            profile_url: r.profile_url,
            is_supporter: r.is_supporter_q || r.is_supporter,
            email: r.email,
            key: r.key,
        }
    }
}

/// One entry from `games/{domain}.json` `categories`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GameCategory {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub category_id: u64,
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
}

/// Game page from `games/{domain}.json`, including the category list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GameInfo {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub id: u64,
    #[serde(default, deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub domain_name: Option<String>,
    #[serde(default)]
    pub categories: Vec<GameCategory>,
}

/// Mod page metadata from `games/{domain}/mods/{id}.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ModInfo {
    #[serde(deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub picture_url: Option<String>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub mod_downloads: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub mod_unique_downloads: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub uid: Option<u64>,
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub mod_id: u64,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub game_id: Option<u64>,
    #[serde(default)]
    pub domain_name: Option<String>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub category_id: Option<u64>,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub endorsement_count: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_i64")]
    pub created_timestamp: Option<i64>,
    #[serde(default, deserialize_with = "de::opt_i64")]
    pub updated_timestamp: Option<i64>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub uploaded_by: Option<String>,
    #[serde(default, deserialize_with = "de::bool_lenient")]
    pub contains_adult_content: bool,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default, deserialize_with = "de::opt_bool")]
    pub available: Option<bool>,
}

/// One file from `games/{domain}/mods/{id}/files.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FileInfo {
    #[serde(default, deserialize_with = "de::u64_lenient")]
    pub file_id: u64,
    #[serde(deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub category_id: Option<u64>,
    #[serde(default)]
    pub category_name: Option<String>,
    #[serde(default, deserialize_with = "de::bool_lenient")]
    pub is_primary: bool,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub size: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub size_kb: Option<u64>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub size_in_bytes: Option<u64>,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default, deserialize_with = "de::opt_u64")]
    pub uploaded_timestamp: Option<u64>,
    #[serde(default)]
    pub mod_version: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub changelog_html: Option<String>,
    #[serde(default)]
    pub content_preview_link: Option<String>,
    #[serde(default)]
    pub external_virus_scan_url: Option<String>,
}

/// A CDN URL from `download_link.json`. `URI` is the API's field name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DownloadLink {
    #[serde(deserialize_with = "de::string_lenient")]
    pub name: String,
    #[serde(deserialize_with = "de::string_lenient")]
    pub short_name: String,
    #[serde(rename = "URI", alias = "uri", deserialize_with = "de::string_lenient")]
    pub uri: String,
}

/// One hit from `mods/md5_search/{md5}.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Md5Match {
    #[serde(rename = "mod", deserialize_with = "de::null_default")]
    pub mod_info: ModInfo,
    #[serde(deserialize_with = "de::null_default")]
    pub file_details: FileInfo,
}

pub(crate) mod de {
    use serde::Deserialize;
    use serde::de::{self, Deserializer, Visitor};
    use std::fmt;

    pub fn u64_lenient<'de, D>(deserializer: D) -> Result<u64, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(U64Visitor)
    }

    pub fn opt_u64<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(OptU64Visitor)
    }

    pub fn opt_i64<'de, D>(deserializer: D) -> Result<Option<i64>, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(OptI64Visitor)
    }

    pub fn string_lenient<'de, D>(deserializer: D) -> Result<String, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(StringVisitor)
    }

    pub fn bool_lenient<'de, D>(deserializer: D) -> Result<bool, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(BoolVisitor)
    }

    /// Bool, 0/1, or a string. Empty and the usual false words are false.
    /// Any other non-empty string is true, so an unexpected adult-content flag
    /// still hides the collection instead of failing the whole payload.
    pub fn adult_flag<'de, D>(deserializer: D) -> Result<bool, D::Error>
    where
        D: Deserializer<'de>,
    {
        deserializer.deserialize_any(AdultVisitor)
    }

    pub fn opt_bool<'de, D>(deserializer: D) -> Result<Option<bool>, D::Error>
    where
        D: Deserializer<'de>,
    {
        match deserializer.deserialize_any(OptBoolVisitor) {
            Ok(v) => Ok(v),
            Err(_) => Ok(None),
        }
    }

    pub fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
    where
        D: Deserializer<'de>,
        T: Deserialize<'de> + Default,
    {
        Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
    }

    struct U64Visitor;
    struct OptU64Visitor;
    struct OptI64Visitor;
    struct StringVisitor;
    struct BoolVisitor;
    struct AdultVisitor;
    struct OptBoolVisitor;

    fn u64_from_i64<E: de::Error>(v: i64) -> Result<u64, E> {
        u64::try_from(v).map_err(E::custom)
    }

    fn u64_from_str<E: de::Error>(v: &str) -> Result<u64, E> {
        v.trim().parse::<u64>().map_err(E::custom)
    }

    impl<'de> Visitor<'de> for U64Visitor {
        type Value = u64;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an integer, a numeric string, or null")
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<u64, E> {
            Ok(v)
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<u64, E> {
            u64_from_i64(v)
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<u64, E> {
            if v.is_finite() && v >= 0.0 {
                Ok(v as u64)
            } else {
                Err(E::custom("negative number"))
            }
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<u64, E> {
            if v.trim().is_empty() {
                Ok(0)
            } else {
                u64_from_str(v)
            }
        }
        fn visit_unit<E: de::Error>(self) -> Result<u64, E> {
            Ok(0)
        }
        fn visit_none<E: de::Error>(self) -> Result<u64, E> {
            Ok(0)
        }
    }

    impl<'de> Visitor<'de> for OptU64Visitor {
        type Value = Option<u64>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an integer, a numeric string, or null")
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Option<u64>, E> {
            Ok(Some(v))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Option<u64>, E> {
            u64_from_i64(v).map(Some)
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<Option<u64>, E> {
            if v.is_finite() && v >= 0.0 {
                Ok(Some(v as u64))
            } else {
                Ok(None)
            }
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Option<u64>, E> {
            let v = v.trim();
            if v.is_empty() {
                Ok(None)
            } else {
                u64_from_str(v).map(Some)
            }
        }
        fn visit_unit<E: de::Error>(self) -> Result<Option<u64>, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Option<u64>, E> {
            Ok(None)
        }
        fn visit_some<D>(self, deserializer: D) -> Result<Option<u64>, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(Self)
        }
    }

    impl<'de> Visitor<'de> for OptI64Visitor {
        type Value = Option<i64>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("an integer, a numeric string, or null")
        }

        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Option<i64>, E> {
            i64::try_from(v).map(Some).map_err(E::custom)
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Option<i64>, E> {
            Ok(Some(v))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Option<i64>, E> {
            let v = v.trim();
            if v.is_empty() {
                Ok(None)
            } else {
                v.parse().map(Some).map_err(E::custom)
            }
        }
        fn visit_unit<E: de::Error>(self) -> Result<Option<i64>, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Option<i64>, E> {
            Ok(None)
        }
        fn visit_some<D>(self, deserializer: D) -> Result<Option<i64>, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(Self)
        }
    }

    impl<'de> Visitor<'de> for StringVisitor {
        type Value = String;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a string, number, bool, or null")
        }

        fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
            Ok(v.to_owned())
        }
        fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
            Ok(v)
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_bool<E: de::Error>(self, v: bool) -> Result<String, E> {
            Ok(v.to_string())
        }
        fn visit_unit<E: de::Error>(self) -> Result<String, E> {
            Ok(String::new())
        }
        fn visit_none<E: de::Error>(self) -> Result<String, E> {
            Ok(String::new())
        }
    }

    fn parse_bool<E: de::Error>(v: &str) -> Result<bool, E> {
        match v.trim().to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Ok(true),
            "0" | "false" | "no" | "" => Ok(false),
            other => Err(E::custom(format!("not a bool: {other}"))),
        }
    }

    impl<'de> Visitor<'de> for BoolVisitor {
        type Value = bool;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a bool, 0/1, or null")
        }

        fn visit_bool<E: de::Error>(self, v: bool) -> Result<bool, E> {
            Ok(v)
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<bool, E> {
            parse_bool(v)
        }
        fn visit_unit<E: de::Error>(self) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_none<E: de::Error>(self) -> Result<bool, E> {
            Ok(false)
        }
    }

    impl<'de> Visitor<'de> for AdultVisitor {
        type Value = bool;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a bool, 0/1, a string, or null")
        }

        fn visit_bool<E: de::Error>(self, v: bool) -> Result<bool, E> {
            Ok(v)
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<bool, E> {
            Ok(v != 0)
        }
        fn visit_f64<E: de::Error>(self, v: f64) -> Result<bool, E> {
            Ok(v.is_finite() && v != 0.0)
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<bool, E> {
            match v.trim().to_ascii_lowercase().as_str() {
                "" | "0" | "false" | "no" | "none" => Ok(false),
                _ => Ok(true),
            }
        }
        fn visit_unit<E: de::Error>(self) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_none<E: de::Error>(self) -> Result<bool, E> {
            Ok(false)
        }
        fn visit_some<D>(self, deserializer: D) -> Result<bool, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(Self)
        }
    }

    impl<'de> Visitor<'de> for OptBoolVisitor {
        type Value = Option<bool>;

        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            f.write_str("a bool or null")
        }

        fn visit_bool<E: de::Error>(self, v: bool) -> Result<Option<bool>, E> {
            Ok(Some(v))
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<Option<bool>, E> {
            Ok(Some(v != 0))
        }
        fn visit_i64<E: de::Error>(self, v: i64) -> Result<Option<bool>, E> {
            Ok(Some(v != 0))
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<Option<bool>, E> {
            parse_bool(v).map(Some)
        }
        fn visit_unit<E: de::Error>(self) -> Result<Option<bool>, E> {
            Ok(None)
        }
        fn visit_none<E: de::Error>(self) -> Result<Option<bool>, E> {
            Ok(None)
        }
        fn visit_some<D>(self, deserializer: D) -> Result<Option<bool>, D::Error>
        where
            D: Deserializer<'de>,
        {
            deserializer.deserialize_any(Self)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::User;

    #[test]
    fn the_user_key_is_never_debug_printed_or_serialized() {
        let user = User { name: "casey".into(), key: Some("secret-key-123".into()), ..User::default() };
        let debug = format!("{user:?}");
        assert!(!debug.contains("secret-key-123"), "{debug}");
        assert!(debug.contains("casey"), "{debug}");
        let json = serde_json::to_string(&user).unwrap();
        assert!(!json.contains("secret-key-123"), "{json}");
        assert!(json.contains("casey"), "{json}");
    }
}
