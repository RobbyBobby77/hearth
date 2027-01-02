#!/usr/bin/env bash
# Starts a built Hearth AppImage on a virtual display and checks that it
# really runs: the window opens, the interface draws, the log records the
# start, and the bundled 7-Zip works. Uses a throwaway home and data folder,
# so it never sees a real Steam library or real Hearth data.
#
#   tools/smoke-appimage.sh <folder with the .AppImage> <output folder>
#
# Needs Xvfb, xdotool, ImageMagick and dbus-run-session. Writes
# screenshot.png and app.log to the output folder.
set -euo pipefail

src=$(cd "$1" && pwd)
out=$(mkdir -p "$2" && cd "$2" && pwd)
appimage=$(ls "$src"/*.AppImage | head -n 1)
chmod +x "$appimage"

work=$(mktemp -d)
export HOME="$work/home" HEARTH_DATA_DIR="$work/data"
export XDG_CONFIG_HOME="$HOME/.config" XDG_DATA_HOME="$HOME/.local/share" XDG_CACHE_HOME="$HOME/.cache"
export XDG_RUNTIME_DIR="$work/run"
mkdir -p "$HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
# Containers have no FUSE; the AppImage unpacks itself instead.
export APPIMAGE_EXTRACT_AND_RUN=1

# ImageMagick 7 (Arch, Fedora) uses "magick"; 6 (Ubuntu) has separate tools.
if command -v magick >/dev/null; then im() { magick "$@"; }; shot() { magick import "$@"; }
else im() { convert "$@"; }; shot() { import "$@"; }; fi

fail() { echo "FAIL  $*" >&2; exit 1; }

# Names the libraries this system lacks, for a failed start.
missing_libraries() {
  (cd "$work" && "$appimage" --appimage-extract >/dev/null 2>&1) || return 0
  local root="$work/squashfs-root" dirs
  dirs=$(find "$root" -name '*.so*' -printf '%h\n' 2>/dev/null | sort -u | paste -sd:)
  LD_LIBRARY_PATH="$dirs" ldd "$root/usr/bin/hearth-app" 2>/dev/null | grep 'not found' >&2 || true
}
pass() { echo "PASS  $*"; }

echo "== $(. /etc/os-release && echo "$PRETTY_NAME")"
echo "== $(basename "$appimage")"

Xvfb :99 -screen 0 1280x800x24 -nolisten tcp >"$out/xvfb.log" 2>&1 &
xvfb=$!
export DISPLAY=:99
for _ in $(seq 1 50); do xdotool getdisplaygeometry >/dev/null 2>&1 && break; sleep 0.2; done

# Its own session, so cleanup stops exactly what this script started.
setsid dbus-run-session -- "$appimage" >"$out/app.log" 2>&1 &
app=$!
cleanup() {
  kill -- "-$app" 2>/dev/null || true
  sleep 1
  kill -9 -- "-$app" 2>/dev/null || true
  kill "$xvfb" 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

window=""
for _ in $(seq 1 90); do
  kill -0 "$app" 2>/dev/null || { cat "$out/app.log" >&2; missing_libraries; fail "Firefellow exited before its window opened"; }
  window=$(xdotool search --name '^Firefellow$' 2>/dev/null | head -n 1 || true)
  [ -n "$window" ] && break
  sleep 1
done
[ -n "$window" ] || { cat "$out/app.log" >&2; fail "no Firefellow window after 90 seconds"; }
pass "window opened"

# Give the web view time to load and draw the first screen.
sleep 12
kill -0 "$app" 2>/dev/null || { cat "$out/app.log" >&2; fail "Firefellow exited after opening its window"; }
pass "still running 12 seconds later"

shot -window root "$out/screenshot.png"
# A blank or single-colour screen means the interface never drew.
spread=$(im "$out/screenshot.png" -colorspace Gray -format '%[fx:standard_deviation]' info:)
awk -v s="$spread" 'BEGIN { exit !(s > 0.02) }' || fail "the screen is blank (spread $spread)"
colors=$(im "$out/screenshot.png" -format '%k' info:)
[ "$colors" -gt 64 ] || fail "the screen has only $colors colours; the interface didn't draw"
pass "interface drew ($colors colours)"

grep -q "starting Hearth" "$HEARTH_DATA_DIR"/logs/hearth.log* || fail "the log has no start entry"
pass "log records the start"

[ -d "$work/squashfs-root" ] || (cd "$work" && "$appimage" --appimage-extract >/dev/null)
sevenzip=$(find "$work/squashfs-root" -type f -name 7zz | head -n 1)
[ -n "$sevenzip" ] || fail "the bundled 7zz is missing"
"$sevenzip" i >/dev/null || fail "the bundled 7zz doesn't run"
pass "bundled 7-Zip runs"
