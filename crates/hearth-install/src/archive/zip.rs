use super::{Extraction, cancelled};
use crate::{InstallError, Reporter};
use hearth_core::ProgressSink;
use lzma_rust2::{LzmaReader, XzReader, lzma_get_memory_usage_by_props};
use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use zip::read::ZipFileEntry;
use zip::result::ZipError;
use zip::unstable::read::ZipIterable;
use zip::{CompressionMethod, HasZipMetadata, ZipReadOptions};

pub(super) fn extract(
    input: File,
    output: &mut Extraction<'_>,
    progress: ProgressSink,
) -> Result<Reporter, InstallError> {
    // Read central headers one at a time so the entry limit applies before
    // the ZIP reader allocates anything proportional to the archive count.
    let mut archive = ZipIterable::try_new(BufReader::new(input), Default::default())?;
    output.budget.check_entry_count(archive.len())?;
    let mut reporter = Reporter::new(progress, "Extracting ZIP", Some(archive.len() as u64));

    // Replay duplicate names in archive order for casing and warnings.
    // Only the last exact-name entry supplies a payload.
    let mut last_positions = HashMap::new();
    for entry in archive.files()? {
        cancelled(output.cancel)?;
        let entry = entry?;
        let name = entry_name(&entry)?;
        output.budget.entry(&name)?;
        if entry.is_symlink() || entry.external_attributes() & 0x400 != 0 {
            return Err(InstallError::UnsafePath(name.as_ref().into()));
        }
        last_positions.insert(name.into_owned(), entry.central_header_start());
    }

    let entries = archive.files()?;
    while let Some(entry) = entries.next() {
        cancelled(output.cancel)?;
        let entry = entry?;
        let name = entry_name(&entry)?.into_owned();
        if name.ends_with(['/', '\\']) {
            output.directory(&name)?;
        } else if last_positions.get(&name) == Some(&entry.central_header_start()) {
            extract_file(entry, entries.reader_mut(), &name, output)?;
        } else {
            output.file(&name, &mut io::empty())?;
        }
        reporter.advance(name);
    }
    Ok(reporter)
}

fn entry_name<'a>(entry: &'a ZipFileEntry<'_>) -> zip::result::ZipResult<Cow<'a, str>> {
    // zip also sets the language bit when a valid Unicode Path extra field
    // replaces the original name. Otherwise unflagged bytes are always CP437.
    if entry.flags().as_u16() & (1 << 11) != 0 {
        return std::str::from_utf8(entry.name_raw())
            .map(Cow::Borrowed)
            .map_err(|_| ZipError::InvalidArchive("invalid UTF-8 ZIP name".into()));
    }
    const CP437: [char; 128] = cp437();
    if entry.name_raw().is_ascii() {
        return Ok(String::from_utf8_lossy(entry.name_raw()));
    }
    Ok(Cow::Owned(
        entry
            .name_raw()
            .iter()
            .map(|&byte| {
                if byte < 128 {
                    char::from(byte)
                } else {
                    CP437[usize::from(byte - 128)]
                }
            })
            .collect(),
    ))
}

// These methods use fixed windows (Deflate and Deflate64), format-limited
// blocks (Bzip2), or a one-byte model size (PPMd, at most 256 MiB). XZ, LZMA
// and Zstandard need explicit limits on archive-controlled windows.
const DECODER_LIMIT_KIB: u32 = 256 * 1024;

fn extract_file(
    entry: ZipFileEntry<'_>,
    reader: &mut (impl BufRead + Seek),
    name: &str,
    output: &mut Extraction<'_>,
) -> Result<(), InstallError> {
    let method = entry.compression();
    if !matches!(
        method,
        CompressionMethod::XZ | CompressionMethod::LZMA | CompressionMethod::ZSTD
    ) {
        let mut file = entry.with_reader(reader, ZipReadOptions::new())?;
        return decoder_error(output.file(name, &mut file));
    }
    if entry.encrypted() {
        return Err(ZipError::UnsupportedArchive("encrypted ZIP entry").into());
    }
    let start = entry.get_metadata().data_start(reader)?;
    reader.seek(SeekFrom::Start(start)).map_err(ZipError::Io)?;
    let mut compressed = reader.take(entry.compressed_size());
    let path = Path::new(name);
    let mut decoder: Box<dyn Read> = match method {
        CompressionMethod::XZ => Box::new(XzReader::new_mem_limit(
            compressed,
            false,
            DECODER_LIMIT_KIB,
        )),
        CompressionMethod::LZMA => {
            let mut header = [0; 9];
            compressed.read_exact(&mut header).map_err(ZipError::Io)?;
            let [_, _, 5, 0, props, a, b, c, d] = header else {
                return Err(ZipError::InvalidArchive("invalid ZIP LZMA properties".into()).into());
            };
            let dictionary = u32::from_le_bytes([a, b, c, d]);
            if dictionary > DECODER_LIMIT_KIB * 1024
                || lzma_get_memory_usage_by_props(dictionary, props).map_err(ZipError::Io)?
                    > DECODER_LIMIT_KIB
            {
                return Err(InstallError::ArchiveMemoryLimit);
            }
            Box::new(
                LzmaReader::new_with_props(compressed, entry.size(), props, dictionary, None)
                    .map_err(|error| InstallError::io(path, error))?,
            )
        }
        _ => {
            let mut decoder =
                zstd::stream::read::Decoder::with_buffer(compressed).map_err(ZipError::Io)?;
            decoder.window_log_max(28).map_err(ZipError::Io)?;
            Box::new(decoder)
        }
    };
    let cancel = output.cancel;
    let mut checked = CheckedReader {
        inner: &mut decoder,
        remaining: entry.size(),
        checksum: crc32fast::Hasher::new(),
    };
    decoder_error(output.write_file(name, |file, path, budget| {
        let bytes = super::copy(&mut checked, file, path, cancel, budget)?;
        if checked.remaining != 0 || checked.checksum.finalize() != entry.crc32() {
            return Err(
                ZipError::InvalidArchive("ZIP entry size or checksum is incorrect".into()).into(),
            );
        }
        Ok(bytes)
    }))
}

struct CheckedReader<'a> {
    inner: &'a mut dyn Read,
    remaining: u64,
    checksum: crc32fast::Hasher,
}

impl Read for CheckedReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buffer)?;
        self.remaining = self.remaining.checked_sub(count as u64).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "ZIP entry exceeds its declared size",
            )
        })?;
        self.checksum.update(&buffer[..count]);
        Ok(count)
    }
}

fn decoder_error(result: Result<(), InstallError>) -> Result<(), InstallError> {
    match result {
        Err(InstallError::Io { source, .. })
            if source.kind() == io::ErrorKind::OutOfMemory
                || source.to_string() == "Frame requires too much memory for decoding" =>
        {
            Err(InstallError::ArchiveMemoryLimit)
        }
        result => result,
    }
}

const fn cp437() -> [char; 128] {
    [
        'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ',
        'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú',
        'ñ', 'Ñ', 'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡',
        '╢', '╖', '╕', '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴', '┬', '├', '─', '┼', '╞', '╟',
        '╚', '╔', '╩', '╦', '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘',
        '┌', '█', '▄', '▌', '▐', '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ',
        '∞', 'φ', 'ε', '∩', '≡', '±', '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²',
        '■', '\u{a0}',
    ]
}
