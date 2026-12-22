//! Scrubs personal data out of text before it is written into a problem report.
//!
//! One function, [`redact`], is applied to every file in the zip. Tests use
//! invented names and paths only.

use regex::Regex;
use std::sync::LazyLock;

/// Who the running process belongs to. Built from the environment in the app,
/// and from fake values in tests.
#[derive(Debug, Clone)]
pub struct Identity {
    pub user_name: String,
    pub profile_path: String,
    pub personal_paths: Vec<String>,
    pub computer_name: String,
    /// Exact secret strings (credential-service names, tokens) to erase.
    pub secrets: Vec<String>,
}

impl Identity {
    pub fn with_credentials() -> Self {
        let mut identity = Self::from_env();
        identity.secrets.extend(crate::nexus::saved_key());
        identity.secrets.extend(crate::nexus::saved_oauth_secrets());
        identity.secrets.extend(crate::assistant::saved_keys());
        identity
    }

    pub fn from_env() -> Self {
        let mut secrets = Vec::new();
        for (key, value) in std::env::vars() {
            if value.chars().count() >= 8 && env_name_is_secret(&key) {
                secrets.push(value);
            }
        }
        let lossy = |path: std::path::PathBuf| path.to_string_lossy().into_owned();
        // On Linux the XDG data, config and cache folders can live outside home.
        let folders = [
            dirs::document_dir(),
            dirs::desktop_dir(),
            dirs::data_dir(),
            dirs::config_dir(),
            dirs::cache_dir(),
        ];
        Self {
            secrets,
            ..Self::from_parts(
                |name| std::env::var(name).ok(),
                dirs::home_dir().map(lossy),
                folders.into_iter().flatten().map(lossy).collect(),
                host_name_file(),
            )
        }
    }

    /// Windows names first, then the Unix ones a Linux session sets: `USER`
    /// or `LOGNAME`, `HOME`, and the host name. Fields left unknown stay empty.
    fn from_parts(
        var: impl Fn(&str) -> Option<String>,
        home_dir: Option<String>,
        folders: Vec<String>,
        host_name: Option<String>,
    ) -> Self {
        let clean = |value: String| Some(value.trim().to_owned()).filter(|value| !value.is_empty());
        let first = |names: &[&str]| names.iter().find_map(|name| var(name).and_then(clean));
        Self {
            user_name: first(&["USERNAME", "USER", "LOGNAME"]).unwrap_or_default(),
            profile_path: first(&["USERPROFILE", "HOME"])
                .or_else(|| home_dir.and_then(clean))
                .unwrap_or_default(),
            personal_paths: folders
                .into_iter()
                .chain(["OneDrive", "OneDriveConsumer", "OneDriveCommercial"].iter().filter_map(|name| var(name)))
                .filter_map(clean)
                .collect(),
            computer_name: first(&["COMPUTERNAME", "HOSTNAME"])
                .or_else(|| host_name.and_then(clean))
                .unwrap_or_default(),
            secrets: Vec::new(),
        }
    }
}

/// Linux sessions rarely export `HOSTNAME`; the kernel always knows it.
fn host_name_file() -> Option<String> {
    if cfg!(target_os = "linux") {
        std::fs::read_to_string("/proc/sys/kernel/hostname").ok()
    } else {
        None
    }
}

/// Path and directory variables are not secrets; the profile redactor covers them.
fn env_name_is_secret(name: &str) -> bool {
    let key = name.to_ascii_uppercase();
    if key.contains("PATH")
        || key.contains("DIR")
        || matches!(
            key.as_str(),
            "USERNAME" | "COMPUTERNAME" | "USERPROFILE" | "USER" | "LOGNAME" | "HOME" | "HOSTNAME"
        )
    {
        return false;
    }
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "CREDENTIAL",
        "KEYRING",
        "API",
    ]
    .iter()
    .any(|marker| key.contains(marker))
}

const SEP: &str = r"(?:\\\\|\\|/|%5[Cc]|%2[Ff])";

static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    // The local-part and TLD classes are greedy, so a match already starts and
    // ends on an email boundary. The regex crate has no look-around.
    Regex::new(r"(?i)[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}").unwrap()
});

static API_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\b(?:x[-_]?api[-_]?key|api[-_]?key)\b["']?\s*[:=]\s*["']?)[^\s"'&,}]+"#)
        .unwrap()
});

static BEARER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\bBearer\s+\S+").unwrap());

