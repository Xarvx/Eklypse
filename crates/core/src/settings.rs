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
    /// Ya se ha visto la bienvenida.
    pub welcomed: bool,
    /// Grabar todo el escritorio desde que se abre Eklypse, en lugar de solo los juegos.
    pub desktop: bool,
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
            welcomed: false,
            desktop: false,
            games: BTreeMap::new(),
            manual: Vec::new(),
        }
    }
}

impl Settings {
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
