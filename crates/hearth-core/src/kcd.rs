//! Kingdom Come: Deliverance II `mod.manifest` and `mod_order.txt`.
//!
//! The retail loader reads `Mods/<modid>/mod.manifest` and, when present,
//! `Mods/mod_order.txt` as a whitelist. The last listed mod wins a shared
//! file inside a `.pak`. Sources:
//! Warhorse's modding notes, snapshot in
//! <https://github.com/muyuanjin/kcd2-mod-docs> (KM-A-56, KM-A-3);
//! Vortex's writer in
//! <https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-kingdomcomedeliverance2/index.js>
//! (`serializeLoadOrder` joins enabled ids with `\n` and no trailing newline).
//!
//! The official template asks for letters and underscore only. Vortex's author
//! notes also reject digits. A 2026 community note (r/kingdomcome) says the
//! loader accepts lowercase letters, digits, and underscore, and that `<modid>`
//! wins when both `<modid>` and `<name>` are set. Hearth keeps digits so
//! `mod2` and `mod1` stay distinct.

use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Fields Hearth reads from `mod.manifest`. `id` is already sanitized.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModInfo {
    pub id: String,
    pub name: String,
    pub version: String,
}

/// Lowercase letters, digits, and underscore. Empty when nothing usable remains.
pub fn sanitize_mod_id(raw: &str) -> String {
    let mut out = String::new();
    let mut underscore = false;
    for ch in raw.chars() {
        let ch = ch.to_ascii_lowercase();
        if ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == '_' {
            if ch == '_' {
                if out.is_empty() || underscore {
                    continue;
                }
                underscore = true;
            } else {
                underscore = false;
            }
            out.push(ch);
            if out.len() == 64 {
                break;
            }
        } else if !out.is_empty() && !underscore {
            out.push('_');
            underscore = true;
        }
    }
    while out.ends_with('_') {
        out.pop();
    }
    out
}

/// `<modid>` when it sanitizes, otherwise `<name>`. `None` when neither does.
pub fn parse_manifest(text: &str) -> Option<ModInfo> {
    let text = strip_comments(text.trim_start_matches('\u{feff}'));
    let text = text.as_str();
    let modid = element(text, "modid").and_then(|value| {
        let id = sanitize_mod_id(&value);
        (!id.is_empty()).then_some(id)
    });
    let name = element(text, "name").unwrap_or_default();
    let name = unescape(&name);
    let id = modid.or_else(|| {
        let id = sanitize_mod_id(&name);
        (!id.is_empty()).then_some(id)
    })?;
    let version = element(text, "version").map(|value| unescape(&value)).unwrap_or_default();
    let display = if name.trim().is_empty() { id.clone() } else { name.trim().to_string() };
    Some(ModInfo { id, name: display, version })
}

