//! Juegos que no dejan rastro en ninguna tienda, y programas que nunca lo son.

/// Ejecutable (en minúsculas, sin extensión), nombre e identificador en Steam.
const GAMES: &[(&str, &str, Option<u32>)] = &[
    ("cs2", "Counter-Strike 2", Some(730)),
    ("dota2", "Dota 2", Some(570)),
    ("escapefromtarkov", "Escape from Tarkov", None),
    ("fifa23", "FIFA 23", Some(1_811_260)),
    ("fivem", "FiveM", None),
    ("fortniteclient-win64-shipping", "Fortnite", None),
    ("genshinimpact", "Genshin Impact", None),
    ("yuanshen", "Genshin Impact", None),
    ("gta5", "Grand Theft Auto V", Some(271_590)),
    ("gta5_enhanced", "Grand Theft Auto V Enhanced", Some(3_240_220)),
    ("hl2", "Half-Life 2", Some(220)),
    ("league of legends", "League of Legends", None),
    ("minecraft.windows", "Minecraft", None),
    ("osu!", "osu!", None),
    ("overwatch", "Overwatch 2", Some(2_357_570)),
    ("robloxplayerbeta", "Roblox", None),
    ("rocketleague", "Rocket League", Some(252_950)),
    ("r5apex", "Apex Legends", Some(1_172_470)),
    ("r5apex_dx12", "Apex Legends", Some(1_172_470)),
    ("starrail", "Honkai: Star Rail", None),
    ("valorant-win64-shipping", "VALORANT", None),
    ("warframe.x64", "Warframe", Some(230_410)),
    ("wow", "World of Warcraft", None),
    ("wowclassic", "World of Warcraft Classic", None),
    ("zenlesszonezero", "Zenless Zone Zero", None),
    // Emuladores.
    ("azahar", "Azahar", None),
    ("cemu", "Cemu", None),
    ("citra-qt", "Citra", None),
    ("dolphin", "Dolphin", None),
    ("duckstation-qt-x64-releaseltcg", "DuckStation", None),
    ("mgba", "mGBA", None),
    ("melonds", "melonDS", None),
    ("pcsx2-qt", "PCSX2", None),
    ("ppssppwindows64", "PPSSPP", None),
    ("retroarch", "RetroArch", Some(1_118_310)),
    ("rpcs3", "RPCS3", None),
    ("ryujinx", "Ryujinx", None),
    ("xemu", "xemu", None),
    ("xenia", "Xenia", None),
    ("xenia_canary", "Xenia", None),
];

pub fn game(stem: &str) -> Option<(&'static str, Option<u32>)> {
    GAMES.iter().find(|(exe, _, _)| *exe == stem).map(|(_, name, app)| (*name, *app))
}

/// Minecraft Java se ejecuta como `javaw.exe`: solo lo delata su título.
pub fn java(stem: &str, title: &str) -> Option<&'static str> {
    if stem != "javaw" && stem != "java" {
        return None;
    }
    let clients = ["Minecraft", "Lunar Client", "Badlion Minecraft Client", "Feather"];
    let launcher = title.to_ascii_lowercase().contains("launcher");
    (!launcher && clients.iter().any(|c| title.starts_with(c))).then_some("Minecraft")
}

/// Trozos del nombre que delatan a un programa de apoyo, no al juego.
const HELPERS: &[&str] = &[
    "anticheat",
    "battleye",
    "beservice",
    "bugreport",
    "bugsplat",
    "cefprocess",
    "cefsharp",
    "crash",
    "dotnet",
    "dxsetup",
    "easyanti",
    "eosoverlay",
    "errorreport",
    "installer",
    "launcher",
    "overlay",
    "redist",
    "setup",
    "subprocess",
    "touchup",
    "unins",
    "updater",
    "webhelper",
    "webview",
];

/// Programas conocidos que no son juegos aunque lo parezcan.
const PROGRAMS: &[&str] = &[
    "applicationframehost",
    "battle.net",
    "blender",
    "brave",
    "chrome",
    "code",
    "devenv",
    "discord",
    "eadesktop",
    "eklypse",
    "epicgameslauncher",
    "explorer",
    "firefox",
    "galaxyclient",
    "godot",
    "goggalaxy",
    "itch",
    "msedge",
    "obs64",
    "opera",
    "origin",
    "playnite.desktopapp",
    "playnite.fullscreenapp",
    "riotclientservices",
    "riotclientux",
    "riotclientuxrender",
    "leagueclient",
    "leagueclientux",
    "leagueclientuxrender",
    "robloxstudiobeta",
    "searchhost",
    "shellexperiencehost",
    "spotify",
    "steam",
    "ubisoftconnect",
    "unity",
    "unity hub",
    "unrealeditor",
    "ue4editor",
    "upc",
    "vivaldi",
    "vlc",
    "wallpaper32",
    "wallpaper64",
    "xboxpcapp",
];

pub fn excluded(stem: &str) -> bool {
    PROGRAMS.contains(&stem) || HELPERS.iter().any(|h| stem.contains(h))
}

/// En Steam pero no son juegos: herramientas, creación y fondos de pantalla.
const STEAM_TOOLS: &[u32] = &[
    228_980,   // Steamworks Common Redistributables
    431_960,   // Wallpaper Engine
    250_820,   // SteamVR
    365_670,   // Blender
    404_790,   // Godot Engine
    431_730,   // Aseprite
    607_380,   // Lossless Scaling (antiguo)
    993_090,   // Lossless Scaling
    1_905_180, // OBS Studio
    629_520,   // Soundpad
    388_080,   // Borderless Gaming
    280_680,   // Krita
    1_070_560, // Steam Linux Runtime
    1_391_110, 1_628_350, 223_850,   // 3DMark
    363_890,   // RPG Maker MV
    1_096_900, // RPG Maker MZ
    1_494_460, // ShareX (Steam)
    400_040, 1_173_770, // Pixel Composer
];

pub fn steam_tool(app: u32, name: &str) -> bool {
    STEAM_TOOLS.contains(&app)
        || ["Proton ", "Steam Linux Runtime", "Steamworks "].iter().any(|p| name.starts_with(p))
        || ["Crosshair X", "Pixel Studio"].iter().any(|t| name.starts_with(t))
        || name.ends_with(" SDK")
        || name.ends_with("Dedicated Server")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn las_tablas_estan_en_minusculas() {
        let all = GAMES.iter().map(|g| g.0).chain(HELPERS.iter().copied());
        for name in all.chain(PROGRAMS.iter().copied()) {
            assert_eq!(name, name.to_lowercase());
        }
        assert!(GAMES.iter().all(|g| !excluded(g.0)), "un juego conocido está excluido");
    }

    #[test]
    fn minecraft_java() {
        assert_eq!(java("javaw", "Minecraft 1.21.4 - Un jugador"), Some("Minecraft"));
        assert_eq!(java("javaw", "Minecraft Launcher"), None);
        assert_eq!(java("javaw", "IntelliJ IDEA"), None);
        assert_eq!(java("chrome", "Minecraft Wiki"), None);
    }

    #[test]
    fn programas_de_apoyo() {
        for stem in ["unitycrashhandler64", "steam", "start_protected_game_launcher", "unins000"] {
            assert!(excluded(stem), "{stem}");
        }
        for stem in ["hades2", "eldenring", "celeste"] {
            assert!(!excluded(stem), "{stem}");
        }
    }
}
