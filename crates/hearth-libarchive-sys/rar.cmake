# This replaces libarchive/CMakeLists.txt after upstream configures the platform
# headers. Build the read core, the two RAR formats and their internal codecs.
add_library(archive_static STATIC
  archive_acl.c
  archive_blake2s_ref.c
  archive_blake2sp_ref.c
  archive_check_magic.c
  archive_crc32.c
  archive_entry.c
  archive_entry_sparse.c
  archive_entry_stat.c
  archive_entry_xattr.c
  archive_ppmd7.c
  archive_random.c
  archive_read.c
  archive_read_add_passphrase.c
  archive_read_set_options.c
  archive_options.c
  archive_read_support_format_rar.c
  archive_read_support_format_rar5.c
  archive_string.c
  archive_string_sprintf.c
  archive_time.c
  archive_util.c
  archive_virtual.c
  hearth_entry.c
)
if(WIN32 AND NOT CYGWIN)
  target_sources(archive_static PRIVATE archive_windows.c)
endif()
target_compile_definitions(archive_static PRIVATE LIBARCHIVE_STATIC)
set_target_properties(archive_static PROPERTIES OUTPUT_NAME hearth_archive)
install(TARGETS archive_static ARCHIVE DESTINATION lib)
