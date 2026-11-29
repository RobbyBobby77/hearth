use hearth_core::{Progress, ProgressSink, noop_sink};
use hearth_install::{ExtractLimits, InstallError, extract, extract_with_limits};
use sevenz_rust2::{ArchiveEntry, ArchiveWriter};
use std::fs;
use std::io::{Cursor, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for &(name, bytes) in entries {
        zip.start_file(
            name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn seven_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ArchiveWriter::new(Cursor::new(Vec::new())).unwrap();
    let directory = ArchiveEntry::new_directory("empty");
    writer.push_archive_entry(directory, None::<&[u8]>).unwrap();
    for &(name, bytes) in entries {
        let entry = ArchiveEntry::new_file(name);
        writer
            .push_archive_entry(entry, (!bytes.is_empty()).then_some(bytes))
            .unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn assert_limit(bytes: &[u8], limits: ExtractLimits, expected: impl FnOnce(&InstallError) -> bool) {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive");
    let output = temp.path().join("output");
    fs::write(&archive, bytes).unwrap();
    let error = extract_with_limits(
        &archive,
        &output,
        noop_sink(),
        &AtomicBool::new(false),
        limits,
    )
    .unwrap_err();
    assert!(expected(&error), "unexpected archive error: {error}");
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn archive_entry_limits_cover_zip_7z_and_rar() {
    for bytes in [
        zip(&[("a.txt", b"a"), ("b.txt", b"b")]),
        zip(&[("nested/a.txt", b"a")]),
        seven_zip(&[("a.txt", b"a")]),
        include_bytes!("fixtures/compressed.rar").to_vec(),
    ] {
        assert_limit(
            &bytes,
            ExtractLimits {
                expanded_bytes: u64::MAX,
                entries: 1,
            },
            |error| matches!(error, InstallError::ArchiveEntryLimit { limit: 1 }),
        );
    }
}

#[test]
fn archive_expanded_byte_limits_cover_zip_7z_and_rar() {
    for bytes in [
        // The second file replaces the first on case-insensitive paths.
        zip(&[("entry.txt", b"one"), ("Entry.txt", b"two")]),
        // The first entry is decoded and discarded so the decoder can continue.
        seven_zip(&[("entry.txt", b"one"), ("Entry.txt", b"two")]),
        include_bytes!("fixtures/stored.rar").to_vec(),
    ] {
        assert_limit(
            &bytes,
            ExtractLimits {
                expanded_bytes: 5,
                entries: 10,
            },
            |error| matches!(error, InstallError::ArchiveExpandedLimit { limit: 5 }),
        );
    }
}

#[test]
fn zip_rejects_understated_size_even_when_both_headers_are_under_the_limit() {
    let mut bytes = zip(&[("note.txt", b"sample text")]);
    let central = bytes
        .windows(4)
        .position(|field| field == b"PK\x01\x02")
        .unwrap();
    // Make the tiny fixture claim one expanded byte in both size fields.
    bytes[22..26].copy_from_slice(&1u32.to_le_bytes());
    bytes[central + 24..central + 28].copy_from_slice(&1u32.to_le_bytes());
    assert_limit(
        &bytes,
        ExtractLimits {
            expanded_bytes: 5,
            entries: 1,
        },
        |error| {
            matches!(
                error,
                InstallError::Io { source, .. }
                    if source.kind() == std::io::ErrorKind::InvalidData
                        && source.to_string().contains("larger than its declared uncompressed size")
            )
        },
    );
}

#[test]
fn zip_accepts_an_archive_at_both_limits() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive");
    let output = temp.path().join("output");
    fs::write(&archive, zip(&[("note.txt", b"hello")])).unwrap();
    let report = extract_with_limits(
        &archive,
        &output,
        noop_sink(),
        &AtomicBool::new(false),
        ExtractLimits {
            expanded_bytes: 5,
            entries: 1,
        },
    )
    .unwrap();
    assert_eq!((report.files, report.bytes), (1, 5));
    assert_eq!(fs::read(output.join("note.txt")).unwrap(), b"hello");
}

#[test]
fn zip_magic_and_cp437_filename() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.7z");
    let output = temp.path().join("output");
    fs::create_dir(&output).unwrap();
    let mut bytes = zip(&[("textures/cafX.txt", b"coffee"), ("script.pex", b"data")]);
    let mut names = 0;
    for index in 0..bytes.len() - b"cafX.txt".len() {
        if bytes[index..].starts_with(b"cafX.txt") {
            bytes[index + 3] = 0x82; // CP437 é. The writer cleared the UTF-8 flag for this ASCII name.
            names += 1;
        }
    }
    assert_eq!(names, 2);
    fs::write(&archive, bytes).unwrap();
    let events = Arc::new(Mutex::new(Vec::<Progress>::new()));
    let collected = events.clone();
    let progress: ProgressSink = Arc::new(move |event| collected.lock().unwrap().push(event));
    let report = extract(&archive, &output, progress, &AtomicBool::new(false)).unwrap();
    assert_eq!((report.files, report.bytes), (2, 10));
    assert!(report.warnings.is_empty());
    assert_eq!(
        fs::read(output.join("textures/café.txt")).unwrap(),
        b"coffee"
    );
    assert_eq!(fs::read(output.join("script.pex")).unwrap(), b"data");
    let events = events.lock().unwrap();
    assert_eq!(events.first().unwrap().done, 0);
    assert_eq!(events.last().unwrap().done, 2);
    assert_eq!(events.last().unwrap().total, Some(2));
    assert!(events.iter().all(|event| event.op == events[0].op));
}

#[test]
fn zip_rejects_unsafe_names_and_discards_partial_output() {
    for invalid in [
        "../escaped.txt",
        "nested\\..\\escaped.txt",
        "nested/.. /escaped.txt",
        "nested/.../escaped.txt",
        "nested/ /escaped.txt",
        "/absolute.txt",
        "C:\\absolute.txt",
        "stream.txt:alternate",
        "NUL.txt",
        "NUL. ",
        "control\u{007f}.txt",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("archive");
        let output = temp.path().join("output");
        fs::write(
            &archive,
            zip(&[("valid.txt", b"valid"), (invalid, b"invalid")]),
        )
        .unwrap();
        assert!(
            matches!(
                extract(&archive, &output, noop_sink(), &AtomicBool::new(false)),
                Err(InstallError::UnsafePath(_))
            ),
            "{invalid}"
        );
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }
}

#[test]
fn zip_rejects_archive_symlinks() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive");
    let output = temp.path().join("output");
    let mut zip = ZipWriter::new(fs::File::create(&archive).unwrap());
    zip.add_symlink("alias", "../outside", SimpleFileOptions::default())
        .unwrap();
    zip.finish().unwrap();
    assert!(matches!(
        extract(&archive, &output, noop_sink(), &AtomicBool::new(false)),
        Err(InstallError::UnsafePath(_))
    ));
    assert!(!output.exists());
}

#[test]
fn zip_duplicates_use_archive_order_and_keep_first_directory_casing() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.zip");
    let output = temp.path().join("output");
    let mut bytes = zip(&[
        ("Textures/A.txt", b"first"),
        ("textures/a.txt", b"second"),
        ("TXxtures/A.txt", b"last"),
        ("TEXTURES/B.txt", b"separate"),
    ]);
    // The writer rejects exact duplicates. Rename the third file in both
    // headers to duplicate the first while retaining the original order.
    let mut headers = 0;
    for index in 0..bytes.len() - b"TXxtures/A.txt".len() {
        if bytes[index..].starts_with(b"TXxtures/A.txt") {
            bytes[index + 1] = b'e';
            headers += 1;
        }
    }
    assert_eq!(headers, 2);
    fs::write(&archive, bytes).unwrap();
    let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert_eq!(report.warnings.len(), 2);
    assert_eq!((report.files, report.bytes), (2, 12));
    let directories: Vec<_> = fs::read_dir(&output)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(directories, ["Textures"]);
    assert_eq!(fs::read(output.join("Textures/A.txt")).unwrap(), b"last");
    assert_eq!(
        fs::read(output.join("Textures/B.txt")).unwrap(),
        b"separate"
    );
}

#[test]
fn zip_rejects_a_symlink_even_when_a_later_exact_duplicate_is_regular() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.zip");
    let output = temp.path().join("output");
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    writer
        .add_symlink("alias", "../outside", SimpleFileOptions::default())
        .unwrap();
    writer
        .start_file("Alias", SimpleFileOptions::default())
        .unwrap();
    writer.write_all(b"regular payload").unwrap();
    let mut bytes = writer.finish().unwrap().into_inner();
    let mut headers = 0;
    for index in 0..bytes.len() - b"Alias".len() {
        if bytes[index..].starts_with(b"Alias") {
            bytes[index] = b'a';
            headers += 1;
        }
    }
    assert_eq!(headers, 2);
    fs::write(&archive, bytes).unwrap();
    assert!(matches!(
        extract(&archive, &output, noop_sink(), &AtomicBool::new(false)),
        Err(InstallError::UnsafePath(_))
    ));
    assert!(!output.exists());
}

