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
                root_file: None,
            },
            |error| matches!(error, InstallError::ArchiveEntryLimit { limit: 1 }),
        );
    }
}

fn seven_zip_with_header(data: &[u8], header: &[u8]) -> Vec<u8> {
    let mut start = Vec::new();
    start.extend((data.len() as u64).to_le_bytes());
    start.extend((header.len() as u64).to_le_bytes());
    start.extend(crc32fast::hash(header).to_le_bytes());
    let mut archive = b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec();
    archive.extend(crc32fast::hash(&start).to_le_bytes());
    archive.extend(start);
    archive.extend(data);
    archive.extend(header);
    archive
}

#[test]
fn seven_zip_rejects_the_file_count_before_parsing_file_properties() {
    // Both header forms have valid framing but leave file properties malformed.
    let plain = [0x01, 0x05, 2, 0xff];
    let mut encoded = vec![0x17, 0x06, 0, 1, 0x09, 4, 0];
    encoded.extend([0x07, 0x0b, 1, 0, 1, 1, 0, 0x0c, 4, 0, 0]);
    for (data, header) in [
        (&[][..], plain.as_slice()),
        (plain.as_slice(), encoded.as_slice()),
    ] {
        assert_limit(
            &seven_zip_with_header(data, header),
            ExtractLimits {
                expanded_bytes: 10,
                entries: 1,
                root_file: None,
            },
            |error| matches!(error, InstallError::ArchiveEntryLimit { limit: 1 }),
        );
    }
}

#[test]
fn seven_zip_charges_stream_tables_against_one_metadata_budget() {
    use sevenz_rust2::{Archive, Error, Password};

    // Each pack table fits in 1 KiB by itself. Together the pack and folder
    // allocations exceed the budget, before FilesInfo or decoder setup.
    let mut tables = vec![0x06, 0, 100, 0x09];
    tables.extend([0; 100]);
    tables.extend([
        0, 0x07, 0x0b, 3, 0, 1, 1, 0, 1, 1, 0, 1, 1, 0, 0x0c, 0, 0, 0, 0, 0,
    ]);
    for prefix in [&[0x01, 0x04][..], &[0x17][..]] {
        let header = [prefix, &tables].concat();
        let error = Archive::read_with_limits(
            &mut Cursor::new(seven_zip_with_header(&[], &header)),
            &Password::empty(),
            1,
            0,
        )
        .unwrap_err();
        assert!(
            matches!(error, Error::MaxMemLimited { max_kb: 1, .. }),
            "{error:?}"
        );
    }

    // A Copy-encoded header: its descriptor and its decoded pack table
    // would each fit if the budget were reset between the two parses.
    let mut plain = vec![0x01, 0x04, 0x06, 0, 80, 0x09];
    plain.extend([0; 80]);
    plain.extend([0, 0, 0]);
    let mut encoded = vec![0x17, 0x06, 0, 80, 0x09, plain.len() as u8];
    encoded.extend([0; 79]);
    encoded.extend([0, 0x07, 0x0b, 1, 0, 1, 1, 0, 0x0c, plain.len() as u8, 0, 0]);
    let error = Archive::read_with_limits(
        &mut Cursor::new(seven_zip_with_header(&plain, &encoded)),
        &Password::empty(),
        1,
        0,
    )
    .unwrap_err();
    assert!(
        matches!(error, Error::MaxMemLimited { max_kb: 1, .. }),
        "{error:?}"
    );
}

#[test]
fn seven_zip_rejects_substream_sizes_missing_from_the_remaining_header() {
    use sevenz_rust2::{Archive, Error, Password};

    let header = [
        0x01, 0x04, 0x06, 0, 1, 0x09, 1, 0, // PackInfo
        0x07, 0x0b, 1, 0, 1, 1, 0, 0x0c, 1, 0, // UnpackInfo with one Copy folder
        0x08, 0x0d, 8, 0x09, 0, 0, // Eight sub-streams need seven explicit sizes
    ];
    let error = Archive::read_with_limits(
        &mut Cursor::new(seven_zip_with_header(&[0], &header)),
        &Password::empty(),
        1,
        10,
    )
    .unwrap_err();
    assert!(matches!(error, Error::Other(message) if message.contains("available input")));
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
                root_file: None,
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
            root_file: None,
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
            root_file: None,
        },
    )
    .unwrap();
    assert_eq!((report.files, report.bytes), (1, 5));
    assert_eq!(fs::read(output.join("note.txt")).unwrap(), b"hello");
}

