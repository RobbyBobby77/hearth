//! Files that come with a mod and aren't part of it: readmes, web links,
//! preview pictures and what other mod managers add.
use crate::{PlannedFile, simple};

/// Something no mod reads, whatever lies beside it.
fn document(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    let (stem, ext) = name.rsplit_once('.').unwrap_or((&name, ""));
    match ext {
        "md" | "markdown" | "rtf" | "pdf" | "html" | "htm" | "url" | "nfo" => true,
        // Fluffy Mod Manager's description and preset files.
        "prt" => true,
        "ini" => stem == "modinfo",
        // Other text files can be data, such as a word list.
        "txt" | "" => {
            stem.starts_with("readme")
                || matches!(
                    stem,
                    "read me"
                        | "license"
                        | "licence"
                        | "changelog"
                        | "credits"
                        | "install"
                        | "installation"
                        | "instructions"
                )
        }
        _ => false,
    }
}

pub(crate) fn picture(path: &str) -> bool {
    matches!(
        simple::extension(&path.to_ascii_lowercase()),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp"
    )
}

/// Anything that describes a mod when it lies outside the mod's own folders.
pub(crate) fn describes(path: &str) -> bool {
    document(path.rsplit('/').next().unwrap_or(path)) || simple::documentation(path) || picture(path)
}

/// Drops loose files that only describe the package, looking `top` bytes into
/// each path. Pictures and plain text stay when a mod file lies beside them,
/// because that mod might read them. True when nothing loose is left.
pub(crate) fn drop_loose(files: &mut Vec<PlannedFile>, top: usize) -> bool {
    let loose = |file: &PlannedFile| !file.dst[top..].contains('/');
    files.retain(|file| !loose(file) || !document(&file.dst[top..]));
    if files.iter().any(|file| loose(file) && !describes(&file.dst)) {
        return false;
    }
    files.retain(|file| !loose(file));
    true
}

/// The one folder that holds every file, looking `top` bytes into each path.
pub(crate) fn only_folder(files: &[PlannedFile], top: usize) -> Option<&str> {
    let (folder, _) = files.first()?.dst[top..].split_once('/')?;
    files
        .iter()
        .all(|file| {
            file.dst[top..]
                .split_once('/')
                .is_some_and(|(dir, _)| dir.eq_ignore_ascii_case(folder))
        })
        .then_some(folder)
}
