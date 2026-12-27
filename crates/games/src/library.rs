//! La lista de juegos instalados y la búsqueda por ejecutable.

use std::path::{Path, PathBuf};

use eklypse_core::game::{Game, Origin};

use crate::{engine, known};

/// Lo que se ve de un programa sin tocarlo.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sighting {
    pub window: u64,
    pub pid: u32,
    pub exe: PathBuf,
    pub title: String,
    /// Tamaño del interior de la ventana.
    pub size: (u32, u32),
    /// Nombre del producto que declara el ejecutable.
    pub product: Option<String>,
    /// Windows lo tiene fichado como juego.
    pub listed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Library {
    games: Vec<Game>,
    /// Carpetas normalizadas, de la más profunda a la menos.
    folders: Vec<(String, usize)>,
}

/// Minúsculas y barras iguales, con una al final para no confundir
/// `Portal` con `Portal 2`.
fn normal(path: &Path) -> String {
    let mut out = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if !out.ends_with('\\') {
        out.push('\\');
    }
    out
}

/// Si un archivo está en una carpeta, sin importar cómo estén escritas las rutas.
pub fn inside(file: &Path, dir: &Path) -> bool {
    normal(file).starts_with(&normal(dir))
}

impl Library {
    /// Los juegos de `manual` mandan sobre los de las tiendas.
    pub fn new(mut found: Vec<Game>, manual: &[Game]) -> Self {
        found.retain(|g| !manual.iter().any(|m| m.id == g.id));
        let mut games: Vec<Game> = manual.iter().cloned().chain(found).collect();
        games.sort_by_cached_key(|g| g.name.to_lowercase());
        games.dedup_by(|a, b| a.id == b.id);
        let mut folders: Vec<(String, usize)> = games
            .iter()
            .enumerate()
            .filter_map(|(i, g)| Some((normal(g.dir.as_deref()?), i)))
            // Una raíz de disco convertiría cualquier programa en juego.
            .filter(|(dir, _)| dir.matches('\\').count() >= 2)
            .collect();
        folders.sort_by_key(|(dir, _)| std::cmp::Reverse(dir.len()));
        Self { games, folders }
    }

    pub fn games(&self) -> &[Game] {
        &self.games
    }

    pub fn into_games(self) -> Vec<Game> {
        self.games
    }

    /// ¿Qué juego es? `None` si no lo parece.
    pub fn identify(&self, seen: &Sighting) -> Option<Game> {
        let stem = seen.exe.file_stem()?.to_str()?.to_lowercase();
        // Lo añadido a mano gana incluso a la lista de exclusiones.
        let exact = |g: &&Game| g.exe.as_deref().is_some_and(|e| normal(e) == normal(&seen.exe));
        let manual = |g: &&Game| g.origin == Origin::Manual;
        if let Some(game) = self.games.iter().filter(manual).find(exact) {
            return Some(game.clone());
        }
        if known::excluded(&stem) {
            return None;
        }
        let path = normal(&seen.exe);
        if let Some((_, i)) = self.folders.iter().find(|(dir, _)| path.starts_with(dir.as_str())) {
            return Some(self.games[*i].clone());
        }
        let make = |origin, name: &str, steam_app| {
            let key = if origin == Origin::Known { name } else { stem.as_str() };
            Game { exe: Some(seen.exe.clone()), steam_app, ..Game::new(origin, key, name) }
        };
        if let Some((name, app)) = known::game(&stem) {
            return Some(make(Origin::Known, name, app));
        }
        if let Some(name) = known::java(&stem, &seen.title) {
            return Some(make(Origin::Known, name, None));
        }
        let origin = if engine::looks_like_a_game(&seen.exe) {
            Origin::Engine
        } else if seen.listed {
            Origin::Windows
        } else {
            return None;
        };
        let mut game = make(origin, &name_of(seen), None);
        game.dir = engine::root(&seen.exe).map(Path::to_owned);
        Some(game)
    }
}

fn name_of(seen: &Sighting) -> String {
    let stem = seen.exe.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
    // Nombres de plantilla que nadie se molestó en cambiar.
    let generic =
        ["bootstrappackagedgame", "unreal", "unity", "game", "nw.js", "electron", "godot"];
    let usable = |name: &str| {
        let name = name.trim();
        let lower = name.to_lowercase();
        (2..=60).contains(&name.chars().count()) && !generic.iter().any(|g| lower.starts_with(g))
    };
    engine::unity_name(&seen.exe)
        .into_iter()
        .chain(seen.product.clone())
        .chain([seen.title.clone()])
        .find(|n| usable(n))
        .map_or_else(|| engine::tidy(stem), |n| n.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game(origin: Origin, key: &str, name: &str, dir: &str) -> Game {
        Game { dir: Some(dir.into()), ..Game::new(origin, key, name) }
    }

    fn seen(exe: &str) -> Sighting {
        Sighting { exe: exe.into(), ..Sighting::default() }
    }

    fn library() -> Library {
        Library::new(
            vec![
                game(Origin::Steam, "400", "Portal", r"D:\Steam\steamapps\common\Portal"),
                game(Origin::Steam, "620", "Portal 2", r"D:\Steam\steamapps\common\Portal 2"),
                game(Origin::Gog, "9", "Mal instalado", r"D:\"),
            ],
            &[],
        )
    }

    #[test]
    fn por_carpeta_sin_confundir_nombres_parecidos() {
        let name = |exe| library().identify(&seen(exe)).map(|g| g.name);
        assert_eq!(
            name(r"d:/steam/SteamApps/common/Portal 2/bin/portal2.exe").unwrap(),
            "Portal 2"
        );
        assert_eq!(name(r"D:\Steam\steamapps\common\Portal\hl2.exe").unwrap(), "Portal");
        assert_eq!(name(r"D:\Programas\notas.exe"), None, "una raíz de disco no cuenta");
        assert_eq!(name(r"D:\Steam\steamapps\common\Portal\UnityCrashHandler64.exe"), None);
    }

    #[test]
    fn conocidos_y_listados_por_windows() {
        let lib = library();
        let roblox = lib.identify(&seen(r"C:\X\RobloxPlayerBeta.exe")).unwrap();
        assert_eq!((roblox.name.as_str(), roblox.id.as_str()), ("Roblox", "known-roblox"));
        let mut odd = seen(r"C:\X\RaroIndie.exe");
        assert_eq!(lib.identify(&odd), None);
        odd.listed = true;
        odd.product = Some("BootstrapPackagedGame".into());
        assert_eq!(lib.identify(&odd).unwrap().name, "Raro Indie");
        odd.title = "Raro: el juego".into();
        assert_eq!(lib.identify(&odd).unwrap().name, "Raro: el juego");
    }

    #[test]
    fn lo_manual_manda() {
        let mut mine = Game::new(Origin::Manual, "obs64", "Prueba");
        mine.exe = Some(r"C:\OBS\obs64.exe".into());
        let lib = Library::new(vec![], &[mine]);
        assert_eq!(lib.identify(&seen(r"c:\obs\OBS64.exe")).unwrap().name, "Prueba");
        assert_eq!(library().identify(&seen(r"c:\obs\OBS64.exe")), None);
    }
}