#[test]
fn zip_trims_directory_and_file_components() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.zip");
    let output = temp.path().join("output");
    let mut writer = ZipWriter::new(fs::File::create(&archive).unwrap());
    writer
        .add_directory("Optional Files /", SimpleFileOptions::default())
        .unwrap();
    writer
        .start_file(
            "optional files/v1.0./Readme.txt.  ",
            SimpleFileOptions::default(),
        )
        .unwrap();
    writer.write_all(b"readme").unwrap();
    writer.finish().unwrap();

    let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert!(report.warnings.is_empty());
    let version = output.join("Optional Files/v1.0");
    assert_eq!(fs::read(version.join("Readme.txt")).unwrap(), b"readme");
    assert_eq!(
        fs::read_dir(version)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .file_name(),
        "Readme.txt"
    );
}

#[test]
fn seven_zip_magic_and_files() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.zip");
    fs::write(
        &archive,
        seven_zip(&[("Data/Mod.esp", b"plugin"), ("ReadMe.txt", b"read me")]),
    )
    .unwrap();
    let output = temp.path().join("output");
    extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert_eq!(fs::read(output.join("Data/Mod.esp")).unwrap(), b"plugin");
    assert_eq!(fs::read(output.join("ReadMe.txt")).unwrap(), b"read me");
    assert!(output.join("empty").is_dir());
}

