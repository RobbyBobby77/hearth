//! Local changes to the pinned readers. Keep their checksum and framing
//! checks when a member has no declared unpacked size.

use std::{fs, path::Path};

pub(crate) fn apply(source: &Path) {
    let rar4 = source.join("archive_read_support_format_rar.c");
    let mut text = fs::read_to_string(&rar4).unwrap();
    replace(
        &mut text,
        "  int64_t unp_size;",
        "  int64_t unp_size;\n  int unknown_size;",
    );
    replace(
        &mut text,
        "      if (rar->main_flags & MHD_ENCRYPTVER)",
        r#"      if (rar->main_flags & MHD_VOLUME) {
        archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
          "Multi-volume RAR archives are not supported");
        return (ARCHIVE_FATAL);
      }
      if (rar->main_flags & MHD_ENCRYPTVER)"#,
    );
    replace(
        &mut text,
        "  if (rar->packed_size < 0 || rar->unp_size < 0)",
        r#"  rar->unknown_size = (rar->file_flags & FHD_LARGE)
    ? rar->unp_size == -1 : rar->unp_size == UINT32_MAX;
  if (rar->unknown_size)
    rar->unp_size = INT64_MAX;
  if (rar->packed_size < 0 || rar->unp_size < 0)"#,
    );
    replace(
        &mut text,
        "  archive_entry_set_size(entry, rar->unp_size);",
        r#"  if (rar->unknown_size)
    archive_entry_unset_size(entry);
  else
    archive_entry_set_size(entry, rar->unp_size);"#,
    );
    replace(
        &mut text,
        "  case COMPRESS_METHOD_STORE:\n    ret = read_data_stored",
        r#"  case COMPRESS_METHOD_STORE:
    if (!rar->unknown_size && rar->packed_size != rar->unp_size) {
      archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
        "Stored RAR entry has inconsistent sizes");
      return (ARCHIVE_FATAL);
    }
    ret = read_data_stored"#,
    );
    replace(
        &mut text,
        "  if (rar->entry_eof || rar->offset_seek >= rar->unp_size) {",
        "  if (rar->entry_eof || (rar->compression_method != COMPRESS_METHOD_STORE && rar->offset_seek >= rar->unp_size)) {",
    );
    replace(
        &mut text,
        "        *end = lzss_position(&rar->lzss);\n        return (ARCHIVE_OK);",
        r#"        *end = lzss_position(&rar->lzss);
        if (rar->unknown_size)
          rar->unp_size = *end;
        return (ARCHIVE_OK);"#,
    );
    replace(
        &mut text,
        "      rar->filters.lastend = end;\n      if (rar->filters.lastend",
        "      rar->filters.lastend = end;\n      if (rar->unknown_size && rar->offset >= rar->unp_size && rar->bytes_uncopied == 0)\n        continue;\n      if (rar->filters.lastend",
    );
    replace(
        &mut text,
        "  case OS_WIN32:\n    rar->mode =",
        r#"  case OS_WIN32:
    if (archive_le32dec(file_header.file_attr) & 0x400) {
      archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
        "Unsafe RAR reparse point");
      return (ARCHIVE_FATAL);
    }
    rar->mode ="#,
    );
    replace(
        &mut text,
        "  if (((rar->mode) & AE_IFMT) == AE_IFLNK)\n  {",
        r#"  if (((rar->mode) & AE_IFMT) == AE_IFLNK)
  {
    archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
      "Unsafe RAR link");
    return (ARCHIVE_FATAL);"#,
    );
    fs::write(rar4, text).unwrap();

    let rar5 = source.join("archive_read_support_format_rar5.c");
    let mut text = fs::read_to_string(&rar5).unwrap();
    replace(
        &mut text,
        "\tssize_t unpacked_size;",
        "\tssize_t unpacked_size;\n\tint unknown_size;",
    );
    replace(
        &mut text,
        r#"	if(file_flags & UNKNOWN_UNPACKED_SIZE) {
		archive_set_error(&a->archive, ARCHIVE_ERRNO_PROGRAMMER,
		    "Files with unknown unpacked size are not supported");
		return ARCHIVE_FATAL;
	}"#,
        "\trar5->file.unknown_size = (file_flags & UNKNOWN_UNPACKED_SIZE) != 0;",
    );
    replace(
        &mut text,
        "\tif((file_flags & UNKNOWN_UNPACKED_SIZE) == 0) {",
        "\tif (rar5->file.unknown_size) {\n\t\trar5->file.unpacked_size = SSIZE_MAX;\n\t\tarchive_entry_unset_size(entry);\n\t} else {",
    );
    replace(
        &mut text,
        "\tif(!rar5->skip_mode && (rar5->cstate.last_write_ptr > rar5->file.unpacked_size)) {",
        r#"	const int stored = rar5->file.service > 0 || rar5->cstate.method == 0;
	if(!stored && !rar5->skip_mode &&
	    rar5->cstate.last_write_ptr > rar5->file.unpacked_size) {"#,
    );
    replace(
        &mut text,
        "\t\t\t*offset = rar5->cstate.last_write_ptr;",
        r#"			*offset = stored ? rar5->cstate.last_unstore_ptr
			    : rar5->cstate.last_write_ptr;"#,
    );
    replace(
        &mut text,
        "\tret = do_unpack(a, rar5, buff, size, offset);\n\tif(ret != ARCHIVE_OK) {",
        r#"	ret = do_unpack(a, rar5, buff, size, offset);
	if (stored) {
		if (ret != ARCHIVE_OK && ret != ARCHIVE_EOF)
			return ret;
		if (!rar5->file.unknown_size &&
		    (rar5->cstate.last_unstore_ptr > rar5->file.unpacked_size ||
		    (rar5->file.bytes_remaining == 0 &&
		    rar5->cstate.last_unstore_ptr != rar5->file.unpacked_size))) {
			archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
			    "Stored RAR5 entry has inconsistent sizes");
			return ARCHIVE_FATAL;
		}
		if (rar5->file.bytes_remaining == 0) {
			int checksum = verify_global_checksums(a);
			rar5->file.eof = 1;
			return checksum == ARCHIVE_OK ? ret : checksum;
		}
		return ret;
	}
	if (rar5->file.unknown_size) {
		/* Compressed data ends after the final block and filter output. */
		if ((ret == ARCHIVE_OK || ret == ARCHIVE_EOF) &&
		    rar5->file.bytes_remaining == 0 &&
		    rar5->cstate.block_parsing_finished &&
		    bf_is_last_block(&rar5->last_block_hdr) &&
		    cdeque_size(&rar5->cstate.filters) == 0 &&
		    rar5->cstate.last_write_ptr == rar5->cstate.write_ptr) {
			int checksum = verify_global_checksums(a);
			rar5->file.eof = 1;
			return checksum == ARCHIVE_OK ? ret : checksum;
		}
		if (ret == ARCHIVE_EOF) {
			archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
			    "Truncated RAR entry");
			return ARCHIVE_FATAL;
		}
		return ret;
	}
	if(ret != ARCHIVE_OK) {"#,
    );
    replace(
        &mut text,
        "\trar5->main.volume = (archive_flags & VOLUME) > 0;",
        r#"	if (archive_flags & VOLUME) {
		archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
		    "Multi-volume RAR archives are not supported");
		return ARCHIVE_FATAL;
	}
	rar5->main.volume = 0;"#,
    );
    replace(
        &mut text,
        "\t\tdefault:\n\t\t\t/* Unknown redir type, skip it. */",
        "\t\tdefault:\n\t\t\t/* Expose other redirections as links for Hearth to reject. */\n\t\t\tarchive_entry_set_filetype(e, AE_IFLNK);",
    );
    replace(
        &mut text,
        "\t\t/* Host OS is Windows */\n",
        r#"		/* Host OS is Windows */
		if (file_attr & 0x400) {
			archive_set_error(&a->archive, ARCHIVE_ERRNO_FILE_FORMAT,
			    "Unsafe RAR reparse point");
			return ARCHIVE_FATAL;
		}
"#,
    );
    replace(
        &mut text,
        "\tuint32_t stored_crc32;",
        "\tuint32_t stored_crc32;\n\tint has_stored_crc32;",
    );
    replace(
        &mut text,
        "\tif(file_flags & CRC32) {\n\t\trar5->file.stored_crc32 = crc;",
        "\trar5->file.has_stored_crc32 = (file_flags & CRC32) != 0;\n\tif(rar5->file.has_stored_crc32) {\n\t\trar5->file.stored_crc32 = crc;",
    );
    assert_eq!(text.matches("rar5->file.stored_crc32 > 0").count(), 2);
    text = text.replace("rar5->file.stored_crc32 > 0", "rar5->file.has_stored_crc32");
    fs::write(rar5, text).unwrap();
}

fn replace(text: &mut String, old: &str, new: &str) {
    let index = text
        .find(old)
        .expect("patch does not match pinned libarchive");
    assert!(
        !text[index + old.len()..].contains(old),
        "ambiguous libarchive patch"
    );
    text.replace_range(index..index + old.len(), new);
}
