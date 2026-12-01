"""Build a fake Steam library, Proton prefix, and case-mixed Skyrim archives."""
import sys
from pathlib import Path

from make_fixture import plugin, write_zip

root = Path(sys.argv[1])
commands = root / "bin"
commands.mkdir()
opener = commands / "xdg-open"
opener.write_text('#!/bin/sh\nprintf "%s\\n" "$@" > "$HEARTH_E2E_FIXTURE/opened-uri"\n')
opener.chmod(0o700)

steamapps = root / "Steam/steamapps"
game = steamapps / "common/Skyrim Special Edition"
data = game / "data"
textures = data / "Textures/Sky"
textures.mkdir(parents=True)
(game / "SkyrimSE.exe").write_bytes(b"MZ fake executable")
(data / "Skyrim.esm").write_bytes(plugin(master_flag=True))
(textures / "Cloud.DDS").write_text("vanilla")
(steamapps / "appmanifest_489830.acf").write_text(
    '"AppState" { "appid" "489830" "installdir" "Skyrim Special Edition" }'
)
user = steamapps / "compatdata/489830/pfx/drive_c/users/steamuser"
local = user / "AppData/Local/Skyrim Special Edition"
local.mkdir(parents=True)
(local / "plugins.txt").write_bytes(b"")
(user / "Documents/My Games/Skyrim Special Edition").mkdir(parents=True)

elden = steamapps / "common/ELDEN RING/game"
mod_engine = elden / "ModEngine2"
mod_engine.mkdir(parents=True)
(elden / "EldenRing.exe").write_bytes(b"MZ fake executable")
(mod_engine / "modengine2_launcher.exe").write_bytes(b"MZ fake launcher")
(mod_engine / "config_eldenring.toml").write_text("[modengine]\nexternal_dlls = []\n")
(steamapps / "appmanifest_1245620.acf").write_text(
    '"AppState" { "appid" "1245620" "installdir" "ELDEN RING" }'
)
(steamapps / "compatdata/1245620/pfx/drive_c/users/steamuser").mkdir(parents=True)

write_zip(root / "Low.zip", {
    "dAtA/Low.esp": plugin(["Skyrim.esm"]),
    "dAtA/textures/sky/cloud.dds": "low",
    "dAtA/textures/FX/first.dds": "first",
})
write_zip(root / "High.zip", {
    "DATA/tExTuReS/sKy/CLOUD.dds": "high",
    "DATA/TEXTURES/fx/second.dds": "second",
})
