//! Save header parsers.
//!
//! Formats, checked against each other:
//! - UESP, *Skyrim Mod:Save File Format* and *Oblivion Mod:Save File Format*.
//! - Wrye Bash `Mopy/bash/bosh/save_headers.py` (Skyrim, Fallout 3/NV/4,
//!   Oblivion, Starfield `BCPS`, Oblivion Remastered filenames). The `u16`
//!   string length is a byte count of UTF-8, matching MO2 `gamebryosavegame.cpp`.
//! - UESP lists the Skyrim magic as `char[13]` `"TESV_SAVEGAME"` with no
//!   trailing NUL, so `headerSize` begins at offset `0x0D`. Sharlikran's note
//!   on wrye-bash issue 330 reads those same 13 bytes and then the size.
//!   Wrye Bash uses `save_magic = b'TESV_SAVEGAME'` (13 bytes). A file that
//!   also stores a C-string NUL is accepted when the header size that follows
//!   it matches; a 12-byte prefix is not this magic.
//! - Nexus-Mods/StarfieldSaveTool `SFS.bt` for the `BCPS` zlib chunks.
//! - Fallout 4's `FO4_SAVEGAME` header follows the Skyrim shape (SirTony's
//!   public notes and Wrye's `Fallout4SaveHeader`); it has no compression field.
//!
//! A header that ends early returns [`SaveError`]. Once the player fields are
//! in hand, a broken screenshot or plugin table still yields those fields.

use crate::SaveError;
use crate::SaveKind;
use crate::read::R;
use flate2::read::ZlibDecoder;
use std::io::Read;

const MAX_SHOT_BYTES: u64 = 8_000_000;
const MAX_DIMENSION: u32 = 8_192;
const MAX_PLUGINS: usize = 4_096;
const MAX_INFLATE: usize = 16 * 1024 * 1024;

#[derive(Debug)]
pub struct Shot {
    pub width: u32,
    pub height: u32,
    pub bpp: usize,
    pub pixels: Vec<u8>,
}

#[derive(Debug)]
pub struct Parsed {
    pub character: String,
    pub level: u32,
    pub location: String,
    pub play_raw: String,
    pub saved_at: Option<i64>,
    pub plugins: Vec<String>,
    pub shot: Option<Shot>,
}

pub fn parse(kind: SaveKind, bytes: &[u8]) -> Result<Parsed, SaveError> {
    match kind {
        SaveKind::SkyrimLe => parse_skyrim(bytes, false),
        SaveKind::SkyrimSe => parse_skyrim(bytes, true),
        SaveKind::Fallout4 => parse_fallout4(bytes),
        SaveKind::Fallout3 => parse_fallout3(bytes, false),
        SaveKind::FalloutNv => parse_fallout3(bytes, true),
        SaveKind::Oblivion => parse_oblivion(bytes),
        SaveKind::Starfield => parse_starfield(bytes),
        SaveKind::OblivionRemastered => Err(SaveError::Magic),
    }
}

pub fn filetime_to_unix(filetime: u64) -> Option<i64> {
    if filetime == 0 {
        return None;
    }
    const TICKS: u64 = 10_000_000;
    const EPOCH_DIFF: u64 = 11_644_473_600;
    let seconds = filetime / TICKS;
    seconds.checked_sub(EPOCH_DIFF).and_then(|s| i64::try_from(s).ok())
}

fn parse_skyrim(bytes: &[u8], se: bool) -> Result<Parsed, SaveError> {
    // `TESV_SAVEGAME` is 13 bytes. Try a trailing NUL (headerSize at offset 14)
    // only when that longer header's size field agrees, then the UESP layout.
    if bytes.len() >= 14 && bytes.starts_with(b"TESV_SAVEGAME\0") && let Ok(parsed) = parse_skyrim_magic(bytes, 14, se) {
        return Ok(parsed);
    }
    if bytes.starts_with(b"TESV_SAVEGAME") {
        return parse_skyrim_magic(bytes, 13, se);
    }
    Err(SaveError::Magic)
}

