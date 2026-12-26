//! Qué ha instalado cada tienda.
//!
//! Se leen los mismos archivos y claves que usan sus propios lanzadores.

use std::fs;
use std::path::{Path, PathBuf};

use eklypse_core::game::{Game, Origin};

use crate::{known, vdf};

/// Todos los juegos instalados. Tarda unos milisegundos con el disco en caché.
pub fn scan() -> Vec<Game> {
    let mut games = Vec::new();
    if let Some(root) = steam_root() {
        steam(&root, &mut games);
    }
    #[cfg(windows)]
    crate::win::stores::scan(&mut games);
    games
}

#[cfg(windows)]
fn steam_root() -> Option<PathBuf> {
    crate::win::stores::steam_root()
}

#[cfg(not(windows))]
fn steam_root() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    [".local/share/Steam", ".steam/steam", ".var/app/com.valvesoftware.Steam/data/Steam"]
        .iter()
        .map(|p| home.join(p))
        .find(|p| p.join("steamapps").is_dir())
}

fn steam(root: &Path, games: &mut Vec<Game>) {
    let mut folders = vec![root.to_owned()];
    if let Ok(text) = fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
        let tree = vdf::parse(&text);
        let list = tree.child("libraryfolders").map_or(&[][..], |n| &n.children);
        folders.extend(list.iter().filter_map(|(_, n)| n.get("path")).map(PathBuf::from));
    }
    let mut seen = Vec::new();
    for folder in folders {
        let apps = folder.join("steamapps");
        // La biblioteca principal aparece también en la lista.
        let Ok(real) = apps.canonicalize() else { continue };
        if seen.contains(&real) {
            continue;
        }
        seen.push(real);
        for path in list(&apps, "acf") {
            if let Some(game) = fs::read_to_string(path).ok().and_then(|t| steam_app(&t, &apps)) {
                games.push(Game { cover: steam_cover(root, game.steam_app), ..game });
            }
        }
    }
}

fn steam_app(manifest: &str, apps: &Path) -> Option<Game> {
    let tree = vdf::parse(manifest);
    let app = tree.child("AppState")?;
    let id: u32 = app.get("appid")?.parse().ok()?;
    let name = app.get("name")?;
    if known::steam_tool(id, name) {
        return None;
    }
    let dir = apps.join("common").join(app.get("installdir")?);
    // Un manifiesto sin carpeta es una descarga pendiente o un resto.
    dir.is_dir().then(|| Game {
        dir: Some(dir),
        steam_app: Some(id),
        ..Game::new(Origin::Steam, &id.to_string(), name)
    })
}

/// Carátula vertical que Steam ya ha descargado. La ruta ha cambiado con los
/// años: suelta, en una carpeta por juego o en otra más con un código.
pub fn steam_cover(root: &Path, app: Option<u32>) -> Option<PathBuf> {
    let app = app?;
    let cache = root.join("appcache/librarycache");
    let old = cache.join(format!("{app}_library_600x900.jpg"));
    if old.is_file() {
        return Some(old);
    }
    let dir = cache.join(app.to_string());
    let names = ["library_600x900.jpg", "library_600x900_2x.jpg", "library_capsule.jpg"];
    let mut dirs = vec![dir.clone()];
    dirs.extend(fs::read_dir(&dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
    names.iter().find_map(|n| dirs.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

pub(crate) fn list(dir: &Path, extension: &str) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension)))
        .collect()
}

/// Manifiesto de Epic, en JSON.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn epic_item(text: &str) -> Option<Game> {
    let item: serde_json::Value = serde_json::from_str(text).ok()?;
    let text = |key: &str| item.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty());
    let app = text("AppName")?;
    // Los complementos y el propio Unreal Engine también tienen manifiesto.
    let addon = text("MainGameAppName").is_some_and(|main| main != app);
    let categories = item.get("AppCategories").and_then(|v| v.as_array());
    let game = categories.is_none_or(|c| c.is_empty() || c.iter().any(|v| v == "games"));
    if addon || !game || item.get("bIsIncompleteInstall") == Some(&true.into()) {
        return None;
    }
    let dir = PathBuf::from(text("InstallLocation")?);
    Some(Game {
        exe: text("LaunchExecutable").map(|e| dir.join(e)),
        dir: Some(dir),
        ..Game::new(Origin::Epic, app, text("DisplayName")?)
    })
}