static QUERY_SECRET: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)(\b(?:key|expires|user_id)\s*=\s*)[^\s&#"']+"#).unwrap());

/// A web address, in any letter case. Group 1 is the scheme, 2 the whole
/// authority candidate (user info, host, port) and 3 everything after. The
/// authority is matched loosely and parsed afterwards, so an unusual host
/// character can never end the match early and expose what follows. An
/// apostrophe is valid URL data, so single-quoted log fields are ambiguous.
/// HTTP parsers treat `\` like `/`, so it also ends the authority.
static URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)\b(https?)://([^\s/\\?#"<>]*)([/\\?#][^\s"<>]*)?"#).unwrap()
});

/// Sentence punctuation that can follow a bare host in prose.
const PROSE_END: [char; 8] = ['!', '?', '.', ',', ';', ':', '\'', '*'];

static HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(\[[0-9a-f:.]+\]|[a-z0-9._~%-]+)(:\d*)?$").unwrap()
});

/// The host and port of an authority, without user info. None when it is
/// not a plain host, so the caller drops the whole address.
fn host_of(authority: &str) -> Option<&str> {
    let host = authority.rsplit_once('@').map_or(authority, |(_, host)| host);
    (!host.is_empty() && HOST.is_match(host)).then_some(host)
}

/// Preserve sentence punctuation and a closing log delimiter only at the
/// end of the matched span. An interior bracket can also belong to the URL.
fn link_end(rest: &str, open_round: bool, open_square: bool) -> usize {
    let mut link = rest.trim_end_matches(['.', ',', ';', ':']);
    if (open_round && link.ends_with(')') && link.matches(')').count() > link.matches('(').count())
        || (open_square && link.ends_with(']') && link.matches(']').count() > link.matches('[').count())
    {
        link = &link[..link.len() - 1];
    }
    link.len()
}

/// Keeps only the scheme and host of every web address. Download links can
/// carry a signature in the path or the query that works for anyone until it
/// expires, in any parameter name, so nothing after the host is kept.
pub fn urls_to_hosts(text: &str) -> String {
    URL.replace_all(text, |caps: &regex::Captures<'_>| {
        let scheme = caps[1].to_ascii_lowercase();
        // Trim closing punctuation from the whole span, so a bare host
        // followed by "," or ")" keeps that punctuation as text.
        let whole = caps.get(0).expect("group 0 always matches");
        // Nothing follows the scheme, such as an already redacted address.
        if caps.get(2).is_none_or(|m| m.is_empty()) && caps.get(3).is_none() {
            return whole.as_str().to_owned();
        }
        let span = &text[caps.get(2).map_or(whole.end(), |m| m.start())..whole.end()];
        let before = &text[..whole.start()];
        let unclosed = |open: char, close: char| {
            before.matches(open).count() > before.matches(close).count()
        };
        let mut end = link_end(span, unclosed('(', ')'), unclosed('[', ']'));
        if !span[..end].contains(['/', '\\', '?', '#']) {
            // A bare host: trailing prose punctuation is text, not host.
            end = span[..end].trim_end_matches(PROSE_END).len();
        }
        let (kept, tail) = span.split_at(end);
        let split = kept.find(['/', '\\', '?', '#']).unwrap_or(kept.len());
        let (authority, link) = kept.split_at(split);
        let Some(host) = host_of(authority) else {
            return format!("{scheme}://<redacted>{tail}");
        };
        if link == "/" && text[whole.end()..].starts_with("<redacted>") {
            // Already redacted on an earlier pass.
            format!("{scheme}://{host}/{tail}")
        } else if link.is_empty() || link == "/" {
            format!("{scheme}://{host}{tail}")
        } else {
            format!("{scheme}://{host}/<redacted>{tail}")
        }
    })
    .into_owned()
}

/// Version 0.2.15 logged and saved mirror URLs exactly as given, so a file
/// name could hold raw spaces and the generic URL match would stop at the
/// first one. These are the two formats it wrote, each with a known field
/// boundary: `url=<url> error=` in log lines and `<url>: <error>` per mirror
/// (joined by `; `) in saved download errors.
static LEGACY_LOG_URL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\burl=(https?://[^\r\n]*?) error=").unwrap());

static LEGACY_MIRROR_ERROR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)(^|; )(https?://[^\r\n]*?): ").unwrap());

/// The URL with raw spaces encoded, reduced to its host.
fn legacy_host(url: &str) -> String {
    urls_to_hosts(&url.replace(' ', "%20"))
}

fn legacy_url_fields(text: &str) -> String {
    LEGACY_LOG_URL
        .replace_all(text, |caps: &regex::Captures<'_>| {
            format!("url={} error=", legacy_host(&caps[1]))
        })
        .into_owned()
}

