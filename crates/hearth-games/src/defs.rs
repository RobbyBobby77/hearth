//! Builtin game definitions.
//!
//! Store ids and folder names are taken from [Vortex (GPL-3.0)](https://github.com/Nexus-Mods/Vortex):
//! `extensions/games/game-skyrimse`, `game-fallout4`, `game-skyrimvr`,
//! `game-fallout4vr`, `game-falloutnv`, and the gamebryo `appDataPath` /
//! `mygamesPath` tables (including the GOG, Epic, and Xbox overlays).

use serde::{Deserialize, Serialize};

use hearth_core::{GameDef, GameFamily, GameId, GameStore, GameSupport, StoreIds};

/// LocalAppData and `Documents\My Games` folder names for one store.
///
/// Bethesda ships a different folder for some stores. Skyrim Special Edition
/// on GOG is `Skyrim Special Edition GOG`; the Steam copy (and
/// [`GameDef::local_app_data_dir`]) is `Skyrim Special Edition`. A store with
/// no overlay uses the folders on `GameDef`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoreLayout {
    pub store: GameStore,
    pub local_app_data_dir: Option<String>,
    pub my_games_dir: Option<String>,
}

struct FolderOverride {
    game: &'static str,
    store: GameStore,
    local_app_data: &'static str,
    my_games: &'static str,
}

/// Overlays from `gamebryo_plugin_management` and `gamebryo-savegame-management`.
/// Fallout 4 on GOG is not in those tables, so it keeps `Fallout4`.
const FOLDER_OVERRIDES: &[FolderOverride] = &[
    FolderOverride {
        game: "skyrimse",
        store: GameStore::Gog,
        local_app_data: "Skyrim Special Edition GOG",
        my_games: "Skyrim Special Edition GOG",
    },
    FolderOverride {
        game: "skyrimse",
        store: GameStore::Epic,
        local_app_data: "Skyrim Special Edition EPIC",
        my_games: "Skyrim Special Edition EPIC",
    },
    FolderOverride {
        game: "skyrimse",
        store: GameStore::Xbox,
        local_app_data: "Skyrim Special Edition MS",
        my_games: "Skyrim Special Edition MS",
    },
    FolderOverride {
        game: "fallout4",
        store: GameStore::Epic,
        local_app_data: "Fallout4 EPIC",
        my_games: "Fallout4 EPIC",
    },
    FolderOverride {
        game: "fallout4",
        store: GameStore::Xbox,
        local_app_data: "Fallout4 MS",
        my_games: "Fallout4 MS",
    },
    FolderOverride {
        game: "enderalse",
        store: GameStore::Gog,
        local_app_data: "Enderal Special Edition GOG",
        my_games: "Enderal Special Edition GOG",
    },
];

pub fn builtin_games() -> Vec<GameDef> {
    let mut games = vec![
        skyrim_se(),
        fallout_4(),
        skyrim_vr(),
        fallout_4_vr(),
        fallout_nv(),
        fallout_3(),
        oblivion(),
        oblivion_remastered(),
        starfield(),
        skyrim_legendary(),
        enderal_se(),
        baldurs_gate_3(),
        stardew_valley(),
        witcher_3(),
        sims_4(),
        cyberpunk_2077(),
        kingdom_come_2(),
        monster_hunter_world(),
        red_dead(),
        bannerlord(),
        monster_hunter_wilds(),
        elden_ring(),
        hogwarts_legacy(),
    ];
    games.extend(crate::imported::games());
    games.extend(crate::community_imported::games());
    games.extend(crate::community::games());
    games
}

pub fn find_game(id: &GameId) -> Option<GameDef> {
    builtin_games().into_iter().find(|game| &game.id == id)
}

pub fn store_layout(def: &GameDef, store: GameStore) -> StoreLayout {
    if let Some(over) = FOLDER_OVERRIDES
        .iter()
        .find(|over| over.game == def.id.as_str() && over.store == store)
    {
        return StoreLayout {
            store,
            local_app_data_dir: Some(over.local_app_data.to_string()),
            my_games_dir: Some(over.my_games.to_string()),
        };
    }
    StoreLayout {
        store,
        local_app_data_dir: def.local_app_data_dir.clone(),
        my_games_dir: def.my_games_dir.clone(),
    }
}

pub fn local_app_data_dir(def: &GameDef, store: GameStore) -> Option<String> {
    store_layout(def, store).local_app_data_dir
}

pub fn my_games_dir(def: &GameDef, store: GameStore) -> Option<String> {
    store_layout(def, store).my_games_dir
}

/// Subkey under `HKLM\SOFTWARE\WOW6432Node\Bethesda Softworks`.
#[cfg(windows)]
pub(crate) fn bethesda_registry_subkey(id: &GameId) -> Option<&'static str> {
    match id.as_str() {
        "skyrimse" => Some("Skyrim Special Edition"),
        "fallout4" => Some("Fallout4"),
        "skyrimvr" => Some("Skyrim VR"),
        "fallout4vr" => Some("Fallout 4 VR"),
        "falloutnv" => Some("falloutnv"),
        "fallout3" => Some("Fallout3"),
        "oblivion" => Some("Oblivion"),
        "skyrim" => Some("Skyrim"),
        "enderalse" => Some("Enderal Special Edition"),
        _ => None,
    }
}