/// Drop `<!-- ... -->` so a commented-out `<modid>` is not read as the real one.
/// An unclosed comment hides the rest of the file, as it does for an XML parser.
fn strip_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        match rest[start + 4..].find("-->") {
            Some(end) => rest = &rest[start + 4 + end + 3..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

pub fn read_manifest(path: &Path) -> Option<ModInfo> {
    let file = File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(256 * 1024 + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 256 * 1024 {
        return None;
    }
    parse_manifest(&decode_xml_bytes(&bytes))
}

/// UTF-8 manifest whose `<modid>` is `id`, or `None` when `text` does not parse
/// or the id is already that value. The loader ignores anything except
/// lowercase letters, digits, and underscore, so a folder rename alone leaves
/// the mod out of `mod_order.txt`. A name-only file gets a `<modid>` inserted.
/// Broken XML is left untouched.
pub fn normalized_manifest(text: &str, id: &str) -> Option<String> {
    let info = parse_manifest(text)?;
    if info.id != id {
        return None;
    }
    // Search where parse_manifest looked, then edit the original at the same offsets.
    let visible = blank_comments(text);
    if let Some((start, end)) = element_content_span(&visible, "modid") {
        if &text[start..end] == id {
            return None;
        }
        let mut out = String::with_capacity(text.len() + id.len());
        out.push_str(&text[..start]);
        out.push_str(id);
        out.push_str(&text[end..]);
        return Some(out);
    }
    if element(&visible, "name").unwrap_or_default() == id {
        return None;
    }
    Some(insert_modid(text, &visible, id))
}

/// `xml` with every comment replaced by spaces, byte for byte, so offsets
/// found here are valid in `xml`. Like `strip_comments`, an unclosed comment
/// hides the rest of the file.
fn blank_comments(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(start) = rest.find("<!--") {
        out.push_str(&rest[..start]);
        let len = rest[start + 4..].find("-->").map_or(rest.len() - start, |end| 4 + end + 3);
        out.extend(std::iter::repeat_n(' ', len));
        rest = &rest[start + len..];
    }
    out.push_str(rest);
    out
}

/// Manifests are XML. Editors save them as UTF-8, UTF-8 with a BOM, or UTF-16.
/// UTF-16 is also valid UTF-8 because of the embedded NULs, so it has to be
/// detected first or `<modid>` never matches and the folder name is used instead.
pub fn decode_xml_bytes(bytes: &[u8]) -> String {
    let (body, little_endian) = if let Some(body) = bytes.strip_prefix(b"\xff\xfe") {
        (body, true)
    } else if let Some(body) = bytes.strip_prefix(b"\xfe\xff") {
        (body, false)
    } else if bytes.starts_with(b"<\0") {
        (bytes, true)
    } else if bytes.starts_with(b"\0<") {
        (bytes, false)
    } else {
        let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
        return String::from_utf8_lossy(bytes).into_owned();
    };
    let (pairs, _) = body.as_chunks::<2>();
    let units: Vec<u16> = pairs
        .iter()
        .copied()
        .map(|pair| if little_endian { u16::from_le_bytes(pair) } else { u16::from_be_bytes(pair) })
        .collect();
    String::from_utf16_lossy(&units)
}

/// A manifest Hearth writes when an archive has `Data/*.pak` and no manifest.
/// Vortex does the same for `data`, `localization`, `engine`, and `mod.cfg`.
pub fn generated_manifest(id: &str, name: &str, version: &str) -> String {
    let encoding = if id.is_ascii() && name.is_ascii() && version.is_ascii() {
        "us-ascii"
    } else {
        "utf-8"
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"{encoding}\"?>\n\
         <kcd_mod>\n\
         \t<info>\n\
         \t\t<name>{}</name>\n\
         \t\t<modid>{id}</modid>\n\
         \t\t<description>Generated by Hearth because this archive had no mod.manifest.</description>\n\
         \t\t<author></author>\n\
         \t\t<version>{}</version>\n\
         \t\t<created_on></created_on>\n\
         \t\t<modifies_level>false</modifies_level>\n\
         \t</info>\n\
         </kcd_mod>\n",
        escape(name),
        escape(version),
    )
}

/// Active ids from `mod_order.txt`. Blank lines and `#` comments are ignored.
/// Vortex stores a disabled mod as `#id`; the game ignores that line too.
pub fn parse_order(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(token) = line.split_whitespace().next() else { continue };
        let id = sanitize_mod_id(token);
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        ids.push(id);
    }
    ids
}

/// Ids Vortex and players comment out as `#id`. A line with more than one
/// word is a prose comment, not a disabled mod. The game ignores both.
pub fn commented_ids(text: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    for line in text.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix('#') else { continue };
        let rest = rest.trim();
        if rest.is_empty() || rest.split_whitespace().nth(1).is_some() {
            continue;
        }
        let id = sanitize_mod_id(rest);
        if id.is_empty() || !seen.insert(id.clone()) {
            continue;
        }
        ids.push(id);
    }
    ids
}

/// `saved` is a drag order and wins. `on_disk` is the current `mod_order.txt`.
/// `hearth_owns_unedited` is true when the previous deploy wrote that file and
/// the player has not changed it since. `present` is workshop, then other local
/// mods, then enabled managed mods from low priority to high. `managed` is the
/// enabled managed ids inside `present`.
///
/// A file Hearth wrote is not a drag order: reading it back would freeze
/// priority changes. Non-managed ids stay in their file order, including ones
/// the scan did not see, and managed ids are appended in priority order.
/// `#id` stays disabled. A file Hearth does not own keeps its sequence, and
/// new ids are appended.
pub fn merge_load_order(
    saved: Option<&[String]>,
    on_disk: &str,
    hearth_owns_unedited: bool,
    present: &[String],
    managed: &[String],
    disabled: &[String],
) -> Vec<String> {
    if let Some(saved) = saved {
        return resolve_order(saved, present, disabled);
    }
    let mut skip = disabled.to_vec();
    skip.extend(commented_ids(on_disk));
    if !hearth_owns_unedited {
        let explicit = parse_order(on_disk);
        return resolve_order(&explicit, present, &skip);
    }
    let managed_set: HashSet<String> = managed.iter().map(|id| sanitize_mod_id(id)).filter(|id| !id.is_empty()).collect();
    let disabled_set: HashSet<String> = skip.iter().map(|id| id.to_ascii_lowercase()).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for id in parse_order(on_disk) {
        if managed_set.contains(&id) || disabled_set.contains(&id) || !seen.insert(id.clone()) {
            continue;
        }
        out.push(id);
    }
    for id in present {
        let id = sanitize_mod_id(id);
        if id.is_empty() || disabled_set.contains(&id) || !seen.insert(id.clone()) {
            continue;
        }
        out.push(id);
    }
    out
}

/// File body. `None` when there is nothing to write. No trailing newline, so
/// the bytes match Vortex's `join("\\n")` for this game.
pub fn order_text(ids: &[String]) -> Option<String> {
    if ids.is_empty() {
        None
    } else {
        Some(ids.join("\n"))
    }
}

/// `present` is workshop, then other local mods, then Hearth's mods from low
/// priority to high (the last entry wins). `explicit` is a saved drag order
/// or an existing file. Ids in `disabled` are left out. Anything else already
/// listed stays, so a whitelist does not drop a Workshop id Hearth did not
/// scan. New present ids are appended and therefore load last.
pub fn resolve_order(explicit: &[String], present: &[String], disabled: &[String]) -> Vec<String> {
    let disabled: HashSet<String> = disabled.iter().map(|id| id.to_ascii_lowercase()).collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    if !explicit.is_empty() {
        for id in explicit {
            push_id(&mut out, &mut seen, &disabled, id);
        }
    }
    for id in present {
        push_id(&mut out, &mut seen, &disabled, id);
    }
    out
}

fn push_id(out: &mut Vec<String>, seen: &mut HashSet<String>, disabled: &HashSet<String>, id: &str) {
    let id = sanitize_mod_id(id);
    if id.is_empty() || disabled.contains(&id) || !seen.insert(id.clone()) {
        return;
    }
    out.push(id);
}

/// `visible` is `text` with its comments blanked, so a commented-out
/// `</info>` is not the insertion point.
fn insert_modid(text: &str, visible: &str, id: &str) -> String {
    let snippet = format!("<modid>{id}</modid>");
    let lower = visible.to_ascii_lowercase();
    let at = lower.rfind("</info>").or_else(|| lower.rfind("</kcd_mod>"));
    let Some(at) = at else {
        return format!("{text}{snippet}");
    };
    let mut out = String::with_capacity(text.len() + snippet.len());
    out.push_str(&text[..at]);
    out.push_str(&snippet);
    out.push_str(&text[at..]);
    out
}

fn element_content_span(xml: &str, tag: &str) -> Option<(usize, usize)> {
    let lower = xml.to_ascii_lowercase();
    let open = format!("<{tag}");
    let mut search = 0;
    while let Some(rel) = lower[search..].find(&open) {
        let start = search + rel;
        let after = start + open.len();
        let boundary = lower.as_bytes().get(after).copied();
        if !matches!(boundary, Some(b'>' | b' ' | b'/' | b'\t' | b'\r' | b'\n')) {
            search = after;
            continue;
        }
        let close_at = after + lower[after..].find('>')?;
        if lower.as_bytes().get(close_at.wrapping_sub(1)) == Some(&b'/') {
            search = close_at + 1;
            continue;
        }
        let content = close_at + 1;
        let end_tag = format!("</{tag}>");
        let end = content + lower[content..].find(&end_tag)?;
        return Some((content, end));
    }
    None
}

fn element(xml: &str, tag: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let open = format!("<{tag}");
    let mut search = 0;
    while let Some(rel) = lower[search..].find(&open) {
        let start = search + rel;
        let after = start + open.len();
        let boundary = lower.as_bytes().get(after).copied();
        if !matches!(boundary, Some(b'>' | b' ' | b'/' | b'\t' | b'\r' | b'\n')) {
            search = after;
            continue;
        }
        let close_at = after + lower[after..].find('>')?;
        if lower.as_bytes().get(close_at.wrapping_sub(1)) == Some(&b'/') {
            return Some(String::new());
        }
        let content = close_at + 1;
        let end_tag = format!("</{tag}>");
        let end = content + lower[content..].find(&end_tag)?;
        return Some(xml[content..end].trim().to_string());
    }
    None
}

/// Decode the five named XML entities and `&#NN;` / `&#xHH;`, in one pass so
/// `&amp;lt;` stays `&lt;`. Anything unrecognised is kept as written.
fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.find(';').filter(|&end| end <= 10).and_then(|end| {
            let ch = match &rest[1..end] {
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "amp" => '&',
                num => {
                    let code = match num.strip_prefix("#x").or_else(|| num.strip_prefix("#X")) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.strip_prefix('#')?.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((ch, end))
        });
        match decoded {
            Some((ch, end)) => {
                out.push(ch);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_ignores_comments_and_sanitizes_ids() {
        let xml = "\u{feff}<kcd_mod><info><!-- <modid>wrong</modid> --><modid>_mod__2</modid><name>A &#38; B</name></info></kcd_mod>";
        let info = parse_manifest(xml).unwrap();
        // Ids are sanitized (see `sanitize_mod_id`), and the commented id is ignored.
        assert_eq!(info.id, "mod_2");
        assert_eq!(info.name, "A & B");
        assert_eq!(unescape("&#x17D;&amp;lt; &bogus; & &#xZZ;"), "Ž&lt; &bogus; & &#xZZ;");
        // A path-like id can never escape `Mods/`.
        assert_eq!(parse_manifest("<kcd_mod><info><modid>../bad</modid><name>Fallback</name></info></kcd_mod>").unwrap().id, "bad");
        // An unclosed comment hides everything after it.
        assert!(parse_manifest("<kcd_mod><info><!-- <modid>gone</modid></info></kcd_mod>").is_none());
    }

    #[test]
    fn normalizing_rewrites_the_real_modid_not_a_commented_one() {
        let text = "<kcd_mod><info><!-- <modid>old</modid> --><name>Žlutý</name><modid>My Mod</modid></info></kcd_mod>";
        assert_eq!(
            normalized_manifest(text, "my_mod").unwrap(),
            "<kcd_mod><info><!-- <modid>old</modid> --><name>Žlutý</name><modid>my_mod</modid></info></kcd_mod>"
        );
        // A name-only manifest gets its <modid> before the real </info>.
        let name_only = "<kcd_mod><info><name>My Mod</name></info><!-- </info> --></kcd_mod>";
        assert_eq!(
            normalized_manifest(name_only, "my_mod").unwrap(),
            "<kcd_mod><info><name>My Mod</name><modid>my_mod</modid></info><!-- </info> --></kcd_mod>"
        );
        // A commented <name> that already equals the id doesn't stop the insert.
        let commented_name = "<kcd_mod><info><!-- <name>my_mod</name> --><name>My Mod</name></info></kcd_mod>";
        assert!(normalized_manifest(commented_name, "my_mod").unwrap().contains("<modid>my_mod</modid>"));
        assert_eq!(blank_comments("a<!--é-->b<!--x"), format!("a{}b{}", " ".repeat(9), " ".repeat(5)));
    }

    #[test]
    fn reads_utf16_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mod.manifest");
        let xml = "<?xml version=\"1.0\" encoding=\"UTF-16\"?><kcd_mod><info><modid>mod2</modid><name>Žlutý</name></info></kcd_mod>";
        let bytes: Vec<_> = [0xfeff].into_iter().chain(xml.encode_utf16()).flat_map(u16::to_le_bytes).collect();
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read_manifest(&path).unwrap().name, "Žlutý");
    }

    #[test]
    fn order_sanitizes_ids_and_handles_windows_bom_and_crlf() {
        assert_eq!(parse_order("\u{feff}_one__two\r\n#disabled\r\n../bad\r\nnext\r\n"), ["one_two", "bad", "next"]);
    }

    #[test]
    fn parses_the_official_shape_and_prefers_modid() {
        let text = r#"<?xml version="1.0" encoding="us-ascii"?>
<kcd_mod>
  <info>
    <name>Human-readable mod name</name>
    <modid>mod2_name</modid>
    <description></description>
    <author></author>
    <version>1.2.3</version>
    <created_on></created_on>
    <modifies_level>false</modifies_level>
  </info>
</kcd_mod>"#;
        let info = parse_manifest(text).unwrap();
        assert_eq!(info.id, "mod2_name");
        assert_eq!(info.name, "Human-readable mod name");
        assert_eq!(info.version, "1.2.3");
    }

    #[test]
    fn falls_back_to_name_and_keeps_digits() {
        let info = parse_manifest("<info><name>Town Square 2</name></info>").unwrap();
        assert_eq!(info.id, "town_square_2");
        assert!(parse_manifest("<info><author>only</author></info>").is_none());
        assert_eq!(sanitize_mod_id("Foo.Bar!!"), "foo_bar");
        assert_eq!(sanitize_mod_id("___"), "");
    }

    #[test]
    fn generated_manifest_round_trips() {
        let text = generated_manifest("loose_pak", "Loose & Pak", "1.0");
        let info = parse_manifest(&text).unwrap();
        assert_eq!(info.id, "loose_pak");
        assert_eq!(info.name, "Loose & Pak");
        assert_eq!(info.version, "1.0");
    }

    #[test]
    fn order_file_keeps_unknown_ids_and_appends_new_ones() {
        let present = ["tourist_mod".into(), "loose".into()];
        let explicit = parse_order("# comment\nworkshop_example\n#disabled_mod\ntourist_mod\n");
        let order = resolve_order(&explicit, &present, &["disabled_mod".into()]);
        assert_eq!(order, ["workshop_example", "tourist_mod", "loose"]);
        assert_eq!(order_text(&order).unwrap(), "workshop_example\ntourist_mod\nloose");
        assert!(order_text(&[]).is_none());
        let fresh = resolve_order(&[], &present, &[]);
        assert_eq!(fresh, ["tourist_mod", "loose"]);
    }

    #[test]
    fn a_file_hearth_wrote_does_not_freeze_priority() {
        let on_disk = "workshop_example\nunknown_mod\ntourist_mod\nloose";
        let present = vec!["workshop_example".into(), "loose".into(), "tourist_mod".into()];
        let managed = vec!["loose".into(), "tourist_mod".into()];
        let order = merge_load_order(None, on_disk, true, &present, &managed, &[]);
        assert_eq!(order, ["workshop_example", "unknown_mod", "loose", "tourist_mod"]);
        let hidden = merge_load_order(
            None,
            "alpha\n#beta\nmanaged_old\n",
            true,
            &["alpha".into(), "managed_new".into(), "beta".into()],
            &["managed_old".into(), "managed_new".into()],
            &[],
        );
        assert_eq!(hidden, ["alpha", "managed_new"]);
    }

    #[test]
    fn commented_ids_stay_out_of_the_whitelist() {
        let on_disk = "alpha\n#beta\n# gamma\n# this is a note\n";
        let present = vec!["alpha".into(), "beta".into(), "gamma".into(), "note".into()];
        let order = merge_load_order(None, on_disk, false, &present, &[], &[]);
        assert_eq!(order, ["alpha", "note"]);
    }

    #[test]
    fn a_user_written_file_keeps_its_sequence() {
        let on_disk = "loose\ntourist_mod";
        let present = vec!["tourist_mod".into(), "loose".into()];
        let managed = vec!["tourist_mod".into(), "loose".into()];
        let order = merge_load_order(None, on_disk, false, &present, &managed, &[]);
        assert_eq!(order, ["loose", "tourist_mod"]);
        let dragged = vec!["loose".into(), "workshop_example".into(), "tourist_mod".into()];
        let saved = merge_load_order(Some(&dragged), "tourist_mod\nloose\nworkshop_example", true, &present, &managed, &[]);
        assert_eq!(saved, dragged);
    }
}