fn parse_skyrim_magic(bytes: &[u8], magic_len: usize, se: bool) -> Result<Parsed, SaveError> {
    let mut reader = R::new(bytes);
    reader.take(magic_len)?;
    let header_size = reader.u32()? as usize;
    let start = reader.pos;
    let version = reader.u32()?;
    let _save_number = reader.u32()?;
    let character = reader.wstr()?;
    let level = reader.u32()?;
    let location = reader.wstr()?;
    let play_raw = reader.wstr()?;
    let _race = reader.wstr()?;
    let _sex = reader.u16()?;
    let _exp = reader.f32()?;
    let _level_exp = reader.f32()?;
    let saved_at = filetime_to_unix(reader.u64()?);
    let width = reader.u32()?;
    let height = reader.u32()?;
    // SE stores the compression type inside headerSize. LE does not.
    let compression = if se { reader.u16()? } else { 0 };
    if reader.pos.saturating_sub(start) != header_size || version > 10_000 {
        return Err(SaveError::Bad("Skyrim header size does not match".into()));
    }
    let player = Parsed {
        character,
        level,
        location,
        play_raw,
        saved_at,
        plugins: Vec::new(),
        shot: None,
    };
    let bpp = if se { 4 } else { 3 };
    let Some(shot) = read_shot(&mut reader, width, height, bpp) else {
        return Ok(player);
    };
    if se && compression != 0 {
        let Some(plain) = inflate_block(&mut reader, compression) else {
            return Ok(with_shot(player, shot));
        };
        return Ok(finish_skyrim(player, shot, &plain, se));
    }
    Ok(finish_skyrim_reader(player, shot, &mut reader, se))
}

fn finish_skyrim(player: Parsed, shot: Shot, plain: &[u8], se: bool) -> Parsed {
    let mut reader = R::new(plain);
    finish_skyrim_reader(player, shot, &mut reader, se)
}

fn finish_skyrim_reader(mut player: Parsed, shot: Shot, reader: &mut R<'_>, se: bool) -> Parsed {
    player.shot = Some(shot);
    let Ok(form_version) = reader.u8() else {
        return player;
    };
    let light = se && form_version >= 78;
    player.plugins = read_plugin_block(reader, 4, light, false);
    player
}

fn with_shot(mut player: Parsed, shot: Shot) -> Parsed {
    player.shot = Some(shot);
    player
}

fn parse_fallout4(bytes: &[u8]) -> Result<Parsed, SaveError> {
    let mut reader = R::new(bytes);
    reader.expect(b"FO4_SAVEGAME")?;
    let header_size = reader.u32()? as usize;
    let start = reader.pos;
    let version = reader.u32()?;
    let _save_number = reader.u32()?;
    let character = reader.wstr()?;
    let level = reader.u32()?;
    let location = reader.wstr()?;
    let play_raw = reader.wstr()?;
    let _race = reader.wstr()?;
    let _sex = reader.u16()?;
    let _exp = reader.f32()?;
    let _level_exp = reader.f32()?;
    let saved_at = filetime_to_unix(reader.u64()?);
    let width = reader.u32()?;
    let height = reader.u32()?;
    if reader.pos.saturating_sub(start) != header_size {
        return Err(SaveError::Bad("Fallout 4 header size does not match".into()));
    }
    let mut player = Parsed { character, level, location, play_raw, saved_at, plugins: Vec::new(), shot: None };
    let Some(shot) = read_shot(&mut reader, width, height, 4) else {
        return Ok(player);
    };
    player.shot = Some(shot);
    let Ok(form_version) = reader.u8() else {
        return Ok(player);
    };
    if reader.wstr().is_err() {
        return Ok(player);
    }
    let light = version == 15 && form_version >= 68;
    player.plugins = read_plugin_block(&mut reader, 4, light, false);
    Ok(player)
}

