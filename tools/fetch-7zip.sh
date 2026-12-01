#!/usr/bin/env bash
# Stage the official x86-64 Linux console program and both license files.
set -euo pipefail
asset=7z2606-linux-x64.tar.xz
sha256=2b539cf067b2ad48e1baa5093dbaa8818b73542d1222a0ffde9dc5f2922ea62e
root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
scratch=$(mktemp -d)
trap 'rm -rf -- "$scratch"' EXIT
curl -fLsS --retry 3 "https://github.com/ip7z/7zip/releases/download/26.06/$asset" -o "$scratch/$asset"
(cd "$scratch" && printf '%s  %s\n' "$sha256" "$asset" | sha256sum --check --status)
tar -xJf "$scratch/$asset" -C "$scratch" 7zz License.txt
output="$root/app/src-tauri/rar-tools/linux"
mkdir -p "$output"
install -m 755 "$scratch/7zz" "$output/7zz"
install -m 644 "$scratch/License.txt" "$output/License.txt"
install -m 644 "$root/tools/licenses/7zip-LGPL-2.1.txt" "$output/LGPL-2.1.txt"
printf '%s\n' "$output/7zz"