/// Ajustes de un producto de Riot, en YAML muy simple.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn riot_product(key: &str, text: &str) -> Option<Game> {
    let value = |name: &str| {
        let line = text.lines().find_map(|l| l.trim().strip_prefix(name)?.strip_prefix(':'))?;
        Some(line.trim().trim_matches('"').to_owned()).filter(|v| !v.is_empty())
    };
    let dir = PathBuf::from(value("product_install_full_path")?);
    let name = match key.split('.').next()? {
        "valorant" => "VALORANT".to_owned(),
        "league_of_legends" => "League of Legends".to_owned(),
        "bacon" => "Legends of Runeterra".to_owned(),
        "lion" => "2XKO".to_owned(),
        _ => value("shortcut_name")?.trim_end_matches(".lnk").to_owned(),
    };
    if name == "Riot Client" {
        return None;
    }
    Some(Game { dir: Some(dir), ..Game::new(Origin::Riot, key, name) })
}

/// `MicrosoftGame.config`, el manifiesto de los juegos de Xbox para PC.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn xbox_config(text: &str, content: &Path) -> Option<Game> {
    let id = attribute(text, "Identity", "Name")?;
    let folder = content.parent()?.file_name()?.to_string_lossy().into_owned();
    // «ms-resource:» apunta a una traducción que está en otro archivo.
    let name = attribute(text, "ShellVisuals", "DefaultDisplayName")
        .filter(|n| !n.starts_with("ms-resource"))
        .unwrap_or(folder);
    let picture = ["Square480x480Logo", "StoreLogo", "Square150x150Logo"]
        .iter()
        .filter_map(|key| attribute(text, "ShellVisuals", key))
        .map(|p| content.join(p.replace('\\', "/")))
        .find(|p| p.is_file());
    Some(Game {
        dir: Some(content.to_owned()),
        exe: attribute(text, "Executable", "Name").map(|e| content.join(e)),
        cover: picture,
        ..Game::new(Origin::Xbox, &id, name)
    })
}

/// Atributo de la primera etiqueta con ese nombre. No es un lector de XML: para
/// tres campos de un archivo conocido no compensa traer uno.
#[cfg_attr(not(windows), allow(dead_code))]
fn attribute(xml: &str, tag: &str, name: &str) -> Option<String> {
    let mut rest = xml;
    loop {
        let start = rest.find(&format!("<{tag}"))? + tag.len() + 1;
        rest = &rest[start..];
        if !rest.starts_with(|c: char| c.is_whitespace()) {
            continue;
        }
        let body = &rest[..rest.find('>')?];
        for (at, _) in body.match_indices(name) {
            let before = body[..at].ends_with(|c: char| c.is_whitespace());
            let value = body[at + name.len()..].trim_start().strip_prefix('=').map(str::trim_start);
            if let (true, Some(value)) = (before, value) {
                let quote = value.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                let value = &value[1..];
                let raw = &value[..value.find(quote)?];
                let text = raw
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&");
                return Some(text);
            }
        }
        return None;
    }
}