struct Built<'a> {
    id: &'a str,
    name: &'a str,
    domain: &'a str,
    stores: StoreIds,
    executable: &'a str,
    script_extender: &'a str,
    local_app_data: &'a str,
    my_games: &'a str,
}

fn game(built: Built<'_>) -> GameDef {
    GameDef {
        id: GameId::new(built.id),
        name: built.name.to_string(),
        nexus_domain: built.domain.to_string(),
        family: GameFamily::Bethesda,
        support: GameSupport::Full,
        store_ids: built.stores,
        executable: built.executable.to_string(),
        required_files: vec![],
        mod_dir: "Data".to_string(),
        install_rules: Default::default(),
        script_extender: Some(built.script_extender.to_string()),
        local_app_data_dir: Some(built.local_app_data.to_string()),
        my_games_dir: Some(built.my_games.to_string()),
    }
}

fn skyrim_se() -> GameDef {
    // game-skyrimse: STEAM_ID, GOG_ID, EPIC_ID, MS_ID.
    game(Built {
        id: "skyrimse",
        name: "Skyrim Special Edition",
        domain: "skyrimspecialedition",
        stores: StoreIds {
            steam: vec![489_830],
            gog: vec!["1711230643".to_string()],
            epic: vec!["ac82db5035584c7f8a2c548d98c86b2c".to_string()],
            xbox: vec!["BethesdaSoftworks.SkyrimSE-PC".to_string()],
        },
        executable: "SkyrimSE.exe",
        script_extender: "skse64_loader.exe",
        local_app_data: "Skyrim Special Edition",
        my_games: "Skyrim Special Edition",
    })
}

fn fallout_4() -> GameDef {
    // game-fallout4: STEAM_ID, GOG_ID, EPIC_ID, MS_ID. Nexus domain is the game id.
    game(Built {
        id: "fallout4",
        name: "Fallout 4",
        domain: "fallout4",
        stores: StoreIds {
            steam: vec![377_160],
            gog: vec!["1998527297".to_string()],
            epic: vec!["61d52ce4d09d41e48800c22784d13ae8".to_string()],
            xbox: vec!["BethesdaSoftworks.Fallout4-PC".to_string()],
        },
        executable: "Fallout4.exe",
        script_extender: "f4se_loader.exe",
        local_app_data: "Fallout4",
        my_games: "Fallout4",
    })
}

fn skyrim_vr() -> GameDef {
    // game-skyrimvr. Nexus page is Skyrim SE. No GOG, Epic, or Xbox id in the extension.
    game(Built {
        id: "skyrimvr",
        name: "Skyrim VR",
        domain: "skyrimspecialedition",
        stores: StoreIds {
            steam: vec![611_670],
            ..StoreIds::default()
        },
        executable: "SkyrimVR.exe",
        script_extender: "sksevr_loader.exe",
        local_app_data: "Skyrim VR",
        my_games: "Skyrim VR",
    })
}

fn fallout_4_vr() -> GameDef {
    // game-fallout4vr. Nexus page is Fallout 4.
    game(Built {
        id: "fallout4vr",
        name: "Fallout 4 VR",
        domain: "fallout4",
        stores: StoreIds {
            steam: vec![611_660],
            ..StoreIds::default()
        },
        executable: "Fallout4VR.exe",
        script_extender: "f4sevr_loader.exe",
        local_app_data: "Fallout4VR",
        my_games: "Fallout4VR",
    })
}

fn fallout_nv() -> GameDef {
    // game-falloutnv. 22490 is the second Steam app id that extension queries
    // (the RU package). Nexus domain is `newvegas`, not the game id.
    game(Built {
        id: "falloutnv",
        name: "Fallout: New Vegas",
        domain: "newvegas",
        stores: StoreIds {
            steam: vec![22_380, 22_490],
            gog: vec!["1454587428".to_string()],
            epic: vec!["5daeb974a22a435988892319b3a4f476".to_string()],
            xbox: vec!["BethesdaSoftworks.FalloutNewVegas".to_string()],
        },
        executable: "FalloutNV.exe",
        script_extender: "nvse_loader.exe",
        local_app_data: "falloutnv",
        my_games: "FalloutNV",
    })
}

fn fallout_3() -> GameDef {
    // vortex/extensions/games/game-fallout3: base game and GOTY Steam IDs,
    // plus GOG, Epic and Xbox GOTY packages. Both editions share a Nexus page.
    game(Built {
        id: "fallout3",
        name: "Fallout 3",
        domain: "fallout3",
        stores: StoreIds {
            steam: vec![22_300, 22_370],
            gog: vec!["1454315831".into()],
            epic: vec!["adeae8bbfc94427db57c7dfecce3f1d4".into()],
            xbox: vec!["BethesdaSoftworks.Fallout3".into()],
        },
        executable: "Fallout3.exe",
        script_extender: "fose_loader.exe",
        local_app_data: "Fallout3",
        my_games: "Fallout3",
    })
}

