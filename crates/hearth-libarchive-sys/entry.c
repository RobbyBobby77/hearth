#include "archive.h"
#include "archive_entry.h"

/* libarchive's mode_t ABI varies between platforms. */
int hearth_rar_entry_kind(struct archive_entry *entry)
{
    if (archive_entry_hardlink_is_set(entry) ||
        archive_entry_symlink(entry) || archive_entry_symlink_w(entry))
        return 0;

    switch (archive_entry_filetype(entry)) {
        case AE_IFREG: return 1;
        case AE_IFDIR: return 2;
        default: return 0;
    }
}
