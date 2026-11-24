use super::{Extraction, cancelled};
use crate::{InstallError, Reporter};
use hearth_core::ProgressSink;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::sync::atomic::AtomicBool;
use zip::ZipArchive;
use zip::result::{ZipError, ZipResult};

pub(super) fn extract(
    input: File,
    output: &mut Extraction<'_>,
    progress: ProgressSink,
) -> Result<Reporter, InstallError> {
    let central = input.try_clone().map_err(ZipError::Io)?;
    let mut archive = ZipArchive::new(input)?;
    let entries = central_order(central, &mut archive, output.cancel)?;
    let mut reporter = Reporter::new(progress, "Extracting ZIP", Some(entries.len() as u64));
    for entry in entries {
        cancelled(output.cancel)?;
        let name = match entry {
            Entry::Last(index) => {
                let mut file = archive.by_index(index)?;
                let name = file.name().to_owned();
                if file.is_symlink() {
                    return Err(InstallError::UnsafePath(name.into()));
                }
                if name.ends_with(['/', '\\']) {
                    output.directory(&name)?;
                } else {
                    output.file(&name, &mut file)?;
                }
                name
            }
            Entry::Superseded(name) => {
                if name.ends_with(['/', '\\']) {
                    output.directory(&name)?;
                } else {
                    // The later exact-name entry supplies the payload. Replay
                    // the name for casing, type conflicts and warnings.
                    output.file(&name, &mut io::empty())?;
                }
                name
            }
        };
        reporter.advance(name);
    }
    Ok(reporter)
}

enum Entry {
    Last(usize),
    Superseded(String),
}

// zip indexes exact names once, keeping the last header at the first
// occurrence's index. Recover the original order from central-header offsets.
fn central_order(
    input: File,
    archive: &mut ZipArchive<File>,
    cancel: &AtomicBool,
) -> Result<Vec<Entry>, InstallError> {
    let mut last_positions = HashMap::with_capacity(archive.len());
    for index in 0..archive.len() {
        cancelled(cancel)?;
        last_positions.insert(archive.by_index_raw(index)?.central_header_start(), index);
    }
    let mut entries = Vec::with_capacity(archive.len());
    let mut input = BufReader::new(input);
    let start = archive.central_directory_start();
    input.seek(SeekFrom::Start(start)).map_err(ZipError::Io)?;
    let mut position = start;
    while !last_positions.is_empty() {
        cancelled(cancel)?;
        let mut header = [0; 46];
        input.read_exact(&mut header).map_err(ZipError::Io)?;
        if !header.starts_with(b"PK\x01\x02") {
            return Err(ZipError::InvalidArchive("expected central directory entry".into()).into());
        }
        let variable_len = usize::from(u16::from_le_bytes([header[28], header[29]]))
            + usize::from(u16::from_le_bytes([header[30], header[31]]))
            + usize::from(u16::from_le_bytes([header[32], header[33]]));
        let attributes = u32::from_le_bytes([header[38], header[39], header[40], header[41]]);
        if let Some(index) = last_positions.remove(&position) {
            if attributes & 0x400 != 0 {
                return Err(InstallError::UnsafePath(
                    archive.name_for_index(index).unwrap_or_default().into(),
                ));
            }
            input
                .seek_relative(variable_len as i64)
                .map_err(ZipError::Io)?;
            entries.push(Entry::Last(index));
        } else {
            let name = superseded_name(&mut input, &header, variable_len)?;
            if archive.index_for_name(&name).is_none() {
                return Err(
                    ZipError::InvalidArchive("inconsistent central directory".into()).into(),
                );
            }
            if attributes & 0x400 != 0 || (attributes >> 16) & 0xa000 == 0xa000 {
                return Err(InstallError::UnsafePath(name.into()));
            }
            entries.push(Entry::Superseded(name));
        }
        position += header.len() as u64 + variable_len as u64;
    }
    Ok(entries)
}

fn superseded_name(input: &mut impl Read, header: &[u8], variable_len: usize) -> ZipResult<String> {
    // Present a single central record to zip so it decodes names exactly as
    // it does in the real archive, including CP437 and Unicode extra fields.
    let size = header.len() + variable_len;
    let mut record = Vec::with_capacity(size + 22);
    record.extend_from_slice(header);
    record.resize(size, 0);
    input.read_exact(&mut record[header.len()..])?;
    let mut end = [0; 22];
    end[..4].copy_from_slice(b"PK\x05\x06");
    end[8] = 1;
    end[10] = 1;
    end[12..16].copy_from_slice(&(size as u32).to_le_bytes());
    record.extend_from_slice(&end);
    let archive = ZipArchive::new(Cursor::new(record))?;
    archive
        .name_for_index(0)
        .map(str::to_owned)
        .ok_or(ZipError::FileNotFound)
}
