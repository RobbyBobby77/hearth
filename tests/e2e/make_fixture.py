"""Builds a fake Skyrim SE install + test mod archives for Hearth end-to-end tests.

Usage: python -I make_fixture.py <empty output dir>
"""
import struct
import sys
import zipfile
from pathlib import Path


def plugin(masters=(), master_flag=False, light=False, oblivion=False):
    """Minimal TES4 record with HEDR and MAST/DATA pairs."""
    sub = b"HEDR" + struct.pack("<H", 12) + struct.pack("<fII", 1.0 if oblivion else 1.71, 0, 0x800)
    for m in masters:
        name = m.encode("cp1252") + b"\0"
        sub += b"MAST" + struct.pack("<H", len(name)) + name
        sub += b"DATA" + struct.pack("<H", 8) + struct.pack("<Q", 0)
    flags = (0x1 if master_flag else 0) | (0x200 if light else 0)
    header = b"TES4" + struct.pack("<IIII", len(sub), flags, 0, 0)
    if not oblivion:
        header += struct.pack("<HH", 44, 0)
    return header + sub


def write_zip(path: Path, files: dict):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_DEFLATED) as z:
        for name, data in files.items():
            z.writestr(name, data)


MODULE_CONFIG = """<?xml version="1.0" encoding="utf-8"?>
<config xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="http://qconsulting.ca/fo3/ModConfig5.0.xsd">
  <moduleName>Lighting Overhaul</moduleName>
  <requiredInstallFiles>
    <folder source="Core" destination="" />
  </requiredInstallFiles>
  <installSteps order="Explicit">
    <installStep name="Main">
      <optionalFileGroups order="Explicit">
        <group name="Brightness" type="SelectExactlyOne">
          <plugins order="Explicit">
            <plugin name="Standard">
              <description>Balanced interior lighting.</description>
              <image path="images\\standard.png" />
              <files><folder source="Standard" destination="" /></files>
              <typeDescriptor><type name="Recommended" /></typeDescriptor>
            </plugin>
            <plugin name="Dark">
              <description>Darker dungeons. Bring a torch.</description>
              <files><folder source="Dark" destination="" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
        <group name="Extras" type="SelectAny">
          <plugins order="Explicit">
            <plugin name="Candle smoke">
              <description>Adds smoke to candles.</description>
              <files><file source="Extras\\smoke.nif" destination="meshes\\fx\\smoke.nif" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
</config>
"""

# Two steps, so a click on a later step must not send the wizard back to the first.
SEASONS_CONFIG = """<?xml version="1.0" encoding="utf-8"?>
<config>
  <moduleName>Seasons</moduleName>
  <installSteps order="Explicit">
    <installStep name="Season">
      <optionalFileGroups order="Explicit">
        <group name="Season" type="SelectExactlyOne">
          <plugins order="Explicit">
            <plugin name="Summer">
              <description>Long days.</description>
              <files><folder source="Summer" destination="" /></files>
              <typeDescriptor><type name="Recommended" /></typeDescriptor>
            </plugin>
            <plugin name="Winter">
              <description>Snow everywhere.</description>
              <files><folder source="Winter" destination="" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
    <installStep name="Conditions">
      <optionalFileGroups order="Explicit">
        <group name="Weather" type="SelectAny">
          <plugins order="Explicit">
            <plugin name="Heavy rain">
              <description>More rain.</description>
              <files><folder source="Rain" destination="" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
            <plugin name="Thick fog">
              <description>More fog.</description>
              <files><folder source="Fog" destination="" /></files>
              <typeDescriptor><type name="Optional" /></typeDescriptor>
            </plugin>
          </plugins>
        </group>
      </optionalFileGroups>
    </installStep>
  </installSteps>
</config>
"""

# 1x1 PNG so the FOMOD image path resolves to a real image.
PNG = bytes.fromhex(
    "89504e470d0a1a0a0000000d4948445200000001000000010806000000"
    "1f15c4890000000d49444154789c6360f8cfc0f01f0005010201a5a9"
    "c1e60000000049454e44ae426082"
)


