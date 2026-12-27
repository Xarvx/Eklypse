//! Tiendas que guardan sus datos en el registro o en `ProgramData`.

use std::fs;
use std::path::{Path, PathBuf};

use eklypse_core::game::{Game, Origin};
use windows_registry::{CURRENT_USER, Key, LOCAL_MACHINE};

use crate::stores::{self, epic_item, gaming_root, list, riot_product, xbox_config};

pub fn steam_root() -> Option<PathBuf> {
    let path = CURRENT_USER
        .open(r"Software\Valve\Steam")
        .and_then(|k| k.get_string("SteamPath"))
        .or_else(|_| machine(r"Valve\Steam").and_then(|k| k.get_string("InstallPath")))
        .ok()?;
    Some(PathBuf::from(path)).filter(|p| p.join("steamapps").is_dir())
}

/// Casi todos los lanzadores son de 32 bits y escriben en esta rama.
fn machine(path: &str) -> windows_registry::Result<Key> {
    LOCAL_MACHINE
        .open(format!(r"SOFTWARE\WOW6432Node\{path}"))
        .or_else(|_| LOCAL_MACHINE.open(format!(r"SOFTWARE\{path}")))
}

/// Subclaves de una clave, con su nombre.
fn entries(key: &Key) -> Vec<(String, Key)> {
    let names: Vec<String> = key.keys().map(Iterator::collect).unwrap_or_default();
    names.into_iter().filter_map(|n| key.open(&n).ok().map(|k| (n, k))).collect()
}

fn text(key: &Key, name: &str) -> Option<String> {
    key.get_string(name).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

fn folder(key: &Key, name: &str) -> Option<PathBuf> {
    text(key, name).map(PathBuf::from).filter(|p| p.is_dir())
}

fn file_name(path: &Path) -> Option<String> {
    Some(path.file_name()?.to_string_lossy().into_owned())
}

pub fn scan(games: &mut Vec<Game>) {
    epic(games);
    gog(games);
    ubisoft(games);
    ea(games);
    riot(games);
    blizzard(games);
    xbox(games);
}

fn program_data() -> PathBuf {
    std::env::var_os("ProgramData").map_or_else(|| r"C:\ProgramData".into(), PathBuf::from)
}

fn epic(games: &mut Vec<Game>) {
    let mut found = std::env::var_os("LOCALAPPDATA").map_or_else(Vec::new, |local| {
        stores::epic(&Path::new(&local).join("com.epicgames.eglv2"))
    });
    // Donde lo guardaba el lanzador anterior.
    let dir = program_data().join(r"Epic\EpicGamesLauncher\Data\Manifests");
    for path in list(&dir, "item") {
        if let Some(game) = fs::read_to_string(path).ok().and_then(|t| epic_item(&t))
            && game.dir.as_deref().is_some_and(Path::is_dir)
            && !found.iter().any(|known| known.id == game.id || known.dir == game.dir)
        {
            found.push(game);
        }
    }
    games.append(&mut found);
}

fn gog(games: &mut Vec<Game>) {
    let Ok(root) = machine(r"GOG.com\Games") else { return };
    for (id, key) in entries(&root) {
        // Los complementos dependen de otro juego.
        if text(&key, "dependsOn").is_some() {
            continue;
        }
        if let (Some(name), Some(dir)) = (text(&key, "gameName"), folder(&key, "path")) {
            let exe = text(&key, "exe").map(PathBuf::from);
            games.push(Game { dir: Some(dir), exe, ..Game::new(Origin::Gog, &id, name) });
        }
    }
}

fn ubisoft(games: &mut Vec<Game>) {
    let Ok(root) = machine(r"Ubisoft\Launcher\Installs") else { return };
    for (id, key) in entries(&root) {
        if let Some(dir) = folder(&key, "InstallDir")
            && let Some(name) = file_name(&dir)
        {
            games.push(Game { dir: Some(dir), ..Game::new(Origin::Ubisoft, &id, name) });
        }
    }
}

fn ea(games: &mut Vec<Game>) {
    for vendor in ["EA Games", "Electronic Arts"] {
        let Ok(root) = machine(vendor) else { continue };
        for (id, key) in entries(&root) {
            if let Some(dir) = folder(&key, "Install Dir") {
                let name = text(&key, "DisplayName").unwrap_or_else(|| id.clone());
                games.push(Game { dir: Some(dir), ..Game::new(Origin::Ea, &id, name) });
            }
        }
    }
}

fn riot(games: &mut Vec<Game>) {
    let Ok(products) = fs::read_dir(program_data().join(r"Riot Games\Metadata")) else { return };
    for product in products.flatten() {
        let key = product.file_name().to_string_lossy().into_owned();
        let file = product.path().join(format!("{key}.product_settings.yaml"));
        if let Some(game) = fs::read_to_string(file).ok().and_then(|t| riot_product(&key, &t))
            && game.dir.as_deref().is_some_and(Path::is_dir)
        {
            games.push(game);
        }
    }
}

fn blizzard(games: &mut Vec<Game>) {
    let Ok(root) = machine(r"Microsoft\Windows\CurrentVersion\Uninstall") else { return };
    for (id, key) in entries(&root) {
        if text(&key, "Publisher").as_deref() != Some("Blizzard Entertainment") {
            continue;
        }
        if let (Some(name), Some(dir)) =
            (text(&key, "DisplayName"), folder(&key, "InstallLocation"))
            && name != "Battle.net"
        {
            games.push(Game { dir: Some(dir), ..Game::new(Origin::BattleNet, &id, name) });
        }
    }
}

fn xbox(games: &mut Vec<Game>) {
    for letter in 'A'..='Z' {
        let drive = PathBuf::from(format!("{letter}:\\"));
        let Ok(marker) = fs::read(drive.join(".GamingRoot")) else { continue };
        let Some(folder) = gaming_root(&marker) else { continue };
        let Ok(installed) = fs::read_dir(drive.join(folder)) else { continue };
        for entry in installed.flatten() {
            let content = entry.path().join("Content");
            let config = fs::read(content.join("MicrosoftGame.config"));
            if let Ok(config) = config
                && let Some(game) = xbox_config(&String::from_utf8_lossy(&config), &content)
            {
                games.push(game);
            }
        }
    }
}

/// ¿Ha marcado Windows este ejecutable como juego? Lo hace la Xbox Game Bar con
/// su propia lista, que se actualiza sola.
pub fn listed(exe: &Path) -> bool {
    let Ok(root) = CURRENT_USER.open(r"System\GameConfigStore\Children") else { return false };
    let exe = exe.to_string_lossy();
    entries(&root)
        .iter()
        .filter_map(|(_, key)| text(key, "MatchedExeFullPath"))
        .any(|path| path.eq_ignore_ascii_case(&exe))
}