/// Ruta que guarda `.GamingRoot` en cada disco con juegos de Xbox.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn gaming_root(data: &[u8]) -> Option<String> {
    let text = data.strip_prefix(b"RGBX")?.get(4..)?;
    let units = text.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]]));
    let units: Vec<u16> = units.take_while(|u| *u != 0).collect();
    Some(String::from_utf16_lossy(&units)).filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biblioteca_de_steam() {
        let root = std::env::temp_dir().join(format!("ek-steam-{}", std::process::id()));
        let other = root.join("otra");
        for dir in ["steamapps/common/Hades II", "appcache/librarycache/1145350/abc123"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::create_dir_all(other.join("steamapps/common/Celeste")).unwrap();
        let acf = |id: u32, name: &str| {
            format!(r#""AppState" {{ "appid" "{id}" "name" "{name}" "installdir" "{name}" }}"#)
        };
        let library = format!(
            r#""libraryfolders" {{ "0" {{ "path" "{0}" }} "1" {{ "path" "{1}" }} }}"#,
            root.to_string_lossy().replace('\\', "\\\\"),
            other.to_string_lossy().replace('\\', "\\\\")
        );
        let write = |path: PathBuf, text: String| fs::write(path, text).unwrap();
        write(root.join("steamapps/libraryfolders.vdf"), library);
        write(root.join("steamapps/appmanifest_1145350.acf"), acf(1_145_350, "Hades II"));
        write(root.join("steamapps/appmanifest_228980.acf"), acf(228_980, "Steamworks Common"));
        write(root.join("steamapps/appmanifest_7.acf"), acf(7, "Sin descargar"));
        write(other.join("steamapps/appmanifest_504230.acf"), acf(504_230, "Celeste"));
        let cover = root.join("appcache/librarycache/1145350/abc123/library_600x900.jpg");
        write(cover.clone(), String::new());

        let mut games = Vec::new();
        steam(&root, &mut games);
        fs::remove_dir_all(&root).unwrap();
        games.sort_by(|a, b| a.name.cmp(&b.name));
        let names: Vec<_> = games.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Celeste", "Hades II"]);
        assert_eq!(games[1].id, "steam-1145350");
        assert_eq!(games[1].cover.as_deref(), Some(cover.as_path()));
        assert_eq!(games[0].cover, None);
    }

    #[test]
    fn manifiesto_de_epic() {
        let item = |extra: &str| {
            format!(
                r#"{{"AppName":"Sugar","DisplayName":"Rocket League","InstallLocation":"D:\\RL",
                "LaunchExecutable":"Binaries/RL.exe","AppCategories":["public","games"]{extra}}}"#
            )
        };
        let game = epic_item(&item("")).unwrap();
        assert_eq!((game.id.as_str(), game.name.as_str()), ("epic-sugar", "Rocket League"));
        assert!(epic_item(&item(r#","MainGameAppName":"Otro""#)).is_none());
        assert!(epic_item(&item(r#","bIsIncompleteInstall":true"#)).is_none());
        assert!(epic_item("{").is_none());
    }

    #[test]
    fn producto_de_riot() {
        let yaml = "product_install_full_path: \"C:/Riot Games/VALORANT/live\"\nshortcut_name: \"VALORANT.lnk\"\n";
        let game = riot_product("valorant.live", yaml).unwrap();
        assert_eq!(game.name, "VALORANT");
        assert_eq!(game.dir.unwrap(), Path::new("C:/Riot Games/VALORANT/live"));
        assert!(riot_product("x", "nada: 1").is_none());
    }

    #[test]
    fn manifiesto_de_xbox() {
        let xml = r#"<?xml version="1.0"?><Game configVersion="1">
            <Identity Name="Estudio.Juego" Publisher="CN=X" Version="1.0"/>
            <ExecutableList><Executable Name="Bin\Juego.exe" Id="Game"/></ExecutableList>
            <ShellVisuals DefaultDisplayName="Tom &amp; Ana" StoreLogo="a.png"/></Game>"#;
        let game = xbox_config(xml, Path::new("C:/XboxGames/Carpeta/Content")).unwrap();
        assert_eq!((game.id.as_str(), game.name.as_str()), ("xbox-estudio-juego", "Tom & Ana"));
        let xml = xml.replace("Tom &amp; Ana", "ms-resource:Nombre");
        let game = xbox_config(&xml, Path::new("C:/XboxGames/Carpeta/Content")).unwrap();
        assert_eq!(game.name, "Carpeta");
        assert!(xbox_config("<Game>", Path::new("C:/a/b")).is_none());
    }

    #[test]
    fn raiz_de_juegos_de_xbox() {
        let mut data = b"RGBX\x01\0\0\0".to_vec();
        data.extend("XboxGames\0basura".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(gaming_root(&data).as_deref(), Some("XboxGames"));
        assert_eq!(gaming_root(b"otra cosa"), None);
    }
}