def main():
    out = Path(sys.argv[1])
    game = out / "game" / "Skyrim Special Edition"
    data = game / "Data"
    (data / "textures" / "sky").mkdir(parents=True)
    (game / "SkyrimSE.exe").write_bytes(b"MZ fake skyrim executable")
    for name in ["Skyrim.esm", "Update.esm", "Dawnguard.esm", "HearthFires.esm", "Dragonborn.esm"]:
        masters = [] if name == "Skyrim.esm" else ["Skyrim.esm"]
        (data / name).write_bytes(plugin(masters, master_flag=True))
    # An original game file a mod will overwrite (tests backup/restore on purge).
    (data / "textures" / "sky" / "cloud.dds").write_bytes(b"ORIGINAL CLOUD TEXTURE")

    (out / "localappdata").mkdir()
    arch = out / "archives"
    arch.mkdir()

    write_zip(arch / "Better Armor-1234-1-0-1700000000.zip", {
        "BetterArmor.esp": plugin(["Skyrim.esm"]),
        "textures/armor/iron.dds": b"better iron",
        "textures/sky/cloud.dds": b"BETTER CLOUD",
    })
    write_zip(arch / "Wrapped Mod.zip", {
        "Wrapped Mod v2/Data/Wrapped.esp": plugin(["Skyrim.esm", "Update.esm"]),
        "Wrapped Mod v2/Data/meshes/wrapped/rock.nif": b"rock mesh",
        "Wrapped Mod v2/readme.txt": b"read me",
    })
    write_zip(arch / "Lighting FOMOD.zip", {
        "fomod/ModuleConfig.xml": MODULE_CONFIG.encode("utf-8"),
        "fomod/info.xml": b"<fomod><Name>Lighting Overhaul</Name><Author>Tester</Author><Version>2.0</Version></fomod>",
        "images/standard.png": PNG,
        "Core/LightingCore.esm": plugin(["Skyrim.esm"], master_flag=True),
        "Standard/Lighting.esp": plugin(["Skyrim.esm", "LightingCore.esm"]),
        "Standard/textures/light/glow.dds": b"standard glow",
        "Dark/Lighting.esp": plugin(["Skyrim.esm", "LightingCore.esm"]),
        "Dark/textures/light/glow.dds": b"dark glow",
        "Extras/smoke.nif": b"smoke",
    })
    write_zip(arch / "Seasons FOMOD.zip", {
        "fomod/ModuleConfig.xml": SEASONS_CONFIG.encode("utf-8"),
        "Summer/textures/seasons/season.dds": b"summer",
        "Winter/textures/seasons/season.dds": b"winter",
        "Rain/textures/seasons/rain.dds": b"rain",
        "Fog/textures/seasons/fog.dds": b"fog",
    })
    write_zip(arch / "Iron Retexture-5678-2-1-1700000001.zip", {
        "textures/armor/iron.dds": b"retextured iron (should win over Better Armor)",
    })
    write_zip(arch / "Addon Needs Master.zip", {
        "Addon.esp": plugin(["Skyrim.esm", "MissingMaster.esp"]),
    })
    make_collection(out, arch)
    make_cyberpunk(out)
    make_oblivion_remastered(out)
    make_kcd2(out)
    make_monster_hunter_wilds(out)
    make_game_packages(out)
    make_elden_ring(out)
    make_hogwarts_legacy(out)
    make_basic_games(out)
    make_example_quest(out)
    make_skyrim_documents(out)
    print(out)


def make_basic_games(out):
    game = out / "game" / "Kerbal Space Program"
    (game / "GameData" / "Squad").mkdir(parents=True)
    (game / "KSP_x64.exe").write_bytes(b"MZ fake Kerbal executable")
    elex = out / "game" / "Elex" / "system"
    elex.mkdir(parents=True)
    (elex / "ELEX.exe").write_bytes(b"MZ fake Elex executable")
    archives = out / "archives" / "basic"
    for game_id, name in [
        ("kerbalspaceprogram", "GameData/ExampleParts/Parts/part.cfg"),
        ("stateofdecay", "libs/example.xml"),
        ("breakingwheel", "Example/level.json"),
        ("elex", "wrapped/Example.pak"),
    ]:
        folder = archives / game_id
        folder.mkdir(parents=True)
        write_zip(folder / "Example.zip", {name: b"example mod"})


def wstr(text: str) -> bytes:
    raw = text.encode("utf-8")
    return struct.pack("<H", len(raw)) + raw


def skyrim_se_save() -> bytes:
    """Uncompressed Skyrim SE .ess. Magic is the 13-byte UESP form, no extra NUL.

    Header size counts the fields after that u32, including the SE compression
    word. formVersion 78 includes a light-plugin block. Screenshot is 1x1 RGBA.
    """
    fields = b"".join([
        struct.pack("<I", 12),
        struct.pack("<I", 7),
        wstr("Hearth"),
        struct.pack("<I", 12),
        wstr("Whiterun"),
        wstr("1.05.00"),
        wstr("Nord"),
        struct.pack("<H", 1),
        struct.pack("<f", 0.0),
        struct.pack("<f", 100.0),
        struct.pack("<Q", (1_577_836_800 + 11_644_473_600) * 10_000_000),
        struct.pack("<I", 1),
        struct.pack("<I", 1),
        struct.pack("<H", 0),
    ])
    plugins = ["Skyrim.esm", "BetterArmor.esp"]
    info = bytes([len(plugins)]) + b"".join(wstr(name) for name in plugins)
    info += struct.pack("<H", 1) + wstr("Ghost.esl")
    body = bytes([78]) + struct.pack("<I", len(info)) + info
    return b"TESV_SAVEGAME" + struct.pack("<I", len(fields)) + fields + bytes([0x3C, 0x3C, 0x3C, 0x3C]) + body