fn parse_fallout3(bytes: &[u8], new_vegas: bool) -> Result<Parsed, SaveError> {
    let mut reader = R::new(bytes);
    reader.expect(b"FO3SAVEGAME")?;
    let _header_size = reader.u32()?;
    let _version = reader.delim_u32()?;
    if new_vegas {
        // 64-byte language plus the following separator byte (`64sc` in Wrye).
        reader.take(65)?;
    }
    let width = reader.delim_u32()?;
    let height = reader.delim_u32()?;
    let _save_number = reader.delim_u32()?;
    let character = reader.delim_wstr()?;
    if new_vegas {
        let _nickname = reader.delim_wstr()?;
    }
    let level = reader.delim_u32()?;
    let location = reader.delim_wstr()?;
    let play_raw = reader.delim_wstr()?;
    let mut player = Parsed {
        character,
        level,
        location,
        play_raw,
        saved_at: None,
        plugins: Vec::new(),
        shot: None,
    };
    let Some(shot) = read_shot(&mut reader, width, height, 3) else {
        return Ok(player);
    };
    player.shot = Some(shot);
    let marker = reader.u8().unwrap_or(0);
    let expected = if new_vegas { 0x1B } else { 0x15 };
    if marker != expected {
        return Ok(player);
    }
    let _list_size = reader.u32().unwrap_or(0);
    player.plugins = read_delimited_plugins(&mut reader);
    Ok(player)
}

fn parse_oblivion(bytes: &[u8]) -> Result<Parsed, SaveError> {
    let mut reader = R::new(bytes);
    reader.expect(b"TES4SAVEGAME")?;
    let _major = reader.u8()?;
    let _minor = reader.u8()?;
    reader.take(16)?; // exe SYSTEMTIME
    let _header_version = reader.u32()?;
    let _header_size = reader.u32()?;
    let _save_number = reader.u32()?;
    let character = reader.str8()?;
    let level = u32::from(reader.u16()?);
    let location = reader.str8()?;
    let _game_days = reader.f32()?;
    let game_ticks = reader.u32()?;
    reader.take(16)?; // screenshot SYSTEMTIME
    let _shot_size = reader.u32()?;
    let width = reader.u32()?;
    let height = reader.u32()?;
    let play_raw = ticks_hms(game_ticks);
    let mut player = Parsed {
        character,
        level,
        location,
        play_raw,
        saved_at: None,
        plugins: Vec::new(),
        shot: None,
    };
    let Some(shot) = read_shot(&mut reader, width, height, 3) else {
        return Ok(player);
    };
    player.shot = Some(shot);
    let Ok(count) = reader.u8() else {
        return Ok(player);
    };
    let count = usize::from(count).min(MAX_PLUGINS);
    for _ in 0..count {
        match reader.str8() {
            Ok(name) if !name.is_empty() => player.plugins.push(name),
            _ => break,
        }
    }
    Ok(player)
}

fn parse_starfield(bytes: &[u8]) -> Result<Parsed, SaveError> {
    let owned;
    let payload: &[u8] = if bytes.starts_with(b"BCPS") {
        owned = unwrap_bcps(bytes)?;
        &owned
    } else if bytes.starts_with(b"SFS_SAVEGAME") {
        bytes
    } else if let Some(index) = find_subsequence(bytes, b"SFS_SAVEGAME") {
        &bytes[index..]
    } else {
        return Err(SaveError::Magic);
    };
    parse_sfs(payload)
}

fn parse_sfs(bytes: &[u8]) -> Result<Parsed, SaveError> {
    let mut reader = R::new(bytes);
    reader.expect(b"SFS_SAVEGAME")?;
    let header_size = reader.u32()? as usize;
    let start = reader.pos;
    let _engine = reader.u32()?;
    let _save_version = reader.u8()?;
    let _save_number = reader.u32()?;
    let character = reader.wstr()?;
    let level = reader.u32()?;
    let location = reader.wstr()?;
    let play_raw = reader.wstr()?;
    let _race = reader.wstr()?;
    let _sex = reader.u16()?;
    let _exp = reader.f32()?;
    let _level_exp = reader.f32()?;
    let saved_at = filetime_to_unix(reader.u64()?);
    let _unknown = reader.u32()?;
    reader.take(8)?;
    if reader.pos.saturating_sub(start) != header_size {
        return Err(SaveError::Bad("Starfield header size does not match".into()));
    }
    let mut player = Parsed { character, level, location, play_raw, saved_at, plugins: Vec::new(), shot: None };
    let Ok(form_version) = reader.u8() else {
        return Ok(player);
    };
    if reader.wstr().is_err() || reader.wstr().is_err() {
        return Ok(player);
    }
    player.plugins = read_starfield_plugins(&mut reader, form_version);
    Ok(player)
}

