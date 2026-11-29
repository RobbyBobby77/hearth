use super::{Extraction, cancelled};
use crate::{InstallError, Reporter};
use hearth_core::ProgressSink;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufReader};
use zip::ZipReadOptions;
use zip::unstable::read::ZipIterable;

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
        let name = entry.name()?;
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
        let name = entry.name()?.into_owned();
        if name.ends_with(['/', '\\']) {
            output.directory(&name)?;
        } else if last_positions.get(&name) == Some(&entry.central_header_start()) {
            let mut file = entry.with_reader(entries.reader_mut(), ZipReadOptions::new())?;
            output.file(&name, &mut file)?;
        } else {
            output.file(&name, &mut io::empty())?;
        }
        reporter.advance(name);
    }
    Ok(reporter)
}