def make_example_quest(out: Path):
    """A Unity game Hearth doesn't know, in Steam, and a BepInEx mod for it."""
    steamapps = out / "Steam" / "steamapps"
    game = steamapps / "common" / "Example Quest"
    (game / "ExampleQuest_Data" / "Managed").mkdir(parents=True)
    (game / "ExampleQuest.exe").write_bytes(b"MZ fake unity game")
    (game / "UnityPlayer.dll").write_bytes(b"MZ fake unity player")
    (game / "ExampleQuest_Data" / "globalgamemanagers").write_bytes(b"\0")
    (steamapps / "appmanifest_999999.acf").write_text(
        '"AppState"\n{\n\t"appid"\t\t"999999"\n\t"name"\t\t"Example Quest"\n'
        '\t"StateFlags"\t\t"4"\n\t"installdir"\t\t"Example Quest"\n}\n', encoding="utf-8")
    write_zip(out / "nexusfiles" / "Better Lanterns 1.2.zip", {
        "BetterLanterns.dll": b"MZ\0BepInEx\0",
        "README.txt": b"Needs BepInEx 5. Put the dll in BepInEx/plugins.",
    })


def make_skyrim_documents(out: Path):
    """INI files and saves under the sandbox Documents folder, never the real one."""
    docs = out / "documents" / "My Games" / "Skyrim Special Edition"
    saves = docs / "Saves"
    saves.mkdir(parents=True)
    (docs / "Skyrim.ini").write_text("[General]\nsTest=shared\n", encoding="utf-8")
    (docs / "SkyrimPrefs.ini").write_text("[Display]\niSize W=1920\niSize H=1080\n", encoding="utf-8")
    (docs / "SkyrimCustom.ini").write_text("[General]\n", encoding="utf-8")
    (saves / "Quicksave.ess").write_bytes(skyrim_se_save())
    (saves / "Quicksave.skse").write_bytes(b"SKSE")
    (saves / "Broken.ess").write_bytes(b"this is not a save\x00\xff")


def red_archive(hashes):
    """Tiny RED4 .archive: 40-byte header, customDataLength 0, then the file table.

    Matches WolvenKit's ArchiveWriter at tag 8.6. Each record is a NameHash64
    plus 48 zero bytes. Tests share a hash so load order has a real conflict.
    """
    count = len(hashes)
    index_pos = 44
    index = struct.pack("<IIQIII", 8, count * 56, 0, count, 0, 0)
    index += b"".join(struct.pack("<Q", value) + bytes(48) for value in hashes)
    header = struct.pack("<4sIQIQIQ", b"RDAR", 12, index_pos, len(index), 0, 0, index_pos + len(index))
    return header + struct.pack("<I", 0) + index


def make_cyberpunk(out: Path):
    """A fake Cyberpunk 2077 install plus one archive per common mod type."""
    game = out / "game" / "Cyberpunk 2077"
    (game / "bin" / "x64").mkdir(parents=True)
    (game / "bin" / "x64" / "Cyberpunk2077.exe").write_bytes(b"MZ fake cyberpunk")
    cp = out / "archives" / "cyberpunk"
    cp.mkdir(parents=True)
    write_zip(cp / "Better Lights-1234-1-0-1700000002.zip", {"BetterLights.archive": b"RDAR archive"})
    write_zip(cp / "Alpha Clothes-9-1-0-1700000003.zip", {"AlphaClothes.archive": red_archive([1, 100])})
    write_zip(cp / "Zebra Clothes-8-1-0-1700000004.zip", {"ZebraClothes.archive": red_archive([1, 200])})
    write_zip(cp / "Hotkeys CET.zip", {
        "HotkeysMod/init.lua": b"print('hotkeys')",
        "HotkeysMod/config.json": b"{}",
    })
    write_zip(cp / "Fast Travel Script.zip", {"FastTravel.reds": b"// redscript"})
    write_zip(cp / "Cyber Engine Tweaks.zip", {
        "bin/x64/plugins/cyber_engine_tweaks.asi": b"CET loader",
        "bin/x64/plugins/cyber_engine_tweaks/scripts/autoexec.lua": b"-- cet",
    })


def stored_pak(entries: dict) -> bytes:
    """A stored zip. KCD2 paks are zips; the game overlays entry paths."""
    import io
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", compression=zipfile.ZIP_STORED) as z:
        for name, data in entries.items():
            z.writestr(name, data)
    return buf.getvalue()


