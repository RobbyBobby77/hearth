//! File names from `Content-Disposition` (RFC 6266 / RFC 5987) and Windows rules.

use std::path::Path;

/// Pick a file name: `filename*` (RFC 5987), then `filename`, then the URL's
/// last path segment, then `hint`, then `download`. The result is safe to use
/// as a single path component on Windows.
pub fn choose_filename(content_disposition: Option<&str>, url: &str, hint: Option<&str>) -> String {
    let raw = content_disposition
        .and_then(filename_from_content_disposition)
        .or_else(|| filename_from_url(url))
        .or_else(|| {
            hint.map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "download".to_owned());
    sanitize_windows_filename(&raw)
}

/// `filename*` wins over `filename`. Returns the decoded name before sanitizing.
pub fn filename_from_content_disposition(header: &str) -> Option<String> {
    let mut plain = None;
    let mut starred = None;
    for (name, value) in split_params(header) {
        if name.eq_ignore_ascii_case("filename*")
            && let Some(decoded) = decode_ext_value(&value)
            && !decoded.is_empty()
        {
            starred = Some(decoded);
        } else if name.eq_ignore_ascii_case("filename") {
            let unquoted = unquote(&value);
            if !unquoted.is_empty() {
                plain = Some(unquoted);
            }
        }
    }
    starred.or(plain)
}

/// Replace characters Windows rejects and avoid reserved device names.
pub fn sanitize_windows_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut cleaned = String::with_capacity(base.len());
    for ch in base.chars() {
        if ch.is_control() || matches!(ch, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') {
            cleaned.push('_');
        } else {
            cleaned.push(ch);
        }
    }
    let trimmed = cleaned.trim().trim_matches(|c| c == '.' || c == ' ');
    let mut name = trimmed.to_owned();
    if is_reserved_device(&name) {
        name.insert(0, '_');
    }
    name = limit_len(&name);
    let name = name
        .trim()
        .trim_matches(|c| c == '.' || c == ' ')
        .to_owned();
    if name.is_empty() {
        "download".to_owned()
    } else {
        name
    }
}

fn filename_from_url(url: &str) -> Option<String> {
    let url = reqwest::Url::parse(url).ok()?;
    let segment = url
        .path_segments()?
        .rev()
        .find(|segment| !segment.is_empty())?;
    let bytes = percent_decode(segment)?;
    let name = String::from_utf8(bytes).ok()?;
    if name.is_empty() { None } else { Some(name) }
}

fn is_reserved_device(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches([' ', '.']);
    let upper = stem.to_ascii_uppercase();
    matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && upper.as_bytes()[3].is_ascii_digit()
            && upper.as_bytes()[3] != b'0')
}

fn limit_len(name: &str) -> String {
    const MAX: usize = 180;
    if name.len() <= MAX {
        return name.to_owned();
    }
    let ext = Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("");
    if !ext.is_empty() && ext.len() + 1 < MAX / 2 && name.len() > ext.len() + 1 {
        let keep = MAX - ext.len() - 1;
        let stem_len = name.len() - ext.len() - 1;
        let mut stem_end = keep.min(stem_len);
        while stem_end > 0 && !name.is_char_boundary(stem_end) {
            stem_end -= 1;
        }
        let stem = name[..stem_end].trim_end_matches([' ', '.']);
        if stem.is_empty() {
            truncate_chars(name, MAX)
        } else {
            format!("{stem}.{ext}")
        }
    } else {
        truncate_chars(name, MAX)
    }
}

fn truncate_chars(name: &str, max: usize) -> String {
    let mut end = max.min(name.len());
    while end > 0 && !name.is_char_boundary(end) {
        end -= 1;
    }
    name[..end].trim_end_matches([' ', '.']).to_owned()
}

fn split_params(header: &str) -> Vec<(String, String)> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escape = false;
    for ch in header.chars() {
        if escape {
            current.push(ch);
            escape = false;
            continue;
        }
        if ch == '\\' && in_quotes {
            escape = true;
            current.push(ch);
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            current.push(ch);
            continue;
        }
        if ch == ';' && !in_quotes {
            push_param(&mut parts, &current);
            current.clear();
            continue;
        }
        current.push(ch);
    }
    push_param(&mut parts, &current);
    parts
}

fn push_param(parts: &mut Vec<(String, String)>, raw: &str) {
    let Some((name, value)) = raw.split_once('=') else {
        return;
    };
    parts.push((name.trim().to_owned(), value.trim().to_owned()));
}