fn read_starfield_plugins(reader: &mut R<'_>, form_version: u8) -> Vec<String> {
    let Ok(info_size) = reader.u16() else {
        return Vec::new();
    };
    let start = reader.pos;
    let end = start.saturating_add(usize::from(info_size)).min(reader.remaining() + reader.pos);
    // Two unknown bytes sit inside pluginInfoSize, ahead of the count.
    if reader.u8().is_err() || reader.u8().is_err() {
        return Vec::new();
    }
    let Ok(count) = reader.u8() else {
        return Vec::new();
    };
    let mut plugins = Vec::new();
    for _ in 0..usize::from(count).min(MAX_PLUGINS) {
        if reader.pos >= end {
            break;
        }
        let Ok(name) = read_starfield_plugin(reader, form_version, end) else {
            break;
        };
        if !name.is_empty() {
            plugins.push(name);
        }
    }
    plugins
}

fn read_starfield_plugin(reader: &mut R<'_>, form_version: u8, end: usize) -> Result<String, SaveError> {
    let name = reader.wstr()?;
    if form_version < 122 || reader.pos >= end {
        return Ok(name);
    }
    let extra = if form_version >= 140 {
        reader.u8()? != 0
    } else {
        !STARFIELD_CORE.iter().any(|core| name.eq_ignore_ascii_case(core))
    };
    if extra {
        for _ in 0..3 {
            if reader.pos >= end {
                break;
            }
            reader.wstr()?;
        }
        if reader.pos < end {
            let _achievement = reader.u8()?;
        }
    }
    Ok(name)
}

const STARFIELD_CORE: &[&str] = &[
    "starfield.esm",
    "constellation.esm",
    "oldmars.esm",
    "blueprintships-starfield.esm",
    "sfbgs003.esm",
    "sfbgs006.esm",
    "sfbgs007.esm",
    "sfbgs008.esm",
];

fn unwrap_bcps(bytes: &[u8]) -> Result<Vec<u8>, SaveError> {
    let mut reader = R::new(bytes);
    reader.expect(b"BCPS")?;
    let _version = reader.u32()?;
    let sizes_at = usize_from_u64(reader.u64()?)?;
    let _unknown = reader.u64()?;
    let mut comp_at = usize_from_u64(reader.u64()?)?;
    let uncompressed = usize_from_u64(reader.u64()?)?;
    let _version2 = reader.u64()?;
    let chunk_size = usize_from_u64(reader.u64()?)?;
    let align = usize_from_u64(reader.u64()?)?;
    if chunk_size == 0 || chunk_size > MAX_INFLATE || align == 0 || align > 1_048_576 {
        return Err(SaveError::Bad("Starfield compression chunk is not usable".into()));
    }
    let mut plain = Vec::new();
    let target = uncompressed.min(MAX_INFLATE);
    for index in 0..64usize {
        if plain.len() >= target {
            break;
        }
        let size_at = sizes_at.saturating_add(index.saturating_mul(4));
        if size_at.saturating_add(4) > bytes.len() || comp_at >= bytes.len() {
            break;
        }
        let comp_size = u32::from_le_bytes(bytes[size_at..size_at + 4].try_into().unwrap_or([0; 4])) as usize;
        if comp_size == 0 || comp_size > MAX_INFLATE || comp_at.saturating_add(comp_size) > bytes.len() {
            return Err(SaveError::Compression);
        }
        let chunk = inflate_zlib(
            &bytes[comp_at..comp_at + comp_size],
            chunk_size.min(target - plain.len()),
        )?;
        plain.extend_from_slice(&chunk);
        let padded = comp_size.div_ceil(align).saturating_mul(align);
        comp_at = comp_at.saturating_add(padded);
        if find_subsequence(&plain, b"SFS_SAVEGAME").is_some() && parse_sfs(&plain).is_ok() {
            break;
        }
    }
    let Some(index) = find_subsequence(&plain, b"SFS_SAVEGAME") else {
        return Err(SaveError::Magic);
    };
    Ok(plain[index..].to_vec())
}

