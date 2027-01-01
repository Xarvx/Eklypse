//! Núcleo portable de Eklypse.
//!
//! Aquí no hay nada específico de Windows ni de la interfaz: modelos de datos,
//! persistencia, color y el protocolo con el que hablan los procesos. Es la
//! parte que se reutilizará tal cual cuando llegue el soporte para Linux.

#![forbid(unsafe_code)]

pub mod clip;
pub mod color;
pub mod controls;
pub mod game;
pub mod hotkey;
pub mod i18n;
pub mod library;
pub mod news;
pub mod palette;
pub mod paths;
pub mod profile;
pub mod protocol;
pub mod raster;
pub mod recovery;
pub mod settings;
pub mod store;
pub mod theme;

pub use color::Rgb;
pub use game::Game;
pub use hotkey::Hotkey;
pub use profile::Profile;
pub use settings::Settings;
