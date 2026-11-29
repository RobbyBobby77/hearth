# RAR fixtures

The existing `stored.rar`, `compressed.rar`, and `symlink.rar` are Hearth
fixtures. They cover a stored RAR4 member, compressed solid RAR5 members,
and a RAR5 symlink.

These fixtures are based on the
[libarchive 3.8.11 test suite](https://github.com/libarchive/libarchive/tree/v3.8.11/libarchive/test)
under its BSD-2-Clause distribution license. The libarchive notice is
included in the source tree at `crates/hearth-libarchive-sys/NOTICE`.

| Hearth fixture | Source and transformation |
| --- | --- |
| `rar4-unicode.rar` | `test_read_format_rar_unicode.rar.uu`, decoded and trimmed to the four regular entries and directories |
| `rar5-unicode.rar` | `test_read_format_rar5_unicode.rar.uu`, decoded and trimmed to the regular file |
| `rar4-encrypted.rar` | `test_read_format_rar4_encrypted.rar.uu`, decoded unchanged |
| `rar5-encrypted-names.rar` | `test_read_format_rar5_encrypted_filenames.rar.uu`, decoded unchanged |
| `rar5-multi-volume.rar` | Main volume header from `test_read_format_rar5_multiarchive.part01.rar.uu` |
| `rar5-unknown-size.rar` | `test_read_format_rar5_compressed.rar.uu`, with the unpacked size marked unknown and the header CRC updated |

`rar4-unknown-size.rar` is Hearth's `stored.rar` with its unpacked size
replaced by the unknown-size sentinel and its header CRC updated.

`rar4-solid.rar` is the unchanged
[`solid_simple_rar300.rar` fixture from rars v0.13.1](https://github.com/bitplane/rars/blob/v0.13.1/crates/rars/tests/fixtures/rar15_40/rar300/solid_simple_rar300.rar).
It contains two short text files. Its license is in `LICENSE.rars`.


The following RAR5 fixtures were generated for Hearth from synthetic data.
Each has a single method-0 member, `stored.txt`, containing the ASCII bytes
`hearth stored RAR5\n`. The headers use CRC-32 over their length and contents.

| Hearth fixture | Construction |
| --- | --- |
| `rar5-stored.rar` | The file header declares the payload length and its CRC-32. |
| `rar5-stored-unknown-size.rar` | The file header sets the unknown-size flag and uses zero for the unused unpacked-size field. It still declares the packed size and payload CRC. |
| `rar5-stored-bad-crc.rar` | The file header declares the payload length but flips the low bit of the payload CRC. The header CRC is valid. |
| `rar5-stored-zero-crc.rar` | Derived from `rar5-stored.rar` with the CRC-present flag intact. Its declared CRC is zero, its unchanged payload has a nonzero CRC, and its header CRC was recomputed. |