def make_kcd2(out: Path):
    """A fake Kingdom Come: Deliverance II install and the common mod shapes."""
    game = out / "game" / "KingdomComeDeliverance2"
    exe = game / "Bin" / "Win64MasterMasterSteamPGO"
    exe.mkdir(parents=True)
    (exe / "KingdomCome.exe").write_bytes(b"MZ fake kcd2")
    mods = game / "Mods"
    mods.mkdir()
    # Trailing newline so purge can prove it restored this file, not Hearth's rewrite.
    (mods / "mod_order.txt").write_bytes(b"workshop_example\n")
    kcd = out / "archives" / "kcd2"
    kcd.mkdir(parents=True)
    manifest = (
        '<?xml version="1.0" encoding="us-ascii"?>\n'
        "<kcd_mod><info><name>Tourist</name><modid>tourist_mod</modid>"
        "<version>1.0</version></info></kcd_mod>\n"
    ).encode("ascii")
    # Same path, different bytes: the later mod really replaces the file.
    # An identical copy is boilerplate and is not an override.
    tourist_pak = stored_pak({"Scripts/Item.xml": b"<item/>"})
    loose_pak = stored_pak({"Scripts/Item.xml": b"<item changed/>"})
    write_zip(kcd / "Tourist-1-1-0-1700000001.zip", {
        "Cool Mod/mod.manifest": manifest,
        "Cool Mod/Data/tourist.pak": tourist_pak,
        "Cool Mod/readme.txt": b"readme",
    })
    write_zip(kcd / "Loose Pak-2-1-0-1700000002.zip", {
        "Data/loose.pak": loose_pak,
        "notes.txt": b"notes",
    })
    write_zip(kcd / "User Cfg-3-1-0-1700000003.zip", {
        "user.cfg": b"sys_maxfps = 60\n",
    })


def make_game_packages(out: Path):
    archive = out / "archives" / "packages"
    archive.mkdir(parents=True)
    for name in ["MonsterHunterWorld.exe", "PlayRDR2.exe", "RDR2.exe", "Lethal Company.exe",
                 "re4.exe", "Schedule I.exe", "Megabonk.exe",
                 "bin/Win64_Shipping_Client/TaleWorlds.MountAndBlade.Launcher.exe",
                 "bin/Win64_Shipping_Client/Bannerlord.exe"]:
        folder = {"MonsterHunterWorld.exe": "World", "Lethal Company.exe": "Lethal",
                  "re4.exe": "VillageSquare", "Schedule I.exe": "Schedule", "Megabonk.exe": "Megabonk",
                  "PlayRDR2.exe": "RedDead", "RDR2.exe": "RedDead"}.get(name, "steamapps/common/Bannerlord")
        exe = out / "game" / folder / name
        exe.parent.mkdir(parents=True, exist_ok=True)
        exe.write_bytes(b"fake game")
    for folder, exe, project in [
        ("ManualSample", "Game.exe", "Game"),
        ("Expedition", "Expedition33_Steam.exe", "Sandfall"),
        ("Borderlands", "OakGame/Binaries/Win64/Borderlands4.exe", "OakGame"),
    ]:
        root = out / "game" / folder
        (root / exe).parent.mkdir(parents=True, exist_ok=True)
        (root / exe).write_bytes(b"fake game")
        paks = root / project / "Content/Paks"
        paks.mkdir(parents=True)
        (paks / "Original.pak").write_bytes(b"original")
    write_zip(archive / "Outfit.zip", {
        "Outfit.pak": b"pak", "Outfit.ucas": b"data", "Outfit.utoc": b"index",
        "Mods/Outfit/Scripts/main.lua": b"fake script",
    })
    write_zip(archive / "Original.zip", {"Original.pak": b"replacement"})
    make_bannerlord(out)
    (out / "game/World/dinput8.dll").write_bytes(b"original")
    write_zip(archive / "Armor.zip", {
        "Pack/nativePC/plugins/armor.dll": b"plugin",
        "Pack/modinfo.ini": b"name=Armor\n",
        "Pack/preview.png": PNG,
        "Pack/Mod page.url": b"[InternetShortcut]\n",
        "Pack/Screenshots/1.png": PNG,
    })
    write_zip(archive / "Loader.zip", {file: b"loader" for file in ["loader.dll", "loader-config.json", "dinput8.dll"]})
    write_zip(archive / "Horse.zip", {"lml/Horse/install.xml": b"<install/>", "Horse.asi": b"script"})
    write_zip(archive / "Kingdom.zip", {
        "Modules/Extra/SubModule.xml": b'<Module><Id value="Extra"/><DependedModules><DependedModule Id="Library"/></DependedModules></Module>',
        "Modules/Library/SubModule.xml": b'<Module><Id value="Library"/></Module>',
    })
    write_zip(archive / "Fleet.zip", {
        "Modules/Fleet/SubModule.xml": b'<Module><Id value="Fleet"/><DependedModules><DependedModule Id="Quarry"/></DependedModules></Module>',
    })
    write_zip(archive / "Missing.zip", {
        "Modules/Quest/SubModule.xml": b'<Module><Id value="Quest"/><DependedModules><DependedModule Id="MissingLib"/></DependedModules></Module>',
    })
    write_zip(archive / "Script.zip", {"Script.lua": b"fake script"})
    write_zip(archive / "Labelled.zip", {"Mods/Example.dll": b"fake mod"})
    write_zip(archive / "Tool.zip", {
        "Tool.dll": b"fake plugin", "manifest.json": b"{}", "icon.png": PNG, "README.md": b"readme",
    })