#[test]
fn root_file_limit_matches_case_and_does_not_apply_to_nested_files() {
    let limits = ExtractLimits {
        expanded_bytes: 64,
        entries: 10,
        root_file: Some(("collection.json", 3)),
    };
    for bytes in [
        zip(&[
            ("nested/collection.json", b"allowed"),
            ("Collection.JSON", b"hello"),
        ]),
        seven_zip(&[
            ("nested/collection.json", b"allowed"),
            ("Collection.JSON", b"hello"),
        ]),
    ] {
        assert_limit(&bytes, limits, |error| {
            matches!(
                error,
                InstallError::ArchiveFileLimit {
                    name: "collection.json",
                    limit: 3
                }
            )
        });
    }
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("archive");
    let output = temp.path().join("output");
    fs::write(
        &archive,
        zip(&[
            ("nested/collection.json", b"allowed"),
            ("Collection.JSON", b"yes"),
        ]),
    )
    .unwrap();
    extract_with_limits(
        &archive,
        &output,
        noop_sink(),
        &AtomicBool::new(false),
        limits,
    )
    .unwrap();
    assert_eq!(
        fs::read(output.join("nested/collection.json")).unwrap(),
        b"allowed"
    );
    assert_eq!(fs::read(output.join("Collection.JSON")).unwrap(), b"yes");
}

#[test]
fn unflagged_zip_names_use_cp437_even_when_the_bytes_are_valid_utf8() {
    let temp = tempfile::tempdir().unwrap();
    let name = "XX.txt";
    let mut bytes = zip(&[(name, b"legacy")]);
    let indexes: Vec<_> = bytes
        .windows(name.len())
        .enumerate()
        .filter_map(|(offset, part)| (part == name.as_bytes()).then_some(offset))
        .collect();
    assert_eq!(indexes.len(), 2);
    for offset in indexes {
        bytes[offset..offset + 2].copy_from_slice("é".as_bytes());
    }
    let archive = temp.path().join("archive");
    let output = temp.path().join("output");
    fs::write(&archive, bytes).unwrap();
    extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert_eq!(fs::read(output.join("├⌐.txt")).unwrap(), b"legacy");
}

// Create a regular ZIP around a payload produced by a streaming compressor.
fn zip_with_payload(method: u16, plaintext: &[u8], compressed: &[u8]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    zip.start_file(
        "note.txt",
        SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    )
    .unwrap();
    zip.write_all(compressed).unwrap();
    let mut bytes = zip.finish().unwrap().into_inner();
    let central = bytes
        .windows(4)
        .position(|field| field == b"PK\x01\x02")
        .unwrap();
    let crc = crc32fast::hash(plaintext).to_le_bytes();
    let size = (plaintext.len() as u32).to_le_bytes();
    bytes[8..10].copy_from_slice(&method.to_le_bytes());
    bytes[14..18].copy_from_slice(&crc);
    bytes[22..26].copy_from_slice(&size);
    bytes[central + 10..central + 12].copy_from_slice(&method.to_le_bytes());
    bytes[central + 16..central + 20].copy_from_slice(&crc);
    bytes[central + 24..central + 28].copy_from_slice(&size);
    bytes
}