/// Cleans a saved download error from any version: old mirror errors lose
/// everything after the host, even when the URL held raw spaces.
pub fn legacy_mirror_errors(error: &str) -> String {
    let fields = LEGACY_MIRROR_ERROR.replace_all(error, |caps: &regex::Captures<'_>| {
        format!("{}{}: ", &caps[1], legacy_host(&caps[2]))
    });
    urls_to_hosts(&fields)
}

static WINDOWS_SID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bS-1-\d+(?:-\d+)+\b").unwrap());

static PROVIDER_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b(?:sk-(?:ant-|or-|proj-|svcacct-)?[A-Za-z0-9_-]{12,}|oc_sk_[A-Za-z0-9_-]{12,}|AIza[A-Za-z0-9_-]{16,})").unwrap());

static OAUTH_JSON: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)("(?:access_token|refresh_token|id_token|code_verifier)"\s*:\s*")[^"]*""#)
        .unwrap()
});

static TOKEN_RUN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[A-Za-z0-9+/_-]{32,}={0,2}").unwrap());

/// Replaces the Windows profile path and user name with `<user>`, the computer
/// name with `<pc>`, and emails, API keys, bearer tokens, `key=` / `expires=`
/// query values, and long token-like strings with `<redacted>`.
pub fn redact(text: &str, identity: &Identity) -> String {
    // Links first: a placeholder written into a link by a later rule would
    // end the match early and leave the rest of the link behind.
    let mut out = urls_to_hosts(&legacy_url_fields(text));
    out = erase_secrets(&out, &identity.secrets);
    out = EMAIL.replace_all(&out, "<redacted>").into_owned();
    out = API_KEY.replace_all(&out, "$1<redacted>").into_owned();
    out = BEARER.replace_all(&out, "Bearer <redacted>").into_owned();
    out = QUERY_SECRET.replace_all(&out, "$1<redacted>").into_owned();
    out = WINDOWS_SID.replace_all(&out, "<redacted>").into_owned();
    out = PROVIDER_KEY.replace_all(&out, "<redacted>").into_owned();
    out = OAUTH_JSON.replace_all(&out, "$1<redacted>\"").into_owned();
    out = TOKEN_RUN
        .replace_all(&out, |caps: &regex::Captures<'_>| {
            let value = &caps[0];
            if looks_like_token(value) {
                "<redacted>".to_string()
            } else {
                value.to_string()
            }
        })
        .into_owned();
    without_owner(&out, identity)
}

/// The same for names of mods, files and folders. The rules for free text
/// would blank out ordinary ones, such as "Torch Bearer Overhaul" or any long
/// file name with a number in it.
pub fn redact_names(text: &str, identity: &Identity) -> String {
    let out = erase_secrets(text, &identity.secrets);
    without_owner(&EMAIL.replace_all(&out, "<redacted>"), identity)
}

/// Hides personal folders, and the names of the account and the PC.
fn without_owner(text: &str, identity: &Identity) -> String {
    let mut paths: Vec<_> = identity.personal_paths.iter().map(String::as_str).collect();
    paths.push(&identity.profile_path);
    paths.sort_by_key(|path| std::cmp::Reverse(path.len()));
    let mut out = text.to_string();
    for path in paths {
        out = replace_profile(&out, path);
    }
    replace_names(&out, identity)
}

fn looks_like_token(value: &str) -> bool {
    let body = value.trim_end_matches('=');
    // A slash can appear in base64, but several slashes are a URL path.
    if body.chars().filter(|ch| *ch == '/').count() > 1 {
        return false;
    }
    if body.chars().all(|c| c.is_ascii_hexdigit()) && body.len() >= 32 {
        return true;
    }
    body.len() >= 40
        && body.chars().any(|c| c.is_ascii_digit())
        && body.chars().any(|c| c.is_ascii_alphabetic())
}