def make_bannerlord(out: Path):
    """Bannerlord's modules in a Steam library, with an expansion, two Workshop
    mods and the list its own launcher keeps."""
    steam = out / "game/steamapps"
    official, optional = (f'<ModuleType value="{kind}"/>' for kind in ["Official", "OfficialOptional"])
    # Id, folder, tags, and whether the launcher has it turned on.
    modules = [
        ("Native", "Native", official, True),
        ("SandBoxCore", "SandBoxCore", official, True),
        ("CustomBattle", "CustomBattle", official, False),
        ("Sandbox", "SandBox", official, True),
        ("StoryMode", "StoryMode", official, True),
        ("NavalDLC", "NavalDLC", optional, True),
        ("Taverns", "1", '<Name value="Tavern Keepers"/>', True),
        ("Quarry", "2", "", False),
    ]
    rows = ""
    for name, folder, tags, on in modules:
        parent = "workshop/content/261550" if folder.isdigit() else "common/Bannerlord/Modules"
        module = steam / parent / folder
        module.mkdir(parents=True)
        (module / "SubModule.xml").write_text(f'<Module><Id value="{name}"/>{tags}</Module>')
        rows += f"<UserModData><Id>{name}</Id><IsSelected>{str(on).lower()}</IsSelected></UserModData>"
    configs = out / "documents/Mount and Blade II Bannerlord/Configs"
    configs.mkdir(parents=True)
    (configs / "LauncherData.xml").write_text(
        f"<UserData><SingleplayerData><ModDatas>{rows}</ModDatas></SingleplayerData></UserData>"
    )


def make_monster_hunter_wilds(out: Path):
    """A fake Monster Hunter Wilds install and the common mod shapes.

    The chunk paks stand in for Capcom's files. Mods must not replace them.
    """
    game = out / "game" / "MonsterHunterWilds"
    game.mkdir(parents=True)
    (game / "MonsterHunterWilds.exe").write_bytes(b"MZ fake wilds")
    (game / "re_chunk_000.pak").write_bytes(b"ORIGINAL CHUNK")
    (game / "re_chunk_000.pak.sub_000.pak.patch_001.pak").write_bytes(b"ORIGINAL PATCH")
    (game / "nvngx_dlss.dll").write_bytes(b"ORIGINAL DLSS")
    wilds = out / "archives" / "wilds"
    wilds.mkdir(parents=True)
    write_zip(wilds / "Fluffy Armor-1-1-0-1700000001.zip", {
        "Armor/modinfo.ini": b"[mod]\nname=Armor\n",
        "Armor/natives/STM/player/body.tex": b"BODY TEX",
        "Armor/readme.txt": b"readme",
        "Armor/preview.png": PNG,
    })
    write_zip(wilds / "Loose Lua-2-1-0-1700000002.zip", {
        "scripts/mark.lua": b"print('mark')\n",
    })
    write_zip(wilds / "Cool Pak-3-1-0-1700000003.zip", {
        "Cool Armor.pak": b"PAK BYTES",
        "readme.md": b"readme",
    })
    write_zip(wilds / "Patch Pak-4-1-0-1700000004.zip", {
        "re_chunk_000.pak.sub_000.pak.patch_016.pak": b"PATCH 016",
    })
    write_zip(wilds / "REFramework-5-1-0-1700000005.zip", {
        "dinput8.dll": b"REFRAMEWORK",
        "reframework/plugins/sample.dll": b"PLUGIN",
        "readme.txt": b"extract dinput8.dll",
    })
    write_zip(wilds / "DLSS-6-1-0-1700000006.zip", {
        "nvngx_dlss.dll": b"NEW DLSS",
    })