#[test]
fn zip_extracts_with_bounded_xz_lzma_and_zstandard_decoders() {
    use lzma_rust2::{LzmaOptions, LzmaWriter, XzOptions, XzWriter};
    let contents = b"bounded ZIP decoder";
    let mut xz = XzWriter::new(Vec::new(), XzOptions::with_preset(1)).unwrap();
    xz.write_all(contents).unwrap();
    let xz = xz.finish().unwrap();
    let mut lzma = LzmaWriter::new_use_header(
        Vec::new(),
        &LzmaOptions::with_preset(1),
        Some(contents.len() as u64),
    )
    .unwrap();
    lzma.write_all(contents).unwrap();
    let lzma = lzma.finish().unwrap();
    let mut zip_lzma = vec![9, 4, 5, 0];
    zip_lzma.extend_from_slice(&lzma[..5]);
    zip_lzma.extend_from_slice(&lzma[13..]);
    let mut large_dictionary = zip_lzma.clone();
    large_dictionary[5..9].copy_from_slice(&(257u32 << 20).to_le_bytes());
    assert_limit(
        &zip_with_payload(14, contents, &large_dictionary),
        ExtractLimits {
            expanded_bytes: 1024,
            entries: 1,
            root_file: None,
        },
        |error| matches!(error, InstallError::ArchiveMemoryLimit),
    );
    let zstd = zstd::encode_all(contents.as_slice(), 1).unwrap();
    for (method, compressed) in [(95, xz), (14, zip_lzma), (93, zstd)] {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("archive");
        let output = temp.path().join("output");
        fs::write(&archive, zip_with_payload(method, contents, &compressed)).unwrap();
        extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(output.join("note.txt")).unwrap(), contents);
    }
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
fn rar_reads_unicode_names_from_both_formats() {
    for (bytes, filename, contents) in [
        (
            include_bytes!("fixtures/rar4-unicode.rar").as_slice(),
            "表だよ/漢字長いファイル名long-filename-in-漢字.txt",
            b"kanji".as_slice(),
        ),
        (
            include_bytes!("fixtures/rar5-unicode.rar").as_slice(),
            "\u{1f44b}\u{1f30e}.txt",
            b"Hello, world!".as_slice(),
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("archive.rar");
        let output = temp.path().join("output");
        fs::write(&archive, bytes).unwrap();
        extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read(output.join(filename)).unwrap(), contents);
    }
}

#[test]
fn rar_streams_unknown_sizes_and_enforces_the_decoded_limit() {
    for (bytes, total) in [
        (
            include_bytes!("fixtures/rar4-unknown-size.rar").as_slice(),
            17,
        ),
        (
            include_bytes!("fixtures/rar5-unknown-size.rar").as_slice(),
            1200,
        ),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join("archive.rar");
        let output = temp.path().join("output");
        fs::write(&archive, bytes).unwrap();
        let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
        assert_eq!(report.bytes, total);
        assert_limit(
            bytes,
            ExtractLimits {
                expanded_bytes: 5,
                entries: 10,
                root_file: None,
            },
            |error| matches!(error, InstallError::ArchiveExpandedLimit { limit: 5 }),
        );
    }
}

#[test]
fn rar5_checks_stored_members_and_never_falls_back_on_a_bad_checksum() {
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("stored.rar");
    for (index, fixture) in [
        include_bytes!("fixtures/rar5-stored.rar").as_slice(),
        include_bytes!("fixtures/rar5-stored-unknown-size.rar").as_slice(),
    ]
    .into_iter()
    .enumerate()
    {
        let output = temp.path().join(index.to_string());
        fs::write(&archive, fixture).unwrap();
        let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
        assert_eq!((report.files, report.bytes), (1, 19));
        assert_eq!(
            fs::read(output.join("stored.txt")).unwrap(),
            b"hearth stored RAR5\n"
        );
    }
    for fixture in [
        include_bytes!("fixtures/rar5-stored-bad-crc.rar").as_slice(),
        include_bytes!("fixtures/rar5-stored-zero-crc.rar").as_slice(),
    ] {
        assert_limit(
            fixture,
            ExtractLimits {
                expanded_bytes: 4096,
                entries: 16,
                root_file: None,
            },
            |error| matches!(error, InstallError::Rar(message) if message.to_ascii_lowercase().contains("checksum")),
        );
    }
}

#[test]
fn rar_rejects_encryption_and_multi_volume_archives_clearly() {
    let limits = ExtractLimits {
        expanded_bytes: 4096,
        entries: 16,
        root_file: None,
    };
    for bytes in [
        include_bytes!("fixtures/rar4-encrypted.rar").as_slice(),
        include_bytes!("fixtures/rar5-encrypted-names.rar").as_slice(),
    ] {
        assert_limit(bytes, limits, |error| {
            matches!(error, InstallError::EncryptedRar)
        });
    }
    assert_limit(
        include_bytes!("fixtures/rar5-multi-volume.rar"),
        limits,
        |error| matches!(error, InstallError::MultiVolumeRar),
    );
}

