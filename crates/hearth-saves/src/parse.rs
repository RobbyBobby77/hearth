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
//! in hand, a broken screenshot or plugin table still yields those fields, with
//! `plugins: None` so callers never mistake an unread table for an empty one.
//!
//! Compressed bodies (Skyrim SE zlib/LZ4, Starfield `BCPS`) are decoded only as
//! far as the plugin tables, which sit at the start of the body. Wrye Bash's
//! "light" header reads do the same. A Skyrim SE body costs at most
//! [`MAX_PLUGIN_TABLE`] bytes of output however large the save; `BCPS` stops
//! at the chunk where the table ends, within its existing 16 MiB cap.

use crate::SaveError;
use crate::SaveKind;
use crate::read::R;
use flate2::read::ZlibDecoder;
use std::io::Read;

const MAX_SHOT_BYTES: u64 = 8_000_000;
const MAX_DIMENSION: u32 = 8_192;
const MAX_PLUGINS: usize = 4_096;
const MAX_INFLATE: usize = 16 * 1024 * 1024;
/// Largest plugin table read: 255 full, 4,096 light and 256 medium names at
/// a few hundred bytes each fit with room to spare.
pub const MAX_PLUGIN_TABLE: usize = 4 * 1024 * 1024;
/// Form version byte plus the `u32` plugin-info size that opens a Skyrim body.
const SKYRIM_BODY_HEAD: usize = 5;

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
    /// `None` when the plugin table could not be read.
    pub plugins: Option<Vec<String>>,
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
        plugins: None,
        shot: None,
    };
    let bpp = if se { 4 } else { 3 };
    let Some(shot) = read_shot(&mut reader, width, height, bpp) else {
        return Ok(player);
    };
    if se && compression != 0 {
        let Some(plain) = inflate_plugin_head(&mut reader, compression) else {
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
    player.plugins = read_plugin_block(reader, light);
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
    let mut player = Parsed { character, level, location, play_raw, saved_at, plugins: None, shot: None };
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
    player.plugins = read_plugin_block(&mut reader, light);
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
        plugins: None,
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
        plugins: None,
        shot: None,
    };
    let Some(shot) = read_shot(&mut reader, width, height, 3) else {
        return Ok(player);
    };
    player.shot = Some(shot);
    player.plugins = read_oblivion_plugins(&mut reader);
    Ok(player)
}

fn read_oblivion_plugins(reader: &mut R<'_>) -> Option<Vec<String>> {
    let count = reader.u8().ok()?;
    let mut names = Vec::new();
    for _ in 0..count {
        let name = reader.str8().ok()?;
        if !name.is_empty() {
            names.push(name);
        }
    }
    Some(names)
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
    let mut player = Parsed { character, level, location, play_raw, saved_at, plugins: None, shot: None };
    let Ok(form_version) = reader.u8() else {
        return Ok(player);
    };
    if reader.wstr().is_err() || reader.wstr().is_err() {
        return Ok(player);
    }
    player.plugins = read_starfield_plugins(&mut reader, form_version);
    Ok(player)
}

/// Wrye Bash `StarfieldSaveHeader`: a `u8` count of full masters, then from
/// form version 122 a `u16` count of light masters and a `u32` count of medium
/// masters, every entry in the same per-plugin layout. Names are read by
/// count, so a table cut short (by the end of a `BCPS` chunk, say) fails
/// instead of looking complete.
fn read_starfield_plugins(reader: &mut R<'_>, form_version: u8) -> Option<Vec<String>> {
    let info_size = reader.u16().ok()?;
    // The size counts from here, so it covers the two unknown bytes below.
    let end = reader.pos.saturating_add(usize::from(info_size));
    reader.take(2).ok()?;
    let count = reader.u8().ok()?;
    let mut plugins = read_starfield_names(reader, usize::from(count), form_version, end)?;
    // Older saves end the table after the full masters.
    if form_version >= 122 && reader.pos < end {
        let light = reader.u16().ok()?;
        plugins.extend(read_starfield_names(reader, usize::from(light), form_version, end)?);
        let medium = usize::try_from(reader.u32().ok()?).ok()?;
        plugins.extend(read_starfield_names(reader, medium, form_version, end)?);
    }
    Some(plugins)
}