fn oblivion() -> GameDef {
    // vortex/extensions/games/game-oblivion: classic GOTY, including Steam
    // Deluxe, GOG and the localized Xbox package.
    game(Built {
        id: "oblivion",
        name: "The Elder Scrolls IV: Oblivion",
        domain: "oblivion",
        stores: StoreIds {
            steam: vec![22_330, 900_883],
            gog: vec!["1458058109".into()],
            xbox: vec!["BethesdaSoftworks.TESOblivion-PC".into()],
            ..StoreIds::default()
        },
        executable: "Oblivion.exe",
        script_extender: "obse_loader.exe",
        local_app_data: "Oblivion",
        my_games: "Oblivion",
    })
}

fn oblivion_remastered() -> GameDef {
    use hearth_core::oblivion_remastered as obr;

    // https://github.com/Nexus-Mods/game-oblivionremastered/blob/main/src/common.ts
    GameDef {
        id: GameId::new("oblivionremastered"),
        name: "The Elder Scrolls IV: Oblivion Remastered".into(),
        nexus_domain: "oblivionremastered".into(),
        family: GameFamily::OblivionRemastered,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![2_623_190],
            xbox: vec!["BethesdaSoftworks.ProjectAltar".into()],
            ..StoreIds::default()
        },
        executable: "OblivionRemastered.exe".into(),
        required_files: vec![],
        mod_dir: obr::DATA.into(),
        install_rules: Default::default(),
        script_extender: Some(obr::OBSE_LOADER.into()),
        local_app_data_dir: None,
        my_games_dir: Some("Oblivion Remastered".into()),
    }
}

fn starfield() -> GameDef {
    // https://github.com/Nexus-Mods/game-starfield/blob/master/src/common.ts
    game(Built {
        id: "starfield",
        name: "Starfield",
        domain: "starfield",
        stores: StoreIds {
            steam: vec![1_716_740],
            xbox: vec!["BethesdaSoftworks.ProjectGold".into()],
            ..StoreIds::default()
        },
        executable: "Starfield.exe",
        script_extender: "sfse_loader.exe",
        local_app_data: "Starfield",
        my_games: "Starfield",
    })
}

fn skyrim_legendary() -> GameDef {
    // vortex/extensions/games/game-skyrim and the original Steam app;
    // Legendary Edition bundles the DLC with the same game.
    // https://store.steampowered.com/app/72850/
    game(Built {
        id: "skyrim",
        name: "Skyrim (Classic / Legendary Edition)",
        domain: "skyrim",
        stores: StoreIds {
            steam: vec![72_850],
            ..StoreIds::default()
        },
        executable: "TESV.exe",
        script_extender: "skse_loader.exe",
        local_app_data: "Skyrim",
        my_games: "Skyrim",
    })
}

fn enderal_se() -> GameDef {
    // https://github.com/ModOrganizer2/modorganizer-game_bethesda/blob/master/src/games/enderalse/gameenderalse.cpp
    // https://github.com/ModOrganizer2/modorganizer/issues/1878
    game(Built {
        id: "enderalse",
        name: "Enderal Special Edition",
        domain: "enderalspecialedition",
        stores: StoreIds {
            steam: vec![976_620],
            gog: vec!["1708684988".into()],
            ..StoreIds::default()
        },
        executable: "SkyrimSE.exe",
        script_extender: "skse64_loader.exe",
        local_app_data: "Enderal Special Edition",
        my_games: "Enderal Special Edition",
    })
}

fn baldurs_gate_3() -> GameDef {
    // https://github.com/Nexus-Mods/Vortex/tree/master/extensions/games/game-baldursgate3
    GameDef {
        id: GameId::new("baldursgate3"),
        name: "Baldur's Gate 3".into(),
        nexus_domain: "baldursgate3".into(),
        family: GameFamily::BaldursGate3,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![1_086_940],
            gog: vec!["1456460669".into()],
            ..StoreIds::default()
        },
        executable: "bin/bg3_dx11.exe".into(),
        required_files: vec![],
        mod_dir: "Mods".into(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: Some("Larian Studios/Baldur's Gate 3".into()),
        my_games_dir: None,
    }
}