#[test]
fn rar4_solid_uses_the_pinned_console_when_present() {
    let Some(program) = std::env::var_os("HEARTH_7ZIP").map(std::path::PathBuf::from) else {
        eprintln!("skipped: set HEARTH_7ZIP to the pinned console program");
        return;
    };
    assert!(program.is_absolute() && program.is_file());
    hearth_install::set_rar_fallback_program(program);
    let temp = tempfile::tempdir().unwrap();
    let archive = temp.path().join("-solid.rar");
    let output = temp.path().join("output");
    fs::write(&archive, include_bytes!("fixtures/rar4-solid.rar")).unwrap();
    let report = extract(&archive, &output, noop_sink(), &AtomicBool::new(false)).unwrap();
    assert_eq!((report.files, report.bytes), (2, 95));
    assert_eq!(fs::metadata(output.join("one.txt")).unwrap().len(), 48);
    assert_eq!(fs::metadata(output.join("two.txt")).unwrap().len(), 47);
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
fn either_install_cancellation_flag_discards_extracted_files() {
    let scratch = tempfile::tempdir().unwrap();
    let archive = scratch.path().join("mod.zip");
    let output = scratch.path().join("output");
    let game = hearth_games::find_game(&hearth_core::GameId::new("skyrimse")).unwrap();
    fs::write(&archive, zip(&[("one.txt", b"one"), ("two.txt", b"two")])).unwrap();
    for cancel_session in [false, true] {
        let shutdown = Arc::new(AtomicBool::new(false));
        let session = Arc::new(AtomicBool::new(false));
        let flag = if cancel_session {
            session.clone()
        } else {
            shutdown.clone()
        };
        let progress: ProgressSink = Arc::new(move |_| flag.store(true, Ordering::Relaxed));
        let result = hearth_install::extract_for_game_with_cancel(
            &archive,
            &output,
            progress,
            hearth_install::ExtractCancel::new(&shutdown, Some(&session)),
            &game,
        );
        assert!(matches!(result, Err(InstallError::Cancelled)));
        assert_eq!(fs::read_dir(scratch.path()).unwrap().count(), 1);
    }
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

#[test]
fn every_progress_operation_ends_even_when_extraction_fails() {
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("traversal.zip", zip(&[("valid.txt", b"valid"), ("../escaped.txt", b"bad")])),
        ("reserved.zip", zip(&[("textures/reserved/con.dds", b"bad")])),
        ("encrypted.rar", include_bytes!("fixtures/rar4-encrypted.rar").to_vec()),
        ("volume.rar", include_bytes!("fixtures/rar5-multi-volume.rar").to_vec()),
        ("crc.rar", include_bytes!("fixtures/rar5-stored-bad-crc.rar").to_vec()),
        ("symlink.rar", include_bytes!("fixtures/symlink.rar").to_vec()),
        // Fails over to 7-Zip, or fails when this build has none. Either way
        // the libarchive attempt must not leave its operation open.
        ("solid.rar", include_bytes!("fixtures/rar4-solid.rar").to_vec()),
    ];
    for (name, bytes) in cases {
        let temp = tempfile::tempdir().unwrap();
        let archive = temp.path().join(name);
        fs::write(&archive, bytes).unwrap();
        let events = Arc::new(Mutex::new(Vec::<Progress>::new()));
        let collected = events.clone();
        let progress: ProgressSink = Arc::new(move |event| collected.lock().unwrap().push(event));
        let result = extract(&archive, &temp.path().join("output"), progress, &AtomicBool::new(false));
        assert!(result.is_err() || name == "solid.rar", "{name} should fail");
        let events = events.lock().unwrap();
        assert!(!events.is_empty(), "{name} reported no progress");
        let mut last = std::collections::HashMap::new();
        for event in events.iter() {
            last.insert(event.op.clone(), event.clone());
        }
        for event in last.values() {
            assert!(
                event.total.is_some_and(|total| event.done >= total),
                "{name}: {} was left open at {}/{:?}",
                event.stage,
                event.done,
                event.total
            );
        }
    }
}