fn read_starfield_names(reader: &mut R<'_>, count: usize, form_version: u8, end: usize) -> Option<Vec<String>> {
    if count > MAX_PLUGINS {
        return None;
    }
    let mut names = Vec::new();
    for _ in 0..count {
        let name = read_starfield_plugin(reader, form_version, end).ok()?;
        if !name.is_empty() {
            names.push(name);
        }
    }
    Some(names)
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
        // The plugin table can cross a chunk boundary: stop only once it reads
        // in full, not as soon as the header does.
        if let Some(at) = find_subsequence(&plain, b"SFS_SAVEGAME")
            && parse_sfs(&plain[at..]).is_ok_and(|parsed| parsed.plugins.is_some())
        {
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

/// Skyrim/Fallout 4 `u32` plugin-info size, `u8` count of full masters and,
/// when `light`, a `u16` count of light masters. The size covers the counts
/// and names, not the size field itself. A table that runs past its size or
/// past the bytes in hand is `None`, never a shorter list.
fn read_plugin_block(reader: &mut R<'_>, light: bool) -> Option<Vec<String>> {
    let info_size = reader.u32().ok()? as usize;
    if info_size > MAX_PLUGIN_TABLE || info_size > reader.remaining() {
        return None;
    }
    let end = reader.pos + info_size;
    let count = reader.u8().ok()?;
    let mut plugins = read_names(reader, usize::from(count), end)?;
    if light && reader.pos + 2 <= end {
        let extra = reader.u16().ok()?;
        plugins.extend(read_names(reader, usize::from(extra), end)?);
    }
    Some(plugins)
}

fn read_names(reader: &mut R<'_>, count: usize, end: usize) -> Option<Vec<String>> {
    if count > MAX_PLUGINS {
        return None;
    }
    let mut names = Vec::new();
    for _ in 0..count {
        let name = reader.wstr().ok()?;
        if reader.pos > end {
            return None;
        }
        if !name.is_empty() {
            names.push(name);
        }
    }
    Some(names)
}

fn read_delimited_plugins(reader: &mut R<'_>) -> Option<Vec<String>> {
    let count = reader.delim_u8().ok()?;
    let mut names = Vec::new();
    for _ in 0..count {
        let name = reader.delim_wstr().ok()?;
        if !name.is_empty() {
            names.push(name);
        }
    }
    Some(names)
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

/// Decode just the start of a compressed Skyrim SE body: the form version, the
/// plugin-info size and the plugin table. The declared sizes are not trusted
/// and may exceed what was read from disk; only the table's bytes are needed.
fn inflate_plugin_head(reader: &mut R<'_>, compression: u16) -> Option<Vec<u8>> {
    let _decompressed = reader.u32().ok()?;
    let compressed = reader.u32().ok()? as usize;
    let payload = reader.take_up_to(compressed);
    let decode = |limit: usize| match compression {
        1 => Some(zlib_prefix(payload, limit)),
        2 => Some(lz4_prefix(payload, limit)),
        _ => None,
    };
    let head = decode(SKYRIM_BODY_HEAD)?;
    let Some(size) = head.get(1..SKYRIM_BODY_HEAD) else {
        return Some(head);
    };
    let info_size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
    // An oversized table is refused by `read_plugin_block`; the head alone says so.
    decode(SKYRIM_BODY_HEAD + info_size.min(MAX_PLUGIN_TABLE))
}

/// Up to `limit` bytes of a zlib stream. A stream that breaks off keeps
/// whatever decoded before the break.
fn zlib_prefix(payload: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = ZlibDecoder::new(payload).take(limit as u64).read_to_end(&mut out);
    out
}

/// Up to `limit` bytes of an LZ4 block. Each sequence copies only from output
/// already written, so a prefix decodes without the rest of the block. Stops
/// at the limit, the end of the input or the first invalid sequence.
fn lz4_prefix(input: &[u8], limit: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut at = 0;
    while out.len() < limit {
        let Some(&token) = input.get(at) else {
            break;
        };
        at += 1;
        let Some(literals) = lz4_length(input, &mut at, token >> 4) else {
            break;
        };
        let copy = literals.min(input.len() - at).min(limit - out.len());
        out.extend_from_slice(&input[at..at + copy]);
        if copy < literals {
            break;
        }
        at += literals;
        // The last sequence of a block has literals only.
        let Some(offset) = input.get(at..at + 2) else {
            break;
        };
        let offset = usize::from(u16::from_le_bytes([offset[0], offset[1]]));
        at += 2;
        if offset == 0 || offset > out.len() {
            break;
        }
        let Some(length) = lz4_length(input, &mut at, token & 0x0F) else {
            break;
        };
        let length = length.saturating_add(4).min(limit - out.len());
        let from = out.len() - offset;
        // Byte by byte: a match may overlap the bytes it is producing.
        for index in from..from + length {
            out.push(out[index]);
        }
    }
    out
}

/// An LZ4 length nibble; 15 continues with bytes until one is below 255.
fn lz4_length(input: &[u8], at: &mut usize, nibble: u8) -> Option<usize> {
    let mut length = usize::from(nibble);
    if nibble == 0x0F {
        loop {
            let byte = *input.get(*at)?;
            *at += 1;
            length = length.saturating_add(usize::from(byte));
            if byte != 0xFF {
                break;
            }
        }
    }
    Some(length)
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