def make_elden_ring(out: Path):
    """A fake Elden Ring install plus Mod Engine 2, Seamless Co-op, and asset mods.

    Game/regulation.bin and the pre-seeded config must survive installs and come
    back on purge. The loader zip's config must not replace the live file.
    """
    game = out / "game" / "EldenRing" / "Game"
    game.mkdir(parents=True)
    (game / "eldenring.exe").write_bytes(b"MZ fake elden ring")
    (game / "start_protected_game.exe").write_bytes(b"MZ protected")
    (game / "regulation.bin").write_bytes(b"ORIGINAL REG")
    me2 = game / "modengine2"
    me2.mkdir()
    (me2 / "config_eldenring.toml").write_text(
        "# ORIGINAL TOML\n"
        "[modengine]\n"
        "debug = false\n"
        "external_dlls = [\n"
        "  \"custom_hook.dll\",\n"
        "]\n"
        "\n"
        "[extension.mod_loader]\n"
        "enabled = true\n"
        "loose_params = false\n"
        "mods = [\n"
        "  { enabled = true, name = \"default\", path = \"mod\" },\n"
        "]\n"
        "\n"
        "[extension.scylla_hide]\n"
        "enabled = false\n",
        encoding="utf-8",
    )
    elden = out / "archives" / "elden"
    elden.mkdir(parents=True)
    write_zip(elden / "Merchant-1-1-0-1700000001.zip", {
        "Merchant/regulation.bin": b"MERCHANT REG",
        "Merchant/readme.txt": b"readme",
    })
    write_zip(elden / "ModEngine-2.1.0.0-win64.zip", {
        "ModEngine-2.1.0.0-win64/modengine2_launcher.exe": b"MZ me2",
        "ModEngine-2.1.0.0-win64/modengine2/bin/modengine2.dll": b"ME2 DLL",
        "ModEngine-2.1.0.0-win64/modengine2/crashpad/crashpad_handler.exe": b"MZ crashpad",
        "ModEngine-2.1.0.0-win64/launchmod_eldenring.bat": b"@echo off\n",
        "ModEngine-2.1.0.0-win64/config_eldenring.toml": b"SHIPPED CONFIG\n",
        "ModEngine-2.1.0.0-win64/mod/readme.txt": b"example mod",
    })
    write_zip(elden / "Cleavers-2-1-0-1700000002.zip", {
        "Cleavers/regulation.bin": b"CLEAVERS REG",
        "Cleavers/Parts/wp_a_0000.partsbnd.dcx": b"PARTS",
    })
    write_zip(elden / "Seamless-510-1-0-1700000003.zip", {
        "ersc_launcher.exe": b"MZ ersc",
        "SeamlessCoop/ersc_settings.ini": b"[settings]\n",
        "SeamlessCoop/ersc.dll": b"ERSC",
        "readme.txt": b"seamless readme",
    })
    write_zip(elden / "Hook-4-1-0-1700000004.zip", {
        "hook.dll": b"HOOK",
        "hook.ini": b"hook=1\n",
    })


def make_hogwarts_legacy(out: Path):
    """A fake Hogwarts Legacy install. The official pak must survive mods and purge."""
    game = out / "game" / "HogwartsLegacy"
    game.mkdir(parents=True)
    (game / "HogwartsLegacy.exe").write_bytes(b"MZ fake hogwarts")
    paks = game / "Phoenix" / "Content" / "Paks"
    paks.mkdir(parents=True)
    (paks / "pakchunk0-Windows.pak").write_bytes(b"ORIGINAL PAK")
    hog = out / "archives" / "hogwarts"
    hog.mkdir(parents=True)
    write_zip(hog / "Lanterns-1-1-0-1700000001.zip", {
        "Lanterns/outfit_P.pak": b"LANTERN OUTFIT",
        "Lanterns/lanterns_P.pak": b"LANTERN PAK",
        "Lanterns/lanterns_P.ucas": b"LANTERN UCAS",
        "Lanterns/lanterns_P.utoc": b"LANTERN UTOC",
        "Lanterns/readme.txt": b"readme",
    })
    write_zip(hog / "Robes-2-1-0-1700000002.zip", {
        "Robes/outfit_P.pak": b"ROBE OUTFIT",
        "Robes/robes_P.pak": b"ROBE PAK",
    })
    write_zip(hog / "Spells-3-1-0-1700000003.zip", {
        "Spells/Scripts/main.lua": b"print('spell')\n",
        "Spells/enabled.txt": b"1\n",
        "readme.txt": b"lua readme",
    })
    write_zip(hog / "RE-UE4SS-4-1-0-1700000004.zip", {
        "dwmapi.dll": b"DWMAP",
        "UE4SS.dll": b"UE4SS",
        "Mods/mods.txt": b"Keybinds : 1\r\nCheatManagerEnablerMod : 1\r\n",
        "Mods/Keybinds/Scripts/main.lua": b"print('keys')\n",
    })
    write_zip(hog / "Logic-5-1-0-1700000005.zip", {
        "Apparition/ue4sslogicmod.info": b"logic",
        "Apparition/spell.pak": b"LOGIC PAK",
        "Apparition/spell.ucas": b"LOGIC UCAS",
        "Apparition/spell.utoc": b"LOGIC UTOC",
    })