fn erase_secrets(text: &str, secrets: &[String]) -> String {
    let mut secrets: Vec<&str> = secrets
        .iter()
        .map(String::as_str)
        .filter(|s| s.chars().count() >= 8)
        .collect();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets.dedup();
    let mut out = text.to_string();
    for secret in secrets {
        if let Ok(re) = Regex::new(&format!("(?i){}", regex::escape(secret))) {
            out = re.replace_all(&out, "<redacted>").into_owned();
        }
        let encoded = encode_component(secret);
        if encoded != secret
            && let Ok(re) = Regex::new(&format!("(?i){}", regex::escape(&encoded)))
        {
            out = re.replace_all(&out, "<redacted>").into_owned();
        }
    }
    out
}

fn encode_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn replace_profile(text: &str, profile: &str) -> String {
    let Some(re) = profile_regex(profile) else {
        return text.to_string();
    };
    replace_bounded(text, &re, "<user>")
}

fn replace_names(text: &str, identity: &Identity) -> String {
    let mut named = Vec::new();
    if let Some(re) = name_regex(&identity.computer_name) {
        named.push((identity.computer_name.len(), re, "<pc>"));
    }
    if let Some(re) = name_regex(&identity.user_name) {
        named.push((identity.user_name.len(), re, "<user>"));
    }
    named.sort_by_key(|item| std::cmp::Reverse(item.0));
    let mut out = text.to_string();
    for (_, re, replacement) in named {
        out = re.replace_all(&out, replacement).into_owned();
    }
    out
}

/// Replaces matches that are not glued to ASCII letters or digits.
///
/// A rejected match only advances one character, so a later overlap can still
/// match. The `regex` crate cannot express the look-around this needs.
fn replace_bounded(text: &str, re: &Regex, replacement: &str) -> String {
    let mut out = String::new();
    let mut last = 0;
    let mut cursor = 0;
    while cursor < text.len() {
        let Some(found) = re.find_at(text, cursor) else {
            break;
        };
        if bounded(text, found.start(), found.end()) {
            out.push_str(&text[last..found.start()]);
            out.push_str(replacement);
            last = found.end();
            cursor = found.end();
        } else {
            let next = text[found.start()..]
                .chars()
                .next()
                .map(|ch| found.start() + ch.len_utf8())
                .unwrap_or(text.len());
            if next <= cursor {
                break;
            }
            cursor = next;
        }
    }
    out.push_str(&text[last..]);
    out
}

fn bounded(text: &str, start: usize, end: usize) -> bool {
    let left = if start == 0 {
        true
    } else {
        let starts_with_separator = text[start..]
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_ascii_alphanumeric());
        starts_with_separator
            || text[..start]
                .chars()
                .next_back()
                .is_some_and(|ch| !ch.is_ascii_alphanumeric())
    };
    let right = end == text.len()
        || text[end..]
            .chars()
            .next()
            .is_some_and(|ch| !ch.is_ascii_alphanumeric());
    left && right
}

