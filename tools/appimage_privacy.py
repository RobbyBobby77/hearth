"""Prepare a private GTK copy and check the extracted Linux test bundle."""

import argparse
from pathlib import Path
import re


EXPORT = re.compile(rb'inkscape:export-filename="/home/[^"<>\x00\r\n]+"')
HOME = re.compile(rb"(?i)(?:/home/|/Users/|[a-z]:[\\/]Users[\\/])([a-z0-9_.-]+)")


def clean_gtk(data):
    # Padding keeps ELF offsets and the embedded GResource lengths intact.
    return EXPORT.subn(lambda match: b" " * len(match[0]), data)


def check(data):
    for match in HOME.finditer(data):
        # GitHub's hosted builder and Proton's virtual Windows login.
        if match[1] == b"runner" and data.startswith((b"/.cargo/", b"/work/", b"/.rustup/"), match.end()):
            continue
        if match[1].lower() != b"steamuser":
            raise ValueError("Personal home path in Linux bundle")


def check_tree(root):
    checked = 0
    gtk = False
    for path in root.rglob("*"):
        if path.is_symlink() or not path.is_file():
            continue
        try:
            check(path.read_bytes())
        except ValueError:
            # Never include the matching string in CI logs.
            raise SystemExit(f"Home path detected in {path.name}. Stopping upload.") from None
        gtk |= path.name.startswith("libgtk-3.so.")
        checked += 1
    if not gtk:
        raise SystemExit("No bundled GTK library found. Check the AppImage layout.")
    print(f"Checked {checked} files including GTK.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    prepare = commands.add_parser("prepare")
    prepare.add_argument("source", type=Path)
    prepare.add_argument("output", type=Path)
    commands.add_parser("check").add_argument("root", type=Path)
    args = parser.parse_args()
    if args.command == "prepare":
        cleaned, count = clean_gtk(args.source.read_bytes())
        check(cleaned)
        with args.output.open("xb") as output:
            output.write(cleaned)
        print(f"Removed {count} SVG export paths from the GTK build copy.")
    else:
        check_tree(args.root)
