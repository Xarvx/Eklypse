//! Saber qué juego hay delante y qué aspecto tiene.
//!
//! La detección mira la ruta del programa en primer plano y la compara con lo
//! que las tiendas han instalado. No lee memoria ajena ni inyecta nada: lo único
//! que se le pide a Windows es el nombre del ejecutable, algo que cualquier
//! programa puede ver.

mod cover;
mod engine;
mod known;
mod library;
mod stores;
mod vdf;

#[cfg(windows)]
mod win;

pub use cover::{COVER_SIZE, illustrate, import};
pub use library::{Library, Sighting};
pub use stores::scan;

#[cfg(windows)]
pub use win::process::{foreground, sighting};
