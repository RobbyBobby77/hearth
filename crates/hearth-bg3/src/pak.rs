//! Read only the index and metadata of an LSPK archive.
//! https://github.com/Norbyte/lslib/blob/master/LSLib/LS/PackageFormat.cs
//! https://github.com/Norbyte/lslib/blob/master/LSLib/LS/PackageReader.cs

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

const MAX_INDEX: usize = 64 * 1024 * 1024;
const MAX_METADATA: usize = 2 * 1024 * 1024;

pub struct MetadataFiles {
    pub modules: Vec<Vec<u8>>,
    pub requires_extender: bool,
}

pub fn metadata(path: &Path) -> io::Result<MetadataFiles> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut header = [0; 40];
    file.read_exact(&mut header[..8])?;
    if &header[..4] != b"LSPK" {
        return Err(invalid("missing LSPK signature"));
    }
    let version = u32_at(&header, 4);
    let entry_size = match version {
        15 | 16 => 296,
        18 => 272,
        _ => return Err(invalid("unsupported package version")),
    };
    let header_len = if version == 15 { 38 } else { 40 };
    file.read_exact(&mut header[8..header_len])?;
    if header[20] & 4 != 0 || (version != 15 && u16_at(&header, 38) != 1) {
        return Err(invalid("solid and multi-part packages are unsupported"));
    }
    let index = u64_at(&header, 8);
    file.seek(SeekFrom::Start(index))?;
    let mut index_header = [0; 8];
    file.read_exact(&mut index_header)?;
    let total = (u32_at(&index_header, 0) as usize)
        .checked_mul(entry_size)
        .filter(|size| *size <= MAX_INDEX)
        .ok_or_else(|| invalid("package index is too large"))?;
    let packed_size = u32_at(&index_header, 4) as usize;
    let compressed = read_range(&mut file, len, index.saturating_add(8), packed_size, MAX_INDEX)?;
    let entries = lz4_flex::block::decompress(&compressed, total)
        .map_err(|_| invalid("invalid compressed package index"))?;
    if entries.len() != total {
        return Err(invalid("invalid package index length"));
    }

    let mut result = MetadataFiles { modules: Vec::new(), requires_extender: false };
    for entry in entries.chunks_exact(entry_size) {
        let name = &entry[..256];
        let end = name.iter().position(|&byte| byte == 0).unwrap_or(name.len());
        let name = String::from_utf8_lossy(&name[..end]).replace('\\', "/").to_ascii_lowercase();
        let segments: Vec<_> = name.split('/').collect();
        if !matches!(segments.as_slice(), ["mods", _, "meta.lsx"]) {
            result.requires_extender |= matches!(
                segments.as_slice(),
                ["mods", _, "scriptextender", "config.json" | "lua", ..]
            );
            continue;
        }
        let item = if version == 18 {
            Entry {
                offset: u64::from(u32_at(entry, 256)) | (u64::from(u16_at(entry, 260)) << 32),
                part: u32::from(entry[262]),
                flags: entry[263],
                compressed: u64::from(u32_at(entry, 264)),
                size: u64::from(u32_at(entry, 268)),
            }
        } else {
            Entry {
                offset: u64_at(entry, 256),
                part: u32_at(entry, 280),
                flags: entry[284],
                compressed: u64_at(entry, 264),
                size: u64_at(entry, 272),
            }
        };
        if result.modules.len() == 64 {
            return Err(invalid("package has too many module metadata files"));
        }
        result.modules.push(item.read(&mut file, len)?);
    }
    Ok(result)
}

struct Entry {
    offset: u64,
    part: u32,
    flags: u8,
    compressed: u64,
    size: u64,
}

impl Entry {
    fn read(&self, file: &mut File, len: u64) -> io::Result<Vec<u8>> {
        if self.part != 0 || self.size > MAX_METADATA as u64 || self.compressed > MAX_METADATA as u64 {
            return Err(invalid("module metadata entry exceeds the supported bounds"));
        }
        let packed = read_range(file, len, self.offset, self.compressed as usize, MAX_METADATA)?;
        let size = self.size as usize;
        let decoded = match self.flags & 0x0f {
            0 => return Ok(packed),
            1 => bounded_decode(flate2::read::ZlibDecoder::new(packed.as_slice()), size)?,
            2 => lz4_flex::block::decompress(&packed, size).map_err(|_| invalid("invalid LZ4 metadata"))?,
            3 => bounded_decode(zstd::stream::read::Decoder::new(packed.as_slice())?, size)?,
            _ => return Err(invalid("unknown module metadata compression")),
        };
        if decoded.len() != size {
            return Err(invalid("module metadata has the wrong length"));
        }
        Ok(decoded)
    }
}

fn bounded_decode(reader: impl Read, size: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    reader.take(size as u64 + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

fn read_range(file: &mut File, len: u64, offset: u64, size: usize, cap: usize) -> io::Result<Vec<u8>> {
    if size > cap || offset.checked_add(size as u64).is_none_or(|end| end > len) {
        return Err(invalid("entry is out of bounds"));
    }
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(bytes[offset..offset + 2].try_into().unwrap())
}

fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