def make_oblivion_remastered(out: Path):
    steam = out / "game" / "Oblivion Remastered"
    xbox = out / "game" / "Xbox Oblivion Remastered" / "Content"
    for root, platform in [(steam, "Win64"), (xbox, "WinGDK")]:
        unreal = root / "OblivionRemastered"
        binaries = unreal / "Binaries" / platform
        binaries.mkdir(parents=True)
        (binaries / f"OblivionRemastered-{platform}-Shipping.exe").write_bytes(b"MZ fixture")
        data = unreal / "Content" / "Dev" / "ObvData" / "Data"
        data.mkdir(parents=True)
        (data / "Oblivion.esm").write_bytes(plugin(master_flag=True, oblivion=True))
        (data / "Knights.esp").write_bytes(plugin(["Oblivion.esm"], oblivion=True))
        (data / "Plugins.txt").write_bytes(b"Oblivion.esm\r\nKnights.esp\r\n")
        paks = unreal / "Content" / "Paks"
        paks.mkdir()
        (paks / "pakchunk0-Windows.pak").write_bytes(b"base game pak")
    (steam / "OblivionRemastered.exe").write_bytes(b"MZ fixture")
    (xbox / "gamelaunchhelper.exe").write_bytes(b"MZ fixture")
    (steam / "OblivionRemastered" / "Content" / "Paks" / "Misplaced.pak").write_bytes(b"external mod")
    # The game keeps its INIs and saves under Documents, not the install.
    docs = out / "documents" / "My Games" / "Oblivion Remastered" / "Saved"
    (docs / "Config" / "Windows").mkdir(parents=True)
    (docs / "Config" / "Windows" / "Engine.ini").write_text("[Core.System]\nfixture=documents\n", encoding="utf-8")
    (docs / "SaveGames").mkdir()
    (docs / "SaveGames" / "Save 3, Playing Time 0.42.07 - Casey - Weye, Level 4.sav").write_bytes(b"GVAS fixture")
    arch = out / "archives" / "oblivionremastered"
    arch.mkdir()
    write_zip(arch / "Hybrid.zip", {
        "Hybrid/Data/Trails.esp": plugin(["Oblivion.esm"], oblivion=True),
        "Hybrid/Data/Trails.bsa": b"archive",
        "Hybrid/Data/Plugins.txt": b"packaged list must never replace the active list",
        "Hybrid/Content/Paks/Trails.pak": b"UE asset",
        "Hybrid/Content/Paks/Trails.utoc": b"container index",
        "Hybrid/Content/Paks/Trails.ucas": b"container data",
        "Hybrid/Mods/TrailMenu/Scripts/main.lua": b"-- fixture LUA",
        "Hybrid/Mods/TrailBackend/dlls/main.dll": b"fixture DLL",
        "Hybrid/Data/MagicLoader/Trails.json": b"{}",
    })
    write_zip(arch / "Missing Master.zip", {
        "Roads.esm": plugin(["Oblivion.esm", "Absent.esm"], master_flag=True, oblivion=True),
    })
    write_zip(arch / "OBSE Addon.zip", {
        "OBSE/Plugins/TrailOBSE.dll": b"fixture OBSE DLL",
    })
    write_zip(arch / "UE4SS.zip", {
        "dwmapi.dll": b"fixture proxy",
        "ue4ss/UE4SS.dll": b"fixture framework",
    })
    write_zip(arch / "OBSE64.zip", {
        "obse64_loader.exe": b"MZ fixture",
        "obse64_1_2.dll": b"fixture runtime",
    })


