import unittest

from appimage_privacy import check, clean_gtk


class AppImagePrivacyTests(unittest.TestCase):
    def test_only_export_metadata_changes(self):
        export = b'inkscape:export-filename="/home/casey/art/icon.png"'
        before = b'\x7fELF\x00<svg ' + export + b' width="16"/>\x00'
        after, count = clean_gtk(before)
        self.assertEqual(count, 1)
        self.assertEqual(after, before.replace(export, b" " * len(export)))
        self.assertEqual(clean_gtk(after), (after, 0))

    def test_unexpected_paths_block_upload_without_logging_the_match(self):
        for prefix in (b"/home/", b"/Users/", b"C:\\Users\\"):
            value = prefix + b"example-user/other"
            with self.assertRaises(ValueError) as error:
                check(clean_gtk(value)[0])
            self.assertNotIn("example-user", str(error.exception))
        check(b"/home/" + b"runner/.cargo/registry\x00/users/steamuser/game")