#[test]
fn seven_zip_overwrites_case_and_trim_duplicates() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.7z");
    let output = temp.path().join("output");
    fs::write(
        &archive,
        seven_zip(&[
            ("Textures/One.txt", b""),
            ("textures /one.txt. ", b"longer entry"),
            ("TEXTURES/ONE.TXT", b"new"),
            ("textures/Two.txt", b"two"),
            ("TEXTURES/two.TXT", b""),
        ]),
    )
    .unwrap();
    let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert_eq!(report.warnings.len(), 3);
    assert_eq!((report.files, report.bytes), (2, 3));
    assert_eq!(fs::read(output.join("Textures/One.txt")).unwrap(), b"new");
    assert!(
        fs::read(output.join("Textures/Two.txt"))
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read_dir(output.join("Textures")).unwrap().count(), 2);
}

#[test]
fn seven_zip_rejects_traversal_after_valid_entry() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive");
    fs::write(
        &archive,
        seven_zip(&[("valid.txt", b"valid"), ("../escape.txt", b"invalid")]),
    )
    .unwrap();
    let output = temp.path().join("output");
    assert!(matches!(
        extract(&archive, &output, noop_sink(), &AtomicBool::new(false)),
        Err(InstallError::UnsafePath(_))
    ));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn rar_magic_and_files() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.zip");
    let output = temp.path().join("output");
    fs::write(&archive, include_bytes!("fixtures/stored.rar")).unwrap();
    extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert_eq!(
        fs::read(output.join("Textures/sample.nif")).unwrap(),
        b"RAR stored entry\n"
    );
}

#[test]
fn rar_streams_multiple_solid_compressed_entries() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("compressed.rar");
    let output = temp.path().join("output");
    fs::write(&archive, include_bytes!("fixtures/compressed.rar")).unwrap();
    let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    let texture = b"hearth texture payload\n".repeat(65_536);
    let note = b"compressed note\n".repeat(4_096);
    assert_eq!(
        (report.files, report.bytes),
        (2, (texture.len() + note.len()) as u64)
    );
    assert_eq!(
        fs::read(output.join("Textures/stream.bsa")).unwrap(),
        texture
    );
    assert_eq!(fs::read(output.join("Docs/note.txt")).unwrap(), note);
}

#[test]
fn rar_rejects_archive_links_without_publishing() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("symlink.rar");
    let output = temp.path().join("output");
    fs::write(&archive, include_bytes!("fixtures/symlink.rar")).unwrap();
    assert!(matches!(
        extract(&archive, &output, noop_sink(), &AtomicBool::new(false)),
        Err(InstallError::UnsafePath(_))
    ));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn cancellation_from_progress_discards_temporary_directory() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive");
    let output = temp.path().join("output");
    fs::write(&archive, zip(&[("a", b"a")])).unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_on_progress = cancel.clone();
    let progress: ProgressSink =
        Arc::new(move |_| cancel_on_progress.store(true, Ordering::Relaxed));
    assert!(matches!(
        extract(&archive, &output, progress, &cancel),
        Err(InstallError::Cancelled)
    ));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
}

#[test]
fn unknown_magic_is_rejected_despite_extension() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive.zip");
    fs::write(&archive, b"not a ZIP").unwrap();
    assert!(matches!(
        extract(
            &archive,
            &temp.path().join("output"),
            noop_sink(),
            &AtomicBool::new(false)
        ),
        Err(InstallError::UnsupportedArchive(_))
    ));
}