def make_collection(out: Path, arch: Path):
    """Files served by the mock Nexus server, plus a collection archive."""
    import hashlib
    import json
    import shutil

    files = out / "nexusfiles"
    files.mkdir()
    for name in ["Better Armor-1234-1-0-1700000000.zip", "Lighting FOMOD.zip"]:
        shutil.copy(arch / name, files / name)
    write_zip(files / "Better Armor 1.1.zip", {
        "BetterArmor.esp": plugin(["Skyrim.esm"]),
        "textures/armor/iron.dds": b"updated iron",
    })
    write_zip(files / "Optional Snow.zip", {"textures/snow/snow.dds": b"snow"})
    write_zip(files / "Woven Banners.zip", {
        "textures/banners/banner.dds": b"old banner",
        "textures/banners/retired.dds": b"retired banner",
    })
    write_zip(files / "Woven Banners 1.3.zip", {
        "textures/banners/banner.dds": b"new banner",
        "textures/banners/trim.dds": b"new trim",
    })
    lantern_option = """<plugin name="{name}">
      <files><file source="{source}" destination="textures/lanterns/glass.dds"/></files>
      <typeDescriptor><type name="{type}"/></typeDescriptor>
    </plugin>"""
    warm = lantern_option.format(name="Warm", source="warm.dds", type="Recommended")
    frost = lantern_option.format(name="Frost", source="frost.dds", type="Optional")
    for name, version, options in [
        ("Winter Lanterns.zip", "old", warm + frost),
        ("Winter Lanterns 2.1.zip", "new", frost + warm),
        # The old Frost choice is missing, so an update must ask again.
        ("Winter Lanterns choices.zip", "new", warm + frost.replace("Frost", "Blue")),
    ]:
        installer = f"""<config><moduleName>Winter Lanterns</moduleName>
          <installSteps><installStep name="Light"><optionalFileGroups>
            <group name="Glass" type="SelectExactlyOne"><plugins>{options}</plugins></group>
          </optionalFileGroups></installStep></installSteps>
        </config>"""
        write_zip(files / name, {
            "fomod/ModuleConfig.xml": installer.encode(),
            "warm.dds": f"{version} warm glass".encode(),
            "frost.dds": f"{version} frost glass".encode(),
        })

    def meta(name):
        data = (files / name).read_bytes()
        return hashlib.md5(data).hexdigest(), len(data)

    armor_md5, armor_size = meta("Better Armor-1234-1-0-1700000000.zip")
    light_md5, light_size = meta("Lighting FOMOD.zip")
    snow_md5, snow_size = meta("Optional Snow.zip")
    nexus = lambda mod, file, md5, size, logical: {
        "type": "nexus", "modId": mod, "fileId": file, "md5": md5, "fileSize": size,
        "logicalFilename": logical, "updatePolicy": "exact",
    }
    manifest = {
        "info": {"author": "Tester", "authorUrl": "", "name": "Test Collection", "description": "A test.",
                 "installInstructions": "", "domainName": "skyrimspecialedition", "gameVersions": []},
        "mods": [
            {"name": "Better Armor", "version": "1.0", "optional": False, "domainName": "skyrimspecialedition",
             "source": nexus(1234, 11, armor_md5, armor_size, "Better Armor"), "author": "Armorer", "phase": 0},
            {"name": "Lighting Overhaul", "version": "2.0", "optional": False, "domainName": "skyrimspecialedition",
             "source": nexus(2222, 22, light_md5, light_size, "Lighting Overhaul"), "author": "Tester", "phase": 1,
             "choices": {"type": "fomod", "options": [{"name": "Main", "groups": [
                 {"name": "Brightness", "choices": [{"name": "Dark", "idx": 1}]},
                 {"name": "Extras", "choices": [{"name": "Candle smoke", "idx": 0}]}]}]}},
            {"name": "Bundled Tweaks", "version": "1", "optional": False, "domainName": "skyrimspecialedition",
             "source": {"type": "bundle", "fileExpression": "BundledTweaks.zip"}, "phase": 0},
            {"name": "Optional Snow", "version": "1.1", "optional": True, "domainName": "skyrimspecialedition",
             "source": nexus(3333, 33, snow_md5, snow_size, "Optional Snow"), "author": "Snowy", "phase": 0},
            {"name": "ENB Binaries", "version": "0.5", "optional": False, "domainName": "skyrimspecialedition",
             "source": {"type": "browse", "url": "https://enbdev.com/",
                        "instructions": "Download the latest ENB and copy d3d11.dll into the game folder."}, "phase": 0},
        ],
        # Better Armor loads after (overrides) Lighting Overhaul.
        "modRules": [{"type": "after",
                      "source": {"logicalFileName": "Better Armor", "versionMatch": "*"},
                      "reference": {"logicalFileName": "Lighting Overhaul", "versionMatch": "*"}}],
        "plugins": [{"name": "BetterArmor.esp", "enabled": True}, {"name": "Lighting.esp", "enabled": False}],
        "pluginRules": {"plugins": [], "groups": []},
    }
    bundled = {}
    tmp = out / "bundled.zip"
    write_zip(tmp, {"Tweaks.esp": plugin(["Skyrim.esm"]), "textures/tweaks/t.dds": b"tweak"})
    bundled["bundled/BundledTweaks.zip"] = tmp.read_bytes()
    tmp.unlink()
    write_zip(files / "collection.zip", {"collection.json": json.dumps(manifest, indent=2).encode("utf-8"), **bundled})

    # A local collection whose bundled archive has two candidate mod folders,
    # so the player has to pick one. It also uses Lighting Overhaul, which
    # Test Collection installed, so removing Test Collection must keep it.
    choices = out / "choices.zip"
    write_zip(choices, {"Option A/textures/choice/choice.dds": b"option a",
                        "Option B/textures/choice/choice.dds": b"option b"})
    root_manifest = {
        "info": {"author": "Tester", "authorUrl": "", "name": "Folder Pick", "description": "",
                 "installInstructions": "", "domainName": "skyrimspecialedition", "gameVersions": []},
        "mods": [{"name": "Choice Pack", "version": "1", "optional": False, "domainName": "skyrimspecialedition",
                  "source": {"type": "bundle", "fileExpression": "Choices.zip"}, "phase": 0},
                 {"name": "Lighting Overhaul", "version": "2.0", "optional": False, "domainName": "skyrimspecialedition",
                  "source": nexus(2222, 22, light_md5, light_size, "Lighting Overhaul"), "author": "Tester", "phase": 0}],
        "modRules": [], "plugins": [], "pluginRules": {"plugins": [], "groups": []},
    }
    write_zip(out / "root-collection.zip", {"collection.json": json.dumps(root_manifest, indent=2).encode("utf-8"),
                                            "bundled/Choices.zip": choices.read_bytes()})
    choices.unlink()


if __name__ == "__main__":
    main()