fn unquote(value: &str) -> String {
    let value = value.trim();
    if let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        inner.replace("\\\"", "\"").replace("\\\\", "\\")
    } else {
        value.to_owned()
    }
}

fn decode_ext_value(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_matches('"');
    let (charset, rest) = raw.split_once('\'')?;
    let (_, encoded) = rest.split_once('\'')?;
    let bytes = percent_decode(encoded)?;
    if charset.eq_ignore_ascii_case("utf-8")
        || charset.eq_ignore_ascii_case("utf8")
        || bytes.iter().all(|b| b.is_ascii())
    {
        String::from_utf8(bytes).ok()
    } else {
        Some(bytes.iter().map(|b| char::from(*b)).collect())
    }
}

fn percent_decode(input: &str) -> Option<Vec<u8>> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let high = hex_val(bytes[index + 1])?;
            let low = hex_val(bytes[index + 2])?;
            out.push((high << 4) | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    Some(out)
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_star_beats_filename() {
        let header = r#"attachment; filename="fallback.zip"; filename*=UTF-8''better%20name.zip"#;
        assert_eq!(
            filename_from_content_disposition(header).as_deref(),
            Some("better name.zip")
        );
    }

    #[test]
    fn decodes_the_rfc_5987_euro_example() {
        let header = "attachment; filename=\"EURO rates\"; filename*=utf-8''%e2%82%ac%20rates";
        assert_eq!(
            filename_from_content_disposition(header).as_deref(),
            Some("€ rates")
        );
    }

    #[test]
    fn decodes_latin1_and_falls_back_when_star_is_broken() {
        let latin = "attachment; filename*=iso-8859-1'en'%A3%20rates.zip";
        assert_eq!(
            filename_from_content_disposition(latin).as_deref(),
            Some("£ rates.zip")
        );
        let broken = r#"attachment; filename="ok.zip"; filename*=UTF-8''%ZZ"#;
        assert_eq!(
            filename_from_content_disposition(broken).as_deref(),
            Some("ok.zip")
        );
    }

    #[test]
    fn quoted_filename_keeps_semicolons_and_escapes() {
        assert_eq!(
            filename_from_content_disposition(r#"attachment; filename="semi;colon.zip""#)
                .as_deref(),
            Some("semi;colon.zip")
        );
        assert_eq!(
            filename_from_content_disposition(r#"attachment; filename="say \"hi\".zip""#)
                .as_deref(),
            Some("say \"hi\".zip")
        );
        assert_eq!(
            filename_from_content_disposition("inline; filename=plain.zip").as_deref(),
            Some("plain.zip")
        );
    }

    #[test]
    fn choose_order_is_disposition_then_url_then_hint() {
        let url = "http://cdn.example/mods/my%20mod.zip";
        assert_eq!(
            choose_filename(
                Some("attachment; filename*=UTF-8''na%C3%AFve.zip"),
                url,
                Some("hint.zip")
            ),
            "naïve.zip"
        );
        assert_eq!(choose_filename(None, url, Some("hint.zip")), "my mod.zip");
        assert_eq!(
            choose_filename(None, "http://cdn.example/", Some("hint.zip")),
            "hint.zip"
        );
        assert_eq!(
            choose_filename(None, "http://cdn.example/", None),
            "download"
        );
        assert_eq!(
            choose_filename(None, "http://cdn.example/", Some("  ")),
            "download"
        );
    }

    #[test]
    fn sanitizes_windows_names() {
        assert_eq!(
            sanitize_windows_filename(r"..\..\evil:name?.zip"),
            "evil_name_.zip"
        );
        assert_eq!(sanitize_windows_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_windows_filename("aux.TXT"), "_aux.TXT");
        assert_eq!(sanitize_windows_filename("com1.zip"), "_com1.zip");
        assert_eq!(sanitize_windows_filename("file."), "file");
        assert_eq!(sanitize_windows_filename("..."), "download");
        assert_eq!(
            sanitize_windows_filename("ok name (1).7z"),
            "ok name (1).7z"
        );
        assert_eq!(sanitize_windows_filename("a\u{0001}b"), "a_b");
    }

    #[test]
    fn truncates_long_names_and_keeps_a_short_extension() {
        let long = format!("{}{}", "a".repeat(200), ".zip");
        let sanitized = sanitize_windows_filename(&long);
        assert!(sanitized.len() <= 180, "{}", sanitized.len());
        assert!(sanitized.ends_with(".zip"), "{sanitized}");
    }
}
