//! The SMAPI manifest fields used by both installation and health checks.
//! https://stardewvalleywiki.com/Modding:Modder_Guide/APIs/Manifest

use serde_json::Value;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

pub struct SmapiManifest {
    pub id: String,
    pub name: String,
    pub required: Vec<String>,
}

impl SmapiManifest {
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut text = String::new();
        File::open(path)?
            .take(256 * 1024 + 1)
            .read_to_string(&mut text)?;
        if text.len() > 256 * 1024 {
            return Err(invalid("manifest is too large"));
        }
        let text = text.trim_start_matches('\u{feff}');
        // SMAPI's JSON reader accepts comments and trailing commas.
        let doc: Value = serde_json::from_str(text).or_else(|_| {
            // Bound recursive work in the tolerant parser as well.
            if text
                .bytes()
                .filter(|byte| matches!(byte, b'{' | b'['))
                .count()
                > 512
            {
                Err(invalid("manifest contains too many objects"))
            } else {
                json5::from_str(text).map_err(|_| invalid("invalid manifest JSON"))
            }
        })?;
        let id = string(&doc, "UniqueID").ok_or_else(|| invalid("manifest has no UniqueID"))?;
        let name = string(&doc, "Name").unwrap_or(id);
        let mut required = Vec::new();
        if let Some(dependencies) = member(&doc, "Dependencies").and_then(Value::as_array) {
            for dependency in dependencies {
                if member(dependency, "IsRequired")
                    .and_then(Value::as_bool)
                    .unwrap_or(true)
                    && let Some(id) = string(dependency, "UniqueID")
                {
                    required.push(id.to_owned());
                }
            }
        }
        if let Some(pack) = member(&doc, "ContentPackFor")
            && let Some(id) = string(pack, "UniqueID")
        {
            required.push(id.into());
        }
        required.sort_by_key(|name| name.to_ascii_lowercase());
        required.dedup_by(|left, right| left.eq_ignore_ascii_case(right));
        Ok(Self {
            id: id.into(),
            name: name.into(),
            required,
        })
    }
}

fn member<'a>(value: &'a Value, name: &str) -> Option<&'a Value> {
    value
        .as_object()?
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value))
}

fn string<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    member(value, name)?
        .as_str()
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn invalid(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}
