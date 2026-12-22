//! Small KeyValues parser for Steam `libraryfolders.vdf` and `appmanifest_*.acf`.
//!
//! Both files are the same text format. Strings are quoted and `\\` is one
//! backslash, which is how Steam writes Windows paths.

use std::fmt;

/// One KeyValues node. Objects keep source order and duplicate keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VdfValue {
    String(String),
    Object(Vec<(String, VdfValue)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VdfError {
    pub position: usize,
    pub message: String,
}

impl fmt::Display for VdfError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid VDF at byte {}: {}", self.position, self.message)
    }
}

impl std::error::Error for VdfError {}

const MAX_DEPTH: u32 = 64;

impl VdfValue {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            Self::Object(_) => None,
        }
    }

    pub(crate) fn get_ignore_ascii_case(&self, key: &str) -> Option<&VdfValue> {
        let Self::Object(pairs) = self else {
            return None;
        };
        pairs
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, value)| value)
    }
}

pub(crate) fn parse(input: &str) -> Result<VdfValue, VdfError> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut parser = Parser { src: input, pos: 0 };
    parser.skip();
    let mut pairs = Vec::new();
    while !parser.eof() {
        if parser.peek() == Some('}') {
            return Err(parser.error("unexpected '}'"));
        }
        let key = parser.parse_string()?;
        let value = parser.parse_value(0)?;
        pairs.push((key, value));
        parser.skip();
    }
    Ok(VdfValue::Object(pairs))
}

/// Paths from a `libraryfolders` document. Accepts the current numbered-object
/// shape and the older `"1" "D:\\SteamLibrary"` shape.
pub(crate) fn library_paths(doc: &VdfValue) -> Vec<String> {
    let root = doc.get_ignore_ascii_case("libraryfolders").unwrap_or(doc);
    let VdfValue::Object(pairs) = root else {
        return Vec::new();
    };
    let mut paths = Vec::new();
    for (key, value) in pairs {
        if is_metadata_key(key) {
            continue;
        }
        match value {
            VdfValue::String(text) => {
                if !text.is_empty() && (key_is_index(key) || looks_like_path(text)) {
                    paths.push(text.clone());
                }
            }
            VdfValue::Object(_) => {
                if let Some(path) = value
                    .get_ignore_ascii_case("path")
                    .and_then(VdfValue::as_str)
                    && !path.is_empty()
                {
                    paths.push(path.to_string());
                }
            }
        }
    }
    paths
}

/// `installdir` from an appmanifest, when it is a single folder name.
pub(crate) fn acf_install_dir(doc: &VdfValue) -> Option<String> {
    let app = doc.get_ignore_ascii_case("appstate")?;
    let dir = app.get_ignore_ascii_case("installdir")?.as_str()?.trim();
    if dir.is_empty() || dir == "." || dir == ".." {
        return None;
    }
    if dir.contains(['\\', '/', '\0']) {
        return None;
    }
    Some(dir.to_string())
}

/// The game's name and app id from an appmanifest.
pub(crate) fn acf_title(doc: &VdfValue) -> Option<(String, u32)> {
    let app = doc.get_ignore_ascii_case("appstate")?;
    let text = |key: &str| app.get_ignore_ascii_case(key).and_then(VdfValue::as_str).map(str::trim);
    Some((text("name").filter(|name| !name.is_empty())?.to_string(), text("appid")?.parse().ok()?))
}

fn is_metadata_key(key: &str) -> bool {
    matches!(
        key.to_ascii_lowercase().as_str(),
        "timenextstatsreport"
            | "contentstatsid"
            | "contentid"
            | "label"
            | "totalsize"
            | "update_clean_bytes_tally"
            | "time_last_update_verified"
            | "apps"
    )
}

fn key_is_index(key: &str) -> bool {
    !key.is_empty() && key.bytes().all(|byte| byte.is_ascii_digit())
}