fn stardew_valley() -> GameDef {
    // https://github.com/Nexus-Mods/NexusMods.App/blob/main/docs/developers/games/0001-StardewValley.md
    GameDef {
        id: GameId::new("stardewvalley"),
        name: "Stardew Valley".into(),
        nexus_domain: "stardewvalley".into(),
        family: GameFamily::Generic,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![413_150],
            gog: vec!["1453375253".into()],
            xbox: vec!["ConcernedApe.StardewValleyPC".into()],
            ..StoreIds::default()
        },
        executable: "Stardew Valley.exe".into(),
        required_files: vec![],
        mod_dir: "Mods".into(),
        install_rules: Default::default(),
        script_extender: Some("StardewModdingAPI.exe".into()),
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn witcher_3() -> GameDef {
    // https://github.com/Nexus-Mods/Vortex/blob/master/extensions/games/game-witcher3/src/index.ts
    GameDef {
        id: GameId::new("witcher3"),
        name: "The Witcher 3: Wild Hunt".into(),
        nexus_domain: "witcher3".into(),
        family: GameFamily::Generic,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![292_030, 499_450],
            gog: vec![
                "1207664663".into(),
                "1495134320".into(),
                "1207664643".into(),
            ],
            epic: vec!["725a22e15ed74735bb0d6a19f3cc82d0".into()],
            ..StoreIds::default()
        },
        executable: "bin/x64/witcher3.exe".into(),
        required_files: vec![],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn sims_4() -> GameDef {
    // Mod Organizer 2 basic games metadata (MIT).
    // https://github.com/ModOrganizer2/modorganizer-basic_games/blob/master/games/game_sims4.py
    // https://store-content.ak.epicgames.com/api/en-US/content/products/the-sims-4
    GameDef {
        id: GameId::new("thesims4"),
        name: "The Sims 4".into(),
        nexus_domain: "thesims4".into(),
        family: GameFamily::Sims4,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![1_222_670],
            epic: vec!["2a14cf8a83b149919a2399504e5686a6".into()],
            ..StoreIds::default()
        },
        executable: "Game/Bin/TS4_x64.exe".into(),
        required_files: vec![],
        mod_dir: "Mods".into(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn kingdom_come_2() -> GameDef {
    // Steam app 1771300, GOG product 1248083010, Epic catalog
    // 278984b84235407d922da634b9d7d247. Executables differ by store:
    // Bin/Win64MasterMasterSteamPGO, EpicPGO, and GogPGO, each with
    // KingdomCome.exe. The Game Pass package is DeepSilver.77536C3FE941 and
    // starts through gamelaunchhelper.exe; that build reads mods from
    // Documents\kingdomcome_mods, which Hearth does not deploy to.
    // ChemBoy1's Vortex extension (GPL-3.0):
    // https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/d5490857818bcc4516ca07e4e88ee7e6ebae9e72/game-kingdomcomedeliverance2/index.js
    // https://www.gogdb.org/product/1248083010
    GameDef {
        id: GameId::new("kingdomcomedeliverance2"),
        name: "Kingdom Come: Deliverance II".into(),
        nexus_domain: "kingdomcomedeliverance2".into(),
        family: GameFamily::KingdomCome,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![1_771_300],
            gog: vec!["1248083010".into()],
            epic: vec!["278984b84235407d922da634b9d7d247".into()],
            xbox: vec!["DeepSilver.77536C3FE941".into()],
        },
        executable: "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe".into(),
        required_files: vec![],
        mod_dir: "Mods".into(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn monster_hunter_world() -> GameDef {
    // Steam and layout reference: Nexus Mods' Vortex (GPL-3.0).
    // https://github.com/Nexus-Mods/Vortex/tree/116c8aba95ae2ef31dfdc7083eb909d611d3712a/extensions/games/game-monster-hunter-world
    GameDef {
        id: GameId::new("monsterhunterworld"),
        name: "Monster Hunter: World".into(),
        nexus_domain: "monsterhunterworld".into(),
        family: GameFamily::Generic,
        support: GameSupport::Beta,
        store_ids: StoreIds {
            steam: vec![582_010],
            ..StoreIds::default()
        },
        executable: "MonsterHunterWorld.exe".into(),
        required_files: vec![],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn red_dead() -> GameDef {
    GameDef {
        id: GameId::new("reddeadredemption2"),
        name: "Red Dead Redemption 2".into(),
        nexus_domain: "reddeadredemption2".into(),
        family: GameFamily::Generic,
        support: GameSupport::Beta,
        store_ids: StoreIds {
            steam: vec![1_174_180],
            ..StoreIds::default()
        },
        executable: "RDR2.exe".into(),
        required_files: vec!["PlayRDR2.exe".into()],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn bannerlord() -> GameDef {
    GameDef {
        id: GameId::new("mountandblade2bannerlord"),
        name: "Mount & Blade II: Bannerlord".into(),
        nexus_domain: "mountandblade2bannerlord".into(),
        family: GameFamily::Generic,
        support: GameSupport::Beta,
        store_ids: StoreIds {
            steam: vec![261_550],
            ..StoreIds::default()
        },
        executable: "bin/Win64_Shipping_Client/TaleWorlds.MountAndBlade.Launcher.exe".into(),
        required_files: vec!["bin/Win64_Shipping_Client/Bannerlord.exe".into()],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn monster_hunter_wilds() -> GameDef {
    // Steam app 2246340 and the Steam benchmark 3424520. Both ship
    // MonsterHunterWilds.exe. Vortex leaves Epic, GOG, and Xbox ids null.
    // ChemBoy1's Vortex extension (GPL-3.0):
    // https://github.com/ChemGuy1611/ChemBoy1-Vortex-Games/blob/main/game-monsterhunterwilds/index.js
    // https://steamdb.info/app/2246340/
    // https://steamdb.info/app/3424520/config/
    GameDef {
        id: GameId::new("monsterhunterwilds"),
        name: "Monster Hunter Wilds".into(),
        nexus_domain: "monsterhunterwilds".into(),
        family: GameFamily::ReEngine,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![2_246_340, 3_424_520],
            ..StoreIds::default()
        },
        executable: "MonsterHunterWilds.exe".into(),
        required_files: vec![],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn elden_ring() -> GameDef {
    // PC retail is Steam app 1245620 only. The install root is the ELDEN RING
    // folder; the game executable is Game/eldenring.exe. Nightreign and the
    // Japanese depot are different products.
    // Senjay's Vortex extension (package.json declares GPLv3):
    // https://github.com/Senjay-id/eldenring-vortex-extension/blob/47631fca/src/common.ts
    // https://steamdb.info/app/1245620/
    GameDef {
        id: GameId::new("eldenring"),
        name: "Elden Ring".into(),
        nexus_domain: "eldenring".into(),
        family: GameFamily::EldenRing,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![1_245_620],
            ..StoreIds::default()
        },
        executable: "Game/eldenring.exe".into(),
        required_files: vec![],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn hogwarts_legacy() -> GameDef {
    // Steam app 990080. The executable Vortex requires is HogwartsLegacy.exe
    // at the install root. Epic's catalog item is the AppName below. Vortex
    // does not ship a GOG product id or an Xbox package id.
    // Nexus Mods' Vortex extension (GPL-3.0):
    // https://github.com/Nexus-Mods/game-hogwartslegacy/blob/main/src/common.ts
    GameDef {
        id: GameId::new("hogwartslegacy"),
        name: "Hogwarts Legacy".into(),
        nexus_domain: "hogwartslegacy".into(),
        family: GameFamily::HogwartsLegacy,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![990_080],
            epic: vec!["fa4240e57a3c46b39f169041b7811293".into()],
            ..StoreIds::default()
        },
        executable: "HogwartsLegacy.exe".into(),
        required_files: vec![],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

fn cyberpunk_2077() -> GameDef {
    // E1337Kat and contributors' Vortex extension (GPL-3.0):
    // https://github.com/E1337Kat/cyberpunk2077_ext_redux/blob/50ffd727fb713a12ebc446fe93c80ab410663324/src/index.metadata.ts
    // Epic uses the launcher manifest's AppName, "Ginger".
    GameDef {
        id: GameId::new("cyberpunk2077"),
        name: "Cyberpunk 2077".into(),
        nexus_domain: "cyberpunk2077".into(),
        family: GameFamily::RedEngine,
        support: GameSupport::Full,
        store_ids: StoreIds {
            steam: vec![1_091_500],
            gog: vec!["1423049311".into()],
            epic: vec!["Ginger".into()],
            ..StoreIds::default()
        },
        executable: "bin/x64/Cyberpunk2077.exe".into(),
        required_files: vec![],
        mod_dir: String::new(),
        install_rules: Default::default(),
        script_extender: None,
        local_app_data_dir: None,
        my_games_dir: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn builtin_defs_are_unique_and_filled_in() {
        let games = builtin_games();
        assert!(games.len() >= 2);
        let mut ids = HashSet::new();
        for game in &games {
            assert!(
                ids.insert(game.id.as_str().to_string()),
                "duplicate {}",
                game.id
            );
            assert!(!game.id.as_str().is_empty());
            assert!(!game.name.is_empty());
            assert!(!game.nexus_domain.is_empty());
            assert!(!game.executable.is_empty());
            if game.family == GameFamily::Bethesda {
                assert!(!game.mod_dir.is_empty());
                let extender = game.script_extender.as_deref().unwrap();
                assert!(!extender.is_empty());
                assert!(!game.local_app_data_dir.as_deref().unwrap().is_empty());
                assert!(!game.my_games_dir.as_deref().unwrap().is_empty());
            }
            let stores = game.store_ids.steam.len()
                + game.store_ids.gog.len()
                + game.store_ids.epic.len()
                + game.store_ids.xbox.len();
            if game.support == GameSupport::Full {
                assert!(stores > 0, "{}", game.id);
            }
            let json = serde_json::to_string(game).unwrap();
            let back: GameDef = serde_json::from_str(&json).unwrap();
            assert_eq!(game, &back);
        }
        assert!(find_game(&GameId::new("skyrimse")).is_some());
        assert!(find_game(&GameId::new("not-a-game")).is_none());
    }

    #[test]
    fn imported_games_have_verified_domains_and_safe_install_paths() {
        use std::path::{Component, Path};

        let catalog: serde_json::Value = serde_json::from_str(include_str!(
            "../../../tools/vortex-import/nexus-domains.json"
        ))
        .unwrap();
        let games = crate::imported::games().into_iter().chain(crate::community_imported::games());
        let mut ids = HashSet::new();
        let mut domains = HashSet::new();
        for game in games {
            assert!(ids.insert(game.id.clone()), "duplicate {}", game.id);
            assert!(domains.insert(game.nexus_domain.clone()), "duplicate domain {}", game.nexus_domain);
            assert_eq!(find_game(&game.id).as_ref(), Some(&game));
            assert!(!game.id.as_str().trim().is_empty());
            assert!(!game.name.trim().is_empty());
            assert!(!game.nexus_domain.trim().is_empty());
            assert!(catalog["domains"]
                .as_array()
                .unwrap()
                .iter()
                .any(|domain| domain.as_str() == Some(game.nexus_domain.as_str())));
            assert_eq!(game.support, GameSupport::Basic);
            assert_eq!(game.family, GameFamily::Generic);
            let mut mod_types = HashSet::new();
            for target in &game.install_rules.mod_types {
                assert!(!target.name.is_empty());
                assert!(mod_types.insert(&target.name), "duplicate mod type in {}", game.id);
            }
            let rule_paths = game.install_rules.rules.iter().map(|rule| {
                &game.install_rules.location(&rule.target).expect("rule has a valid target").path
            });
            for relative in [&game.mod_dir, &game.executable]
                .into_iter()
                .chain(&game.required_files)
                .chain(rule_paths)
                .chain(game.install_rules.mod_types.iter().map(|target| &target.location.path))
            {
                assert!(!relative.is_empty());
                assert!(Path::new(relative).components().all(|part| matches!(
                    part,
                    Component::Normal(_) | Component::CurDir
                )), "unsafe path in {}: {relative}", game.id);
            }

            // Every definition can also be located by hand, including future
            // imports without store IDs.
            let install = tempfile::tempdir().unwrap();
            let exe = install.path().join(&game.executable);
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, []).unwrap();
            for relative in &game.required_files {
                let entry = install.path().join(relative);
                if !entry.exists() {
                    std::fs::create_dir_all(entry).unwrap();
                }
            }
            assert!(crate::verify_install(&game, install.path()), "{}", game.id);
        }
    }

    #[test]
    fn cyberpunk_deploys_to_the_game_root() {
        let game = find_game(&GameId::new("cyberpunk2077")).unwrap();
        assert_eq!(game.name, "Cyberpunk 2077");
        assert_eq!(game.nexus_domain, "cyberpunk2077");
        assert_eq!(game.family, GameFamily::RedEngine);
        assert_eq!(game.store_ids.steam, [1_091_500]);
        assert_eq!(game.store_ids.gog, ["1423049311"]);
        assert_eq!(game.store_ids.epic, ["Ginger"]);
        assert_eq!(game.executable, "bin/x64/Cyberpunk2077.exe");
        assert!(game.mod_dir.is_empty());
        assert!(game.script_extender.is_none());
        assert!(game.local_app_data_dir.is_none());
        assert!(game.my_games_dir.is_none());
        assert_eq!(
            serde_json::to_string(&game.family).unwrap(),
            "\"red_engine\""
        );
    }

    #[test]
    fn coral_island_matches_the_steam_layout() {
        let game = find_game(&GameId::new("coralisland")).unwrap();
        assert_eq!(game.name, "Coral Island");
        assert_eq!(game.nexus_domain, "coralisland");
        assert_eq!(game.family, GameFamily::Generic);
        assert_eq!(game.support, GameSupport::Basic);
        assert_eq!(game.store_ids.steam, [1_158_160]);
        assert!(game.store_ids.gog.is_empty());
        assert!(game.store_ids.epic.is_empty());
        assert!(game.store_ids.xbox.is_empty());
        assert_eq!(game.executable, "ProjectCoral.exe");
        assert_eq!(
            game.required_files,
            ["ProjectCoral/Binaries/Win64/ProjectCoral-Win64-Shipping.exe"]
        );
        assert_eq!(game.mod_dir, "ProjectCoral/Content/Paks/mods");
    }

    #[test]
    fn new_games_verify_the_correct_executable_and_required_companions() {
        for (id, steam) in [
            ("monsterhunterworld", 582010),
            ("reddeadredemption2", 1174180),
            ("mountandblade2bannerlord", 261550),
            ("lethalcompany", 1966720),
        ] {
            let def = find_game(&GameId::new(id)).unwrap();
            assert_eq!(def.store_ids.steam, [steam]);
            assert_eq!(def.nexus_domain, id);
            assert_eq!(def.family, GameFamily::Generic);
            // "Experimental" is what players see for games set up with Ask Hearth.
            let label = serde_json::to_string(&def.support).unwrap();
            assert_eq!(label, if id == "lethalcompany" { "\"community\"" } else { "\"beta\"" });
            let temp = tempfile::tempdir().unwrap();
            for file in std::iter::once(&def.executable).chain(&def.required_files) {
                assert!(!crate::verify_install(&def, temp.path()));
                let path = temp.path().join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, []).unwrap();
            }
            assert!(crate::verify_install(&def, temp.path()));
        }
    }

    #[test]
    fn monster_hunter_wilds_matches_the_retail_layout() {
        let game = find_game(&GameId::new("monsterhunterwilds")).unwrap();
        assert_eq!(game.name, "Monster Hunter Wilds");
        assert_eq!(game.nexus_domain, "monsterhunterwilds");
        assert_eq!(game.family, GameFamily::ReEngine);
        assert_eq!(game.store_ids.steam, [2_246_340, 3_424_520]);
        assert!(game.store_ids.gog.is_empty());
        assert!(game.store_ids.epic.is_empty());
        assert!(game.store_ids.xbox.is_empty());
        assert_eq!(game.executable, "MonsterHunterWilds.exe");
        assert!(game.mod_dir.is_empty());
        assert!(game.script_extender.is_none());
        assert_eq!(serde_json::to_string(&game.family).unwrap(), "\"re_engine\"");
    }

    #[test]
    fn elden_ring_matches_the_retail_layout() {
        let game = find_game(&GameId::new("eldenring")).unwrap();
        assert_eq!(game.name, "Elden Ring");
        assert_eq!(game.nexus_domain, "eldenring");
        assert_eq!(game.family, GameFamily::EldenRing);
        assert_eq!(game.store_ids.steam, [1_245_620]);
        assert!(game.store_ids.gog.is_empty());
        assert!(game.store_ids.epic.is_empty());
        assert!(game.store_ids.xbox.is_empty());
        assert_eq!(game.executable, "Game/eldenring.exe");
        assert!(game.mod_dir.is_empty());
        assert!(game.script_extender.is_none());
        assert_eq!(serde_json::to_string(&game.family).unwrap(), "\"elden_ring\"");
    }

    #[test]
    fn hogwarts_legacy_matches_the_retail_layout() {
        let game = find_game(&GameId::new("hogwartslegacy")).unwrap();
        assert_eq!(game.name, "Hogwarts Legacy");
        assert_eq!(game.nexus_domain, "hogwartslegacy");
        assert_eq!(game.family, GameFamily::HogwartsLegacy);
        assert_eq!(game.store_ids.steam, [990_080]);
        assert!(game.store_ids.gog.is_empty());
        assert_eq!(game.store_ids.epic, ["fa4240e57a3c46b39f169041b7811293"]);
        assert!(game.store_ids.xbox.is_empty());
        assert_eq!(game.executable, "HogwartsLegacy.exe");
        assert!(game.mod_dir.is_empty());
        assert!(game.script_extender.is_none());
        assert!(game.local_app_data_dir.is_none());
        assert!(game.my_games_dir.is_none());
        assert_eq!(serde_json::to_string(&game.family).unwrap(), "\"hogwarts_legacy\"");
    }

    #[test]
    fn kingdom_come_2_matches_the_retail_layout() {
        let game = find_game(&GameId::new("kingdomcomedeliverance2")).unwrap();
        assert_eq!(game.name, "Kingdom Come: Deliverance II");
        assert_eq!(game.nexus_domain, "kingdomcomedeliverance2");
        assert_eq!(game.family, GameFamily::KingdomCome);
        assert_eq!(game.store_ids.steam, [1_771_300]);
        assert_eq!(game.store_ids.gog, ["1248083010"]);
        assert_eq!(game.store_ids.epic, ["278984b84235407d922da634b9d7d247"]);
        assert_eq!(game.store_ids.xbox, ["DeepSilver.77536C3FE941"]);
        assert_eq!(game.executable, "Bin/Win64MasterMasterSteamPGO/KingdomCome.exe");
        assert_eq!(game.mod_dir, "Mods");
        assert!(game.script_extender.is_none());
        assert_eq!(
            serde_json::to_string(&game.family).unwrap(),
            "\"kingdom_come\""
        );
    }

    #[test]
    fn skyrim_se_matches_vortex() {
        let game = find_game(&GameId::new("skyrimse")).unwrap();
        assert_eq!(game.name, "Skyrim Special Edition");
        assert_eq!(game.nexus_domain, "skyrimspecialedition");
        assert_eq!(game.store_ids.steam, vec![489_830]);
        assert_eq!(game.store_ids.gog, ["1711230643"]);
        assert_eq!(game.store_ids.epic, ["ac82db5035584c7f8a2c548d98c86b2c"]);
        assert_eq!(game.store_ids.xbox, ["BethesdaSoftworks.SkyrimSE-PC"]);
        assert_eq!(game.executable, "SkyrimSE.exe");
        assert_eq!(game.mod_dir, "Data");
        assert_eq!(game.script_extender.as_deref(), Some("skse64_loader.exe"));
        assert_eq!(
            game.local_app_data_dir.as_deref(),
            Some("Skyrim Special Edition")
        );
        assert_eq!(game.my_games_dir.as_deref(), Some("Skyrim Special Edition"));
        assert_eq!(
            local_app_data_dir(&game, GameStore::Gog).as_deref(),
            Some("Skyrim Special Edition GOG")
        );
        assert_eq!(
            my_games_dir(&game, GameStore::Gog).as_deref(),
            Some("Skyrim Special Edition GOG")
        );
        assert_eq!(
            local_app_data_dir(&game, GameStore::Epic).as_deref(),
            Some("Skyrim Special Edition EPIC")
        );
        assert_eq!(
            local_app_data_dir(&game, GameStore::Xbox).as_deref(),
            Some("Skyrim Special Edition MS")
        );
        assert_eq!(
            local_app_data_dir(&game, GameStore::Steam).as_deref(),
            Some("Skyrim Special Edition")
        );
        let layout = store_layout(&game, GameStore::Gog);
        let back: StoreLayout =
            serde_json::from_str(&serde_json::to_string(&layout).unwrap()).unwrap();
        assert_eq!(layout, back);
    }

    #[test]
    fn fallout_4_matches_vortex() {
        let game = find_game(&GameId::new("fallout4")).unwrap();
        assert_eq!(game.nexus_domain, "fallout4");
        assert_eq!(game.store_ids.steam, vec![377_160]);
        assert_eq!(game.store_ids.gog, ["1998527297"]);
        assert_eq!(game.store_ids.epic, ["61d52ce4d09d41e48800c22784d13ae8"]);
        assert_eq!(game.store_ids.xbox, ["BethesdaSoftworks.Fallout4-PC"]);
        assert_eq!(game.executable, "Fallout4.exe");
        assert_eq!(game.script_extender.as_deref(), Some("f4se_loader.exe"));
        assert_eq!(game.local_app_data_dir.as_deref(), Some("Fallout4"));
        assert_eq!(game.my_games_dir.as_deref(), Some("Fallout4"));
        // GOG Fallout 4 has no overlay in the reference tables.
        assert_eq!(
            local_app_data_dir(&game, GameStore::Gog).as_deref(),
            Some("Fallout4")
        );
        assert_eq!(
            local_app_data_dir(&game, GameStore::Epic).as_deref(),
            Some("Fallout4 EPIC")
        );
        assert_eq!(
            my_games_dir(&game, GameStore::Xbox).as_deref(),
            Some("Fallout4 MS")
        );
    }

    #[test]
    fn vr_and_new_vegas_match_vortex() {
        let skyrim = find_game(&GameId::new("skyrimvr")).unwrap();
        assert_eq!(skyrim.store_ids.steam, vec![611_670]);
        assert!(skyrim.store_ids.gog.is_empty());
        assert!(skyrim.store_ids.epic.is_empty());
        assert!(skyrim.store_ids.xbox.is_empty());
        assert_eq!(skyrim.nexus_domain, "skyrimspecialedition");
        assert_eq!(skyrim.executable, "SkyrimVR.exe");
        assert_eq!(skyrim.script_extender.as_deref(), Some("sksevr_loader.exe"));
        assert_eq!(skyrim.local_app_data_dir.as_deref(), Some("Skyrim VR"));
        assert_eq!(skyrim.my_games_dir.as_deref(), Some("Skyrim VR"));

        let fallout = find_game(&GameId::new("fallout4vr")).unwrap();
        assert_eq!(fallout.store_ids.steam, vec![611_660]);
        assert!(fallout.store_ids.gog.is_empty());
        assert_eq!(fallout.nexus_domain, "fallout4");
        assert_eq!(fallout.executable, "Fallout4VR.exe");
        assert_eq!(
            fallout.script_extender.as_deref(),
            Some("f4sevr_loader.exe")
        );
        assert_eq!(fallout.local_app_data_dir.as_deref(), Some("Fallout4VR"));
        assert_eq!(fallout.my_games_dir.as_deref(), Some("Fallout4VR"));

        let vegas = find_game(&GameId::new("falloutnv")).unwrap();
        assert_eq!(vegas.store_ids.steam, vec![22_380, 22_490]);
        assert_eq!(vegas.store_ids.gog, ["1454587428"]);
        assert_eq!(vegas.store_ids.epic, ["5daeb974a22a435988892319b3a4f476"]);
        assert_eq!(vegas.store_ids.xbox, ["BethesdaSoftworks.FalloutNewVegas"]);
        assert_eq!(vegas.nexus_domain, "newvegas");
        assert_eq!(vegas.executable, "FalloutNV.exe");
        assert_eq!(vegas.script_extender.as_deref(), Some("nvse_loader.exe"));
        assert_eq!(vegas.local_app_data_dir.as_deref(), Some("falloutnv"));
        assert_eq!(vegas.my_games_dir.as_deref(), Some("FalloutNV"));
    }
}
