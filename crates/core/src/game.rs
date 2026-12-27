//! Modelo de un juego, venga de la tienda que venga.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::i18n::T;
use crate::palette::CoverColors;

/// De dónde sabemos que esto es un juego.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    Steam,
    Epic,
    Gog,
    Ubisoft,
    Ea,
    Riot,
    Xbox,
    BattleNet,
    /// Lista propia de Eklypse de juegos sin manifiesto (Minecraft, Roblox…).
    Known,
    /// Windows lo tiene fichado como juego en la Xbox Game Bar.
    Windows,
    /// Reconocido por el motor con el que está hecho.
    Engine,
    /// Añadido a mano.
    Manual,
}

impl Origin {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Steam => "Steam",
            Self::Epic => "Epic Games",
            Self::Gog => "GOG",
            Self::Ubisoft => "Ubisoft Connect",
            Self::Ea => "EA app",
            Self::Riot => "Riot Games",
            Self::Xbox => "Xbox",
            Self::BattleNet => "Battle.net",
            Self::Known | Self::Windows | Self::Engine => "Windows",
            Self::Manual => "Manual",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Game {
    /// Estable entre sesiones y válido como nombre de archivo: `steam-1145360`.
    pub id: String,
    pub name: String,
    pub origin: Origin,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe: Option<PathBuf>,
    /// Identificador en Steam, si existe: da acceso a la carátula oficial.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub steam_app: Option<u32>,
    /// Imagen ya disponible en disco.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<CoverColors>,
}

/// Identificador del escritorio, que ocupa el lugar del juego cuando se graba entero.
pub const DESKTOP: &str = "desktop";

impl Game {
    /// El escritorio entero, como si fuera un juego más.
    pub fn desktop() -> Self {
        let name = T::Desktop.s();
        Self { id: DESKTOP.into(), ..Self::new(Origin::Windows, DESKTOP, name) }
    }

    pub fn is_desktop(&self) -> bool {
        self.id == DESKTOP
    }

    pub fn new(origin: Origin, key: &str, name: impl Into<String>) -> Self {
        let prefix = match origin {
            Origin::Steam => "steam",
            Origin::Epic => "epic",
            Origin::Gog => "gog",
            Origin::Ubisoft => "ubisoft",
            Origin::Ea => "ea",
            Origin::Riot => "riot",
            Origin::Xbox => "xbox",
            Origin::BattleNet => "bnet",
            Origin::Known => "known",
            Origin::Windows | Origin::Engine | Origin::Manual => "exe",
        };
        Self {
            id: format!("{prefix}-{}", slug(key)),
            name: name.into(),
            origin,
            dir: None,
            exe: None,
            steam_app: None,
            cover: None,
            colors: None,
        }
    }
}

/// Minúsculas ASCII, dígitos y guiones. Lo que no quepa se resume en un hash,
/// para que dos nombres en japonés no acaben compartiendo identificador.
pub fn slug(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut lossy = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else {
            lossy |= !ch.is_ascii();
            if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
        }
    }
    let mut out = out.trim_end_matches('-').to_owned();
    if out.len() > 48 {
        out.truncate(48);
        lossy = true;
    }
    if lossy || out.is_empty() {
        if !out.is_empty() {
            out.push('-');
        }
        out.push_str(&format!("{:08x}", fnv1a(text.as_bytes())));
    }
    out
}

/// FNV-1a de 32 bits: estable entre versiones, a diferencia del hasher de `std`.
pub fn fnv1a(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, b| (hash ^ u32::from(*b)).wrapping_mul(0x0100_0193))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_seguros_y_sin_colisiones() {
        assert_eq!(slug("Half-Life 2: Episode One"), "half-life-2-episode-one");
        assert_eq!(slug("../../etc/passwd"), "etc-passwd");
        assert_ne!(slug("原神"), slug("崩坏"));
        assert_ne!(slug("Pokémon"), slug("Pokemon"));
        assert!(!slug("").is_empty());
        assert!(slug(&"a".repeat(300)).len() < 64);
    }

    #[test]
    fn json_minimo() {
        let game = Game::new(Origin::Steam, "620", "Portal 2");
        let json = serde_json::to_string(&game).unwrap();
        assert_eq!(json, r#"{"id":"steam-620","name":"Portal 2","origin":"steam"}"#);
        assert_eq!(serde_json::from_str::<Game>(&json).unwrap(), game);
    }
}