fn looks_like_path(text: &str) -> bool {
    text.contains(['\\', '/', ':'])
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn error(&self, message: impl Into<String>) -> VdfError {
        VdfError {
            position: self.pos,
            message: message.into(),
        }
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.pos += next.len_utf8();
        Some(next)
    }

    fn skip(&mut self) {
        loop {
            self.skip_ws();
            if self.rest().starts_with("//") {
                self.skip_line();
                continue;
            }
            break;
        }
    }

    fn skip_ws(&mut self) {
        while self.peek().is_some_and(char::is_whitespace) {
            self.bump();
        }
    }

    fn skip_line(&mut self) {
        while let Some(next) = self.peek() {
            self.bump();
            if next == '\n' {
                break;
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, VdfError> {
        self.skip();
        match self.peek() {
            Some('"') => {
                self.bump();
                let mut out = String::new();
                loop {
                    match self.bump() {
                        None => return Err(self.error("unterminated string")),
                        Some('"') => return Ok(out),
                        Some('\\') => {
                            let escaped = self
                                .bump()
                                .ok_or_else(|| self.error("unterminated escape"))?;
                            out.push(match escaped {
                                '\\' => '\\',
                                '"' => '"',
                                'n' => '\n',
                                'r' => '\r',
                                't' => '\t',
                                other => other,
                            });
                        }
                        Some(ch) => out.push(ch),
                    }
                }
            }
            Some(_) => {
                let start = self.pos;
                while let Some(ch) = self.peek() {
                    if ch.is_whitespace() || matches!(ch, '{' | '}' | '"') {
                        break;
                    }
                    self.bump();
                }
                if self.pos == start {
                    return Err(self.error("expected string"));
                }
                Ok(self.src[start..self.pos].to_string())
            }
            None => Err(self.error("expected string")),
        }
    }

    fn parse_value(&mut self, depth: u32) -> Result<VdfValue, VdfError> {
        if depth > MAX_DEPTH {
            return Err(self.error("nesting too deep"));
        }
        self.skip();
        if self.peek() == Some('{') {
            self.bump();
            let mut pairs = Vec::new();
            loop {
                self.skip();
                if self.eof() {
                    return Err(self.error("unclosed object"));
                }
                if self.peek() == Some('}') {
                    self.bump();
                    return Ok(VdfValue::Object(pairs));
                }
                let key = self.parse_string()?;
                let value = self.parse_value(depth + 1)?;
                pairs.push((key, value));
            }
        } else {
            Ok(VdfValue::String(self.parse_string()?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Current libraryfolders.vdf: numbered objects, escaped backslashes, an
    /// apostrophe, and an apps map that must not be treated as a library.
    const NEW_LIBRARIES: &str = r#""libraryfolders"
{
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"contentid"		"1234567890"
		"totalsize"		"0"
		"apps"
		{
			"228980"		"111"
			"489830"		"222"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"apps"
		{
			"377160"		"42"
		}
	}
	"2"
	{
		"path"		"E:\\Games\\Bob's Library"
	}
}"#;

    /// Pre-2021 libraryfolders.vdf. Numeric keys are paths. The stats values
    /// are not.
    const OLD_LIBRARIES: &str = r#""LibraryFolders"
{
	"TimeNextStatsReport"		"1640000000"
	"ContentStatsID"		"-1234567890123456789"
	"1"		"D:\\SteamLibrary"
	"2"		"E:\\Games\\Steam"
}"#;

    /// Realistic appmanifest, including inline depot braces Steam writes.
    const APPMANIFEST: &str = r#""AppState"
{
	"appid"		"489830"
	"Universe"		"1"
	"name"		"The Elder Scrolls V: Skyrim Special Edition"
	"StateFlags"		"4"
	"installdir"		"Skyrim Special Edition"
	"LastUpdated"		"1700000000"
	"InstalledDepots"
	{
		"489831"
		{
			"manifest"		"123"
			"size"		"456"
		}
		"7" { "manifest" "m7" "size" "1" }
	}
	"UserConfig"
	{
		"language"		"english"
	}
}"#;

    #[test]
    fn new_libraryfolders_keeps_escaped_paths() {
        let doc = parse(NEW_LIBRARIES).unwrap();
        assert_eq!(
            library_paths(&doc),
            vec![
                r"C:\Program Files (x86)\Steam",
                r"D:\SteamLibrary",
                r"E:\Games\Bob's Library",
            ]
        );
    }

    #[test]
    fn old_libraryfolders_ignores_metadata() {
        let doc = parse(OLD_LIBRARIES).unwrap();
        assert_eq!(
            library_paths(&doc),
            vec![r"D:\SteamLibrary", r"E:\Games\Steam"]
        );
    }

    #[test]
    fn appmanifest_installdir_ignores_depots() {
        let doc = parse(APPMANIFEST).unwrap();
        assert_eq!(
            acf_install_dir(&doc).as_deref(),
            Some("Skyrim Special Edition")
        );
    }

    #[test]
    fn escapes_quotes_and_rejects_junk() {
        let doc = parse(r#""say" "hello \"world\"""#).unwrap();
        assert_eq!(
            doc.get_ignore_ascii_case("say").and_then(VdfValue::as_str),
            Some("hello \"world\"")
        );
        assert!(parse(r#""key""#).is_err());
        assert!(parse(r#""key" {"#).is_err());
        assert!(parse("{{{{").is_err());
        assert!(
            parse("")
                .unwrap()
                .get_ignore_ascii_case("missing")
                .is_none()
        );
    }

    #[test]
    fn rejects_installdir_with_a_slash() {
        let doc = parse("\"AppState\" { \"installdir\" \"..\\\\Skyrim\" }").unwrap();
        assert_eq!(acf_install_dir(&doc), None);
    }
}