fn usize_from_u64(value: u64) -> Result<usize, SaveError> {
    usize::try_from(value).map_err(|_| SaveError::Bad("offset does not fit".into()))
}

/// `info_width` is 4 for Skyrim/Fallout 4 (`u32`) plugin-info sizes.
/// The size covers the count and the names, not the size field itself.
fn read_plugin_block(reader: &mut R<'_>, info_width: usize, light: bool, _medium: bool) -> Vec<String> {
    let info_size = match info_width {
        4 => reader.u32().map(|n| n as usize),
        2 => reader.u16().map(|n| n as usize),
        _ => return Vec::new(),
    };
    let Ok(info_size) = info_size else {
        return Vec::new();
    };
    if info_size > MAX_INFLATE {
        return Vec::new();
    }
    let start = reader.pos;
    let end = start.saturating_add(info_size);
    let Ok(count) = reader.u8() else {
        return Vec::new();
    };
    let mut plugins = read_names(reader, usize::from(count), end);
    if light && reader.pos + 2 <= end && let Ok(extra) = reader.u16() {
        plugins.extend(read_names(reader, usize::from(extra), end));
    }
    plugins
}

fn read_names(reader: &mut R<'_>, count: usize, end: usize) -> Vec<String> {
    let mut names = Vec::new();
    for _ in 0..count.min(MAX_PLUGINS) {
        if reader.pos >= end || reader.pos.saturating_add(2) > end {
            break;
        }
        let at = reader.pos;
        match reader.wstr() {
            Ok(name) if reader.pos <= end && !name.is_empty() => names.push(name),
            _ => {
                reader.pos = at;
                break;
            }
        }
    }
    names
}

fn read_delimited_plugins(reader: &mut R<'_>) -> Vec<String> {
    let Ok(count) = reader.delim_u8() else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for _ in 0..usize::from(count).min(MAX_PLUGINS) {
        match reader.delim_wstr() {
            Ok(name) if !name.is_empty() => names.push(name),
            _ => break,
        }
    }
    names
}

/// `None` means the screenshot could not be taken and plugins must not be read
/// from whatever bytes follow (they would be misaligned).
fn read_shot(reader: &mut R<'_>, width: u32, height: u32, bpp: usize) -> Option<Shot> {
    if width == 0 || height == 0 {
        return Some(Shot { width: 0, height: 0, bpp, pixels: Vec::new() });
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION || bpp == 0 {
        return None;
    }
    let bytes = u64::from(width).checked_mul(u64::from(height))?.checked_mul(bpp as u64)?;
    if bytes == 0 || bytes > MAX_SHOT_BYTES {
        return None;
    }
    let pixels = reader.take(bytes as usize).ok()?.to_vec();
    Some(Shot { width, height, bpp, pixels })
}

fn inflate_block(reader: &mut R<'_>, compression: u16) -> Option<Vec<u8>> {
    let decomp = reader.u32().ok()? as usize;
    let comp = reader.u32().ok()? as usize;
    if decomp > MAX_INFLATE || comp > MAX_INFLATE {
        return None;
    }
    let payload = reader.take(comp).ok()?;
    match compression {
        1 => inflate_zlib(payload, decomp.saturating_add(64)).ok(),
        2 => lz4_flex::block::decompress(payload, decomp).ok(),
        _ => None,
    }
}

fn inflate_zlib(payload: &[u8], cap: usize) -> Result<Vec<u8>, SaveError> {
    let mut decoder = ZlibDecoder::new(payload);
    let mut out = Vec::new();
    let mut buf = [0u8; 8192];
    loop {
        let read = decoder.read(&mut buf).map_err(|_| SaveError::Compression)?;
        if read == 0 {
            break;
        }
        if out.len().saturating_add(read) > cap {
            return Err(SaveError::Compression);
        }
        out.extend_from_slice(&buf[..read]);
    }
    Ok(out)
}

fn ticks_hms(ticks: u32) -> String {
    let total = u64::from(ticks) / 1000;
    let hours = total / 3600;
    let minutes = (total % 3600) / 60;
    let seconds = total % 60;
    format!("{hours}.{minutes:02}.{seconds:02}")
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}