fn profile_regex(profile: &str) -> Option<Regex> {
    let stripped = profile
        .trim()
        .trim_start_matches(r"\\?\")
        .trim_start_matches(r"\?\");
    let parts: Vec<&str> = stripped
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    if parts.len() < 2 {
        return None;
    }
    let rest = parts[1..]
        .iter()
        .map(|part| component_pattern(part))
        .collect::<Vec<_>>()
        .join(SEP);
    // A leading separator covers `\Users\...` when the drive letter is absent.
    let body = if is_drive(parts[0]) {
        format!(r"(?:(?:\\{{1,2}}\?\\)|{SEP})?(?:[A-Z](?::|%3A){SEP})?{rest}",)
    } else {
        let whole = parts
            .iter()
            .map(|part| component_pattern(part))
            .collect::<Vec<_>>()
            .join(SEP);
        format!(r"(?:(?:\\{{1,2}}\?\\)|{SEP})?{whole}")
    };
    Regex::new(&format!("(?i){body}")).ok()
}

fn name_regex(name: &str) -> Option<Regex> {
    let name = name.trim();
    if name.chars().count() < 3
        || name.eq_ignore_ascii_case("user")
        || name.eq_ignore_ascii_case("pc")
    {
        return None;
    }
    let separated = component_pattern(name);
    let joined = name.split_whitespace().collect::<String>();
    Regex::new(&format!("(?i)(?:{separated}|{})", regex::escape(&joined))).ok()
}

fn is_drive(component: &str) -> bool {
    let mut chars = component.chars();
    matches!((chars.next(), chars.next(), chars.next()), (Some(c), Some(':'), None) if c.is_ascii_alphabetic())
}

fn component_pattern(component: &str) -> String {
    if is_drive(component) {
        let letter = component.chars().next().unwrap_or('C');
        return format!(r"{}(?::|%3[Aa])", regex::escape(&letter.to_string()));
    }
    let pieces: Vec<&str> = component
        .split_whitespace()
        .filter(|piece| !piece.is_empty())
        .collect();
    if pieces.is_empty() {
        return regex::escape(component);
    }
    pieces
        .iter()
        .map(|piece| regex::escape(piece))
        .collect::<Vec<_>>()
        .join(r"(?: |\+|%20)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_addresses_keep_only_their_host() {
        // Signatures can sit in the query under any name, or in the path.
        assert_eq!(
            urls_to_hosts("cdn failed: https://cf-files.nexus-cdn.com/x/mod.7z?md5=abc&expires=1"),
            "cdn failed: https://cf-files.nexus-cdn.com/<redacted>"
        );
        assert_eq!(
            urls_to_hosts("see https://files.example/sig-9f8e7d/mod.zip; retrying"),
            "see https://files.example/<redacted>; retrying"
        );
        assert_eq!(
            urls_to_hosts("http://user:pw@127.0.0.1:8080/a?b=c"),
            "http://127.0.0.1:8080/<redacted>"
        );
        assert_eq!(urls_to_hosts("https://www.nexusmods.com/"), "https://www.nexusmods.com");
        assert_eq!(
            urls_to_hosts("HTTPS://cdn.example/object?sig=abc"),
            "https://cdn.example/<redacted>"
        );
        assert_eq!(
            urls_to_hosts("https://[2001:db8::1]:8443/object?sig=abc"),
            "https://[2001:db8::1]:8443/<redacted>"
        );
        assert_eq!(
            urls_to_hosts("(mirror=https://cdn.example/file?sig=1),errno=5"),
            "(mirror=https://cdn.example/<redacted>"
        );
        for (text, expected) in [
            ("(mirror=https://cdn.example/mod).zip?sig=abc)", "(mirror=https://cdn.example/<redacted>)"),
            ("[mirror=https://cdn.example/mod].zip?sig=abc]", "[mirror=https://cdn.example/<redacted>]"),
            ("(mirror=https://cdn.example/a(b)c?sig=abc), retry", "(mirror=https://cdn.example/<redacted>), retry"),
            ("(mirror=https://cdn.example/mod).zip?sig=abc retry", "(mirror=https://cdn.example/<redacted> retry"),
        ] {
            assert_eq!(urls_to_hosts(text), expected);
        }
        // A lone ")" with no "(" before the link is part of the file name, so
        // the signed query after it is still redacted.
        assert_eq!(
            urls_to_hosts("failed https://cdn.example/mod).7z?sig=1 now"),
            "failed https://cdn.example/<redacted> now"
        );
        // Brackets that belong to the link stay inside the redaction.
        assert_eq!(
            urls_to_hosts("see https://cdn.example/a(b)c?sig=1 now"),
            "see https://cdn.example/<redacted> now"
        );
        assert_eq!(urls_to_hosts("no links here"), "no links here");
    }

    #[test]
    fn url_sub_delimiters_do_not_expose_paths_or_queries() {
        for delimiter in "!$&'()*+,;=".chars() {
            let path = format!("https://cdn.example/O{delimiter}Brien.zip?sig=path-value");
            let query = format!("https://cdn.example/file.zip?sig=one{delimiter}two&token=query-value");
            for url in [path, query] {
                assert_eq!(urls_to_hosts(&url), "https://cdn.example/<redacted>");
            }
        }
        assert_eq!(
            urls_to_hosts("mirror='https://cdn.example/O'Brien.zip?sig=masked' retry"),
            "mirror='https://cdn.example/<redacted> retry"
        );
        assert_eq!(
            urls_to_hosts("https://cdn.example?sig=one'two@example.net"),
            "https://cdn.example/<redacted>"
        );
        assert_eq!(
            urls_to_hosts("https://account':secret@example.com/file.zip?sig=value"),
            "https://example.com/<redacted>"
        );
    }

    #[test]
    fn unusual_host_characters_never_end_the_match_early() {
        // Underscores are common in CDN host names.
        assert_eq!(
            urls_to_hosts("https://cdn_assets.example/file.zip?sig=private"),
            "https://cdn_assets.example/<redacted>"
        );
        // Anything that isn't a plain host drops the whole address.
        for text in [
            "https://cdn!x.example/file.zip?sig=private",
            "https://cdn'x.example/file.zip?sig=private",
            "https://cdn*x.example?sig=private",
            "https://host:port/file.zip?sig=private",
        ] {
            let out = urls_to_hosts(text);
            assert!(!out.contains("private") && !out.contains("file.zip"), "{text} -> {out}");
            assert!(out.starts_with("https://<redacted>"), "{text} -> {out}");
        }
        // Bare hosts keep the punctuation that follows them.
        assert_eq!(urls_to_hosts("see https://www.nexusmods.com, then"), "see https://www.nexusmods.com, then");
        assert_eq!(urls_to_hosts("(https://www.nexusmods.com)"), "(https://www.nexusmods.com)");
        assert_eq!(urls_to_hosts("at 'https://www.nexusmods.com'"), "at 'https://www.nexusmods.com'");
        assert_eq!(urls_to_hosts("https://example.com:8443"), "https://example.com:8443");
        assert_eq!(urls_to_hosts("See https://example.com!"), "See https://example.com!");
    }

    #[test]
    fn legacy_urls_with_raw_spaces_keep_only_their_host() {
        let saved = "https://cdn.example/My Mod.zip?sig=private: HTTP 403; \
                     https://cdn2.example/My Mod v2.zip?sig=other: timed out";
        let clean = legacy_mirror_errors(saved);
        assert_eq!(
            clean,
            "https://cdn.example/<redacted>: HTTP 403; https://cdn2.example/<redacted>: timed out"
        );
        assert_eq!(legacy_mirror_errors(&clean), clean);
        // New-format errors already name only the host.
        assert_eq!(legacy_mirror_errors("cdn.example: HTTP 403"), "cdn.example: HTTP 403");

        let log = "WARN mirror failed id=7 url=https://cdn.example/My Mod.zip?sig=private error=HTTP 403";
        let out = redact(log, &casey());
        assert!(!out.contains("private") && !out.contains("Mod.zip"), "{out}");
        assert!(out.contains("url=https://cdn.example/<redacted> error=HTTP 403"), "{out}");
    }

    #[test]
    fn backslashes_end_the_host_like_http_parsers() {
        let out = urls_to_hosts(r"https://cdn.example\file@private-token?sig=x");
        assert_eq!(out, "https://cdn.example/<redacted>");
    }

    #[test]
    fn redaction_is_stable_across_repeat_passes() {
        for text in [
            "failed https://cdn_assets.example/file.zip?sig=private, retrying",
            "bad https://cdn!x.example/file.zip?sig=private now",
            "(mirror=https://cdn.example/mod).zip?sig=abc)",
            "See https://example.com!",
        ] {
            let once = urls_to_hosts(text);
            assert_eq!(urls_to_hosts(&once), once, "{text}");
        }
    }

    #[test]
    fn a_known_secret_inside_a_link_cannot_split_it() {
        // The keyring test secret sits in the path; erasing it first would
        // have ended the match and left the query behind.
        let out = redact(
            "https://cdn.example/Hearth-E2E-keyring-9f3c2a/file?sig=xyz",
            &casey(),
        );
        assert!(!out.contains("sig=xyz"), "{out}");
    }

    #[test]
    fn names_stay_readable_without_saying_whose_pc_it_is() {
        let names = |text: &str| redact_names(text, &casey());
        // The rules for reports would blank these out.
        for name in ["Torch Bearer Overhaul", "BepInEx/plugins/4f9a1c7e2b6d8035aa91.dll", "Authorization-Fix 1.2.zip"] {
            assert_eq!(names(name), name);
        }
        for (text, gone) in [
            (r"C:\Users\Casey Quinn\Mods\Lanterns.zip", "Casey"),
            (r"E:\Sync\OneDrive - Example\Documents\notes.txt", "OneDrive"),
            ("Made for RYZEN-BOX", "RYZEN"),
            ("by casey.quinn@example.com", "example.com"),
            ("Hearth-E2E-keyring-9f3c2a.txt", "9f3c2a"),
        ] {
            assert!(!names(text).contains(gone), "{}", names(text));
        }
        assert!(names(r"C:\Users\Casey Quinn\Mods\Lanterns.zip").ends_with("Lanterns.zip"));
    }

    #[test]
    fn reports_never_carry_a_signed_download_link() {
        let out = redact(
            "mirror failed: https://cdn.example/files/123/mod.7z?md5=Zq&expires=99",
            &casey(),
        );
        assert!(!out.contains("md5") && !out.contains("mod.7z"), "{out}");
        assert!(out.contains("cdn.example"), "{out}");
    }

    fn casey() -> Identity {
        Identity {
            user_name: "Casey Quinn".into(),
            profile_path: r"C:\Users\Casey Quinn".into(),
            personal_paths: vec![r"E:\Sync\OneDrive - Example\Documents".into()],
            computer_name: "RYZEN-BOX".into(),
            secrets: vec!["Hearth-E2E-keyring-9f3c2a".into()],
        }
    }

    fn linux_casey() -> Identity {
        Identity::from_parts(
            |name| match name {
                "USER" => Some("casey".into()),
                "HOME" => Some("/home/casey".into()),
                _ => None,
            },
            Some("/home/casey".into()),
            vec!["/data/casey-xdg".into(), "  ".into()],
            Some("casey-deck\n".into()),
        )
    }

    #[test]
    fn linux_sessions_supply_the_unix_identity() {
        let id = linux_casey();
        assert_eq!(id.user_name, "casey");
        assert_eq!(id.profile_path, "/home/casey");
        assert_eq!(id.computer_name, "casey-deck");
        assert_eq!(id.personal_paths, vec!["/data/casey-xdg".to_string()]);

        // Windows names win when both kinds are set (as in Git Bash).
        let windows = Identity::from_parts(
            |name| match name {
                "USERNAME" => Some("Casey Quinn".into()),
                "USER" => Some("casey".into()),
                "USERPROFILE" => Some(r"C:\Users\Casey Quinn".into()),
                "HOME" => Some("/c/Users/Casey Quinn".into()),
                "COMPUTERNAME" => Some("RYZEN-BOX".into()),
                _ => None,
            },
            None,
            Vec::new(),
            None,
        );
        assert_eq!(windows.user_name, "Casey Quinn");
        assert_eq!(windows.profile_path, r"C:\Users\Casey Quinn");
        assert_eq!(windows.computer_name, "RYZEN-BOX");

        // HOME unset: fall back to the home folder the system reports.
        let fallback = Identity::from_parts(|_| None, Some("/home/casey".into()), Vec::new(), None);
        assert_eq!(fallback.profile_path, "/home/casey");
    }

    #[test]
    fn linux_home_paths_lose_the_account_name() {
        let id = linux_casey();
        let log = [
            "library /home/casey/.local/share/Steam/steamapps/common/Skyrim Special Edition",
            "prefix /var/home/casey/.steam/steam/steamapps/compatdata/489830/pfx",
            r"proton sees Z:\home\casey\Games\mods",
            "couldn't save /data/casey-xdg/Hearth/downloads.json",
            "host casey-deck started Hearth",
        ]
        .join("\n");
        let out = redact(&log, &id);
        assert!(!out.to_ascii_lowercase().contains("casey"), "{out}");
        assert!(
            out.contains("<user>/.local/share/Steam/steamapps/common/Skyrim Special Edition"),
            "{out}"
        );
        assert!(out.contains("host <pc> started"), "{out}");
        assert_eq!(redact(&out, &id), out, "a second pass changes nothing");

        // Proton's own account is the same on every machine: not personal.
        let proton = r"C:\users\steamuser\Documents\My Games\Skyrim Special Edition";
        assert_eq!(redact(proton, &id), proton);
    }

    #[test]
    fn profile_path_variants_become_user() {
        let id = casey();
        let cases = [
            (
                r"C:\Users\Casey Quinn\Desktop\notes.txt",
                r"<user>\Desktop\notes.txt",
            ),
            ("C:/Users/Casey Quinn/Desktop", "<user>/Desktop"),
            (r"c:\users\casey quinn\desktop", r"<user>\desktop"),
            ("c:/users/casey quinn/desktop", "<user>/desktop"),
            (r"C:\\Users\\Casey Quinn\\mods", r"<user>\\mods"),
            ("C%3A%5CUsers%5CCasey%20Quinn%5CDesktop", "<user>%5CDesktop"),
            ("C%3A%2FUsers%2FCasey%20Quinn%2FDesktop", "<user>%2FDesktop"),
            (r"\\?\C:\Users\Casey Quinn\AppData", r"<user>\AppData"),
            (r"\Users\Casey Quinn\Documents", r"<user>\Documents"),
        ];
        for (input, expected) in cases {
            assert_eq!(redact(input, &id), expected, "{input}");
        }
    }

    #[test]
    fn user_name_and_computer_name_variants() {
        let id = casey();
        assert_eq!(redact("hello Casey Quinn", &id), "hello <user>");
        assert_eq!(redact("hello casey quinn", &id), "hello <user>");
        assert_eq!(redact("hello Casey%20Quinn", &id), "hello <user>");
        assert_eq!(redact("hello casey+quinn", &id), "hello <user>");
        assert_eq!(redact(r"\\RYZEN-BOX\share", &id), r"\\<pc>\share");
        assert_eq!(redact("machine ryzen-box done", &id), "machine <pc> done");
        assert_eq!(redact("Casey Quinnson", &id), "<user>son");
    }

    #[test]
    fn emails_keys_and_nxm_queries_are_removed() {
        let id = casey();
        let input = "\
write to casey.quinn@example.com please
Authorization: Bearer aaaabbbbccccddddeeeeffffgggghhhh
apikey: h8s7d6f5g4h3j2k1l0m9n8b7v6c5x4z3a2s1d0f9
x-api-key: abcdef0123456789abcdef0123456789
nxm://skyrimspecialedition/mods/12604/files/35407?key=a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4&expires=1893456000&user_id=42
loose deadbeef and SkyUI 5.2
service Hearth-E2E-keyring-9f3c2a
";
        let out = redact(input, &id);
        assert!(!out.to_ascii_lowercase().contains("casey"));
        assert!(!out.contains("example.com"));
        assert!(!out.contains("aaaabbbbcccc"));
        assert!(!out.contains("h8s7d6f5"));
        assert!(!out.contains("abcdef0123456789"));
        assert!(!out.contains("a1b2c3d4e5f6"));
        assert!(!out.contains("1893456000"));
        assert!(!out.contains("Hearth-E2E-keyring-9f3c2a"));
        assert!(out.contains("Bearer <redacted>"));
        assert!(out.contains("key=<redacted>"));
        assert!(out.contains("expires=<redacted>"));
        assert!(out.contains("user_id=<redacted>"));
        assert!(out.contains("SkyUI 5.2"));
        assert!(out.contains("deadbeef"));
        assert!(
            out.contains("nxm://skyrimspecialedition/mods/12604/files/35407"),
            "{out}"
        );
    }

    #[test]
    fn provider_keys_are_removed_by_format_and_exact_value() {
        let mut id = casey();
        id.secrets.push("custom fixture secret".into());
        let input = "sk-proj-fixture000001 sk-or-fixture000002 oc_sk_fixture000000004 AIzafixture000000003 custom fixture secret";
        assert_eq!(redact(input, &id), "<redacted> <redacted> <redacted> <redacted> <redacted>");
    }

    #[test]
    fn long_tokens_go_but_public_mod_facts_stay() {
        let id = casey();
        let input = "\
mod SkyUI version 5.2 nexus 12604 file 35407
hash 0123456789abcdef0123456789abcdef
blob AbCdEfGhIjKlMnOpQrStUvWxYz0123456789abcd
game D:\\Games\\Skyrim Special Edition\\Data\\Skyrim.esm
";
        let out = redact(input, &id);
        assert!(out.contains("SkyUI version 5.2 nexus 12604 file 35407"));
        assert!(out.contains(r"D:\Games\Skyrim Special Edition\Data\Skyrim.esm"));
        assert!(!out.contains("0123456789abcdef0123456789abcdef"));
        assert!(!out.contains("AbCdEfGhIjKlMnOpQrStUvWxYz0123456789abcd"));
        assert!(out.contains("<redacted>"));
    }

    #[test]
    fn removes_embedded_names_profile_drives_and_windows_sids() {
        let id = casey();
        let out = redact(
            r"D:\Users\Casey Quinn\config save-CaseyQuinnson S-1-5-21-101-202-303-404",
            &id,
        );
        assert!(!out.contains(r"D:\Users"));
        assert!(!out.contains("CaseyQuinn"));
        assert!(!out.contains("S-1-5-21"));
        assert_eq!(
            redact(r"E:\Sync\OneDrive - Example\Documents\file", &id),
            r"<user>\file"
        );
    }

    #[test]
    fn json_header_forms() {
        let id = casey();
        let input = r#""apikey": "superdupersecretvalue1234567890", "x-api-key":"anothersecretvalue12345678901234""#;
        let out = redact(input, &id);
        assert!(!out.contains("superdupersecretvalue"));
        assert!(!out.contains("anothersecretvalue"));
        assert!(out.contains("<redacted>"));
    }
}
