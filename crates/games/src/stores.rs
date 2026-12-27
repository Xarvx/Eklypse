//! Qué ha instalado cada tienda.
//!
//! Se leen los mismos archivos y claves que usan sus propios lanzadores.

use std::fs;
use std::path::{Path, PathBuf};

use eklypse_core::game::{Game, Origin};
use serde_json::Value;

use crate::{engine, known, vdf};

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

fn json(path: &Path) -> Value {
    let text = fs::read_to_string(path).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn text<'a>(from: &'a Value, key: &str) -> Option<&'a str> {
    from[key].as_str().filter(|s| !s.is_empty())
}

/// Los juegos del lanzador de Epic, a partir de la carpeta donde guarda sus datos.
///
/// El de ahora apunta cada instalación en un diario, y de cada una vale lo último
/// que diga. El nombre y la carátula están en lo que ya ha descargado de su tienda.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn epic(root: &Path) -> Vec<Game> {
    let journal = fs::read_to_string(root.join("installations.jsonl")).unwrap_or_default();
    let mut installed: Vec<Value> = Vec::new();
    for line in journal.lines().filter_map(|line| serde_json::from_str::<Value>(line).ok()) {
        // La primera línea solo habla del propio diario.
        let Some(id) = text(&line, "installationId") else { continue };
        match installed.iter_mut().find(|old| text(old, "installationId") == Some(id)) {
            Some(old) => *old = line,
            None => installed.push(line),
        }
    }
    if installed.is_empty() {
        return Vec::new();
    }
    let catalog = json(&root.join("cache/prod/catalog-cache.json"));
    installed.iter().filter_map(|this| epic_game(root, this, &catalog["items"])).collect()
}

fn epic_game(root: &Path, this: &Value, catalog: &Value) -> Option<Game> {
    // Sin versión es una descarga a medias, y «ue» es el propio Unreal Engine.
    if text(this, "version").is_none() || this["namespace"] == "ue" {
        return None;
    }
    let item = &catalog[text(this, "itemId")?]["item"];
    if item.is_object() {
        let mut kinds = item["categories"].as_array().into_iter().flatten();
        let addon = !item["mainGameItem"].is_null();
        if addon || !kinds.any(|kind| kind["path"] == "games") {
            return None;
        }
    }
    let dir = PathBuf::from(text(this, "dir")?);
    let exe = text(this, "launchExecutable").map(|exe| dir.join(exe));
    // De un juego desinstalado puede quedar la carpeta, pero no el programa.
    if !exe.as_deref().map_or(dir.is_dir(), Path::is_file) {
        return None;
    }
    let old = format!("import-scan/v1-items/{}.item", text(this, "installationId")?);
    let name = match text(item, "title") {
        Some(title) => title.to_owned(),
        None => match text(&json(&root.join(old)), "DisplayName") {
            Some(name) => name.to_owned(),
            None => engine::tidy(dir.file_name()?.to_str()?),
        },
    };
    let mut pictures = item["keyImages"].as_array().into_iter().flatten();
    let tall = pictures.find(|p| p["type"] == "DieselGameBoxTall").and_then(|p| text(p, "md5"));
    let cover = tall
        .filter(|code| code.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|code| root.join("images").join(format!("{code}.jpg")))
        .filter(|picture| picture.is_file());
    let key = text(this, "artifactId").or_else(|| text(this, "itemId"))?;
    Some(Game { dir: Some(dir), exe, cover, ..Game::new(Origin::Epic, key, name) })
}

/// Manifiesto del lanzador antiguo de Epic, en JSON.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn epic_item(text: &str) -> Option<Game> {
    let item: Value = serde_json::from_str(text).ok()?;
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
    fn el_diario_de_epic() {
        let root = std::env::temp_dir().join(format!("ek-epic-{}", std::process::id()));
        let games = root.join("juegos");
        for dir in ["cache/prod", "images", "import-scan/v1-items"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        for folder in
            ["Uno", "Dos", "Actualizando", "SinCatalogo", "Complemento", "Motor", "Programa"]
        {
            let exe = games.join(folder).join("bin/juego.exe");
            fs::create_dir_all(exe.parent().unwrap()).unwrap();
            fs::write(exe, "").unwrap();
        }
        let line = |id: &str, folder: &str, more: Value| {
            let mut line = serde_json::json!({
                "installationId": id, "complete": true, "dir": games.join(folder),
                "namespace": "n", "itemId": format!("item-{id}"), "artifactId": format!("App {id}"),
                "version": "1.0", "launchExecutable": "bin/juego.exe",
            });
            line.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            line.to_string()
        };
        let none = serde_json::json!({});
        let journal = [
            r#"{"version":1,"entries":12}"#.to_owned(),
            line("a", "Otra carpeta", none.clone()),
            line("b", "Dos", none.clone()),
            line("a", "Uno", none.clone()),
            line("c", "Actualizando", serde_json::json!({"complete": false})),
            line("d", "Descargando", serde_json::json!({"complete": false, "version": null})),
            line("e", "SinCatalogo", none.clone()),
            line("f", "Complemento", none.clone()),
            line("g", "Motor", serde_json::json!({"namespace": "ue"})),
            line("h", "Desinstalado", none.clone()),
            line("i", "Programa", none),
            "a medio escri".into(),
        ];
        fs::write(root.join("installations.jsonl"), journal.join("\n")).unwrap();
        let item = |title: &str, path: &str, main: Value| {
            serde_json::json!({"item": {
                "title": title, "categories": [{"path": path}], "mainGameItem": main,
                "keyImages": [{"type": "Otra", "md5": "00"}, {"type": "DieselGameBoxTall", "md5": "ab12"}],
            }})
        };
        let catalog = serde_json::json!({"items": {
            "item-a": item("Juego Uno", "games", Value::Null),
            "item-b": item("Juego Dos", "games", Value::Null),
            "item-c": item("Con parche", "games", Value::Null),
            "item-f": item("Mapa extra", "games", serde_json::json!({"id": "item-a"})),
            "item-h": item("Ya no está", "games", Value::Null),
            "item-i": item("Una utilidad", "software", Value::Null),
        }});
        fs::write(root.join("cache/prod/catalog-cache.json"), catalog.to_string()).unwrap();
        let before = epic(&root);
        fs::write(root.join("images/ab12.jpg"), "").unwrap();
        let found = epic(&root);
        fs::remove_dir_all(&root).unwrap();

        let names: Vec<_> = found.iter().map(|g| (&*g.id, &*g.name)).collect();
        assert_eq!(
            names,
            [
                ("epic-app-a", "Juego Uno"),
                ("epic-app-b", "Juego Dos"),
                ("epic-app-c", "Con parche"),
                ("epic-app-e", "Sin Catalogo"),
            ]
        );
        assert_eq!(found[0].dir, Some(games.join("Uno")), "vale lo último que dice");
        assert_eq!(found[0].cover, Some(root.join("images").join("ab12.jpg")));
        assert!(before[0].cover.is_none() && found[3].cover.is_none());
        assert!(epic(&root).is_empty(), "sin lanzador no hay nada que leer");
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
