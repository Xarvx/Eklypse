//! Ajustes que no dependen del perfil activo.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::game::Game;
use crate::i18n::Lang;
use crate::palette::CoverColors;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub active_profile: String,
    pub language: Language,
    /// Arrancar con la sesión de Windows, sin abrir la ventana.
    pub autostart: bool,
    /// Descargar de Steam las carátulas que no estén ya en el disco.
    pub online_covers: bool,
    /// Grabar todo el escritorio desde que se abre Eklypse, en lugar de solo los juegos.
    pub desktop: bool,
    /// Versión que guardó estos ajustes. Las anteriores a la 0.3 no lo apuntaban.
    pub version: String,
    /// De qué versión se viene, si se ha actualizado alguna vez.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub came_from: String,
    /// Quedan novedades por enseñar.
    pub news: bool,
    /// Buscar versiones nuevas al abrir la ventana.
    pub updates: bool,
    pub tips: bool,
    /// Consejos ya leídos.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tips_seen: Vec<String>,
    /// Colores de la última carátula que se vio.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_colors: Option<CoverColors>,
    /// Al guardar un clip recortado, conservar un tiempo la versión completa.
    pub recover: bool,
    pub recover_for: Keep,
    /// Otras carpetas en las que hay clips, además de donde se guardan.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more_folders: Vec<PathBuf>,
    /// Ajustes por juego, por identificador.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub games: BTreeMap<String, GamePrefs>,
    /// Juegos añadidos a mano.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manual: Vec<Game>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active_profile: "principal".into(),
            language: Language::Auto,
            autostart: false,
            online_covers: true,
            desktop: false,
            version: String::new(),
            came_from: String::new(),
            news: false,
            updates: true,
            tips: true,
            tips_seen: Vec::new(),
            last_colors: None,
            recover: true,
            recover_for: Keep::Week,
            more_folders: Vec::new(),
            games: BTreeMap::new(),
            manual: Vec::new(),
        }
    }
}

impl Settings {
    /// Al arrancar: si los había guardado otra versión, devuelve cuál. `None` si es la
    /// misma o si Eklypse no se había abierto nunca, que es lo que dice `fresh`.
    pub fn move_to(&mut self, version: &str, fresh: bool) -> Option<String> {
        if self.version == version {
            return None;
        }
        let before = std::mem::replace(&mut self.version, version.to_owned());
        let before = if before.is_empty() { "0.2.0".to_owned() } else { before };
        if fresh {
            return None;
        }
        self.came_from.clone_from(&before);
        self.news = newer(version, &before);
        Some(before)
    }

    pub fn prefs(&self, game_id: &str) -> GamePrefs {
        self.games.get(game_id).cloned().unwrap_or_default()
    }

    /// Guarda las preferencias de un juego y borra la entrada si vuelve a estar
    /// todo por defecto, para que el archivo no acumule ruido.
    pub fn set_prefs(&mut self, game_id: &str, prefs: GamePrefs) {
        if prefs == GamePrefs::default() {
            self.games.remove(game_id);
        } else {
            self.games.insert(game_id.to_owned(), prefs);
        }
    }

    /// Aplica a un juego lo que el usuario haya cambiado.
    pub fn apply(&self, game: &mut Game) {
        let Some(prefs) = self.games.get(&game.id) else { return };
        if let Some(name) = &prefs.name {
            game.name.clone_from(name);
        }
        if let Some(cover) = &prefs.cover {
            game.cover = Some(cover.clone());
        }
        if let Some(colors) = prefs.colors {
            game.colors = Some(colors);
        }
    }
}

/// Si una versión como `1.2.3` es posterior a otra. Lo que no se entiende no lo es.
pub fn newer(version: &str, than: &str) -> bool {
    let read = |text: &str| -> Option<Vec<u32>> {
        let text = text.trim().trim_start_matches('v');
        text.split('.').map(|part| part.parse().ok()).collect()
    };
    matches!((read(version), read(than)), (Some(a), Some(b)) if a > b)
}

/// Cuánto se conserva la versión completa de un clip recortado.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Keep {
    /// Hasta que Eklypse vuelva a arrancar.
    Restart,
    Day,
    #[default]
    Week,
    Month,
}

impl Keep {
    pub fn days(self) -> Option<i64> {
        match self {
            Self::Restart => None,
            Self::Day => Some(1),
            Self::Week => Some(7),
            Self::Month => Some(30),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Auto,
    Es,
    En,
}

impl Language {
    /// Activa el idioma; `locale` es el del sistema, como `es-ES`.
    pub fn apply(self, locale: &str) {
        match self {
            Self::Auto => Lang::from_locale(locale),
            Self::Es => Lang::Es,
            Self::En => Lang::En,
        }
        .set();
    }
}

/// Lo que se puede cambiar para un juego concreto. `None` es «como el perfil».
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GamePrefs {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<u32>,
    /// Perfil que se activa al abrir este juego.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cover: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colors: Option<CoverColors>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::Origin;

    #[test]
    fn toml_ida_y_vuelta() {
        let mut settings = Settings::default();
        settings.set_prefs(
            "steam-620",
            GamePrefs { capture: Some(false), seconds: Some(60), ..GamePrefs::default() },
        );
        settings.manual.push(Game::new(Origin::Manual, "juego.exe", "Mi juego"));
        let text = toml::to_string_pretty(&settings).unwrap();
        assert_eq!(toml::from_str::<Settings>(&text).unwrap(), settings);
    }

    #[test]
    fn cual_es_mas_nueva() {
        assert!(newer("v0.3.0", "0.2.0") && newer("0.10.0", "0.9.9") && newer("1.0", "0.9.9"));
        assert!(!newer("0.3.0", "0.3.0") && !newer("0.2.9", "0.3.0"));
        assert!(!newer("rara", "0.3.0") && !newer("0.4.0-beta", "0.3.0"));
    }

    #[test]
    fn se_nota_que_se_ha_actualizado() {
        let mut fresh = Settings::default();
        assert_eq!(fresh.move_to("0.3.0", true), None, "es la primera vez");
        assert!(!fresh.news && fresh.version == "0.3.0");

        let mut old: Settings = toml::from_str("autostart = true\n").unwrap();
        assert_eq!(old.move_to("0.3.0", false).as_deref(), Some("0.2.0"));
        assert!(old.news && old.came_from == "0.2.0");
        old.news = false;
        assert_eq!(old.move_to("0.3.0", false), None);
        assert!(!old.news);
        // Volver atrás no tiene novedades que contar.
        assert_eq!(old.move_to("0.2.9", false).as_deref(), Some("0.3.0"));
        assert!(!old.news);
    }

    #[test]
    fn las_preferencias_por_defecto_no_se_guardan() {
        let mut settings = Settings::default();
        settings.set_prefs("a", GamePrefs { seconds: Some(9), ..GamePrefs::default() });
        settings.set_prefs("a", GamePrefs::default());
        assert!(settings.games.is_empty());
    }

    #[test]
    fn lo_que_cambia_el_usuario_manda() {
        let mut settings = Settings::default();
        let prefs = GamePrefs {
            name: Some("Portal (el bueno)".into()),
            colors: Some(CoverColors::TOTALITY),
            ..GamePrefs::default()
        };
        settings.set_prefs("steam-620", prefs);
        let mut game = Game::new(Origin::Steam, "620", "Portal 2");
        settings.apply(&mut game);
        assert_eq!(game.name, "Portal (el bueno)");
        assert_eq!(game.colors, Some(CoverColors::TOTALITY));
        assert_eq!(game.cover, None);
    }
}
