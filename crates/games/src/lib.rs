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
pub use library::{Library, Sighting, inside};
pub use stores::scan;

#[cfg(windows)]
pub use win::desk::wallpaper;
#[cfg(windows)]
pub use win::http::{download, sha256};
#[cfg(windows)]
pub use win::process::{foreground, sighting};

/// Fuera de Windows aún no se sabe cuál es.
#[cfg(not(windows))]
pub fn wallpaper() -> Option<std::path::PathBuf> {
    None
}

/// Fuera de Windows las versiones nuevas las pone el sistema.
#[cfg(not(windows))]
pub fn download(_: &str, _: &str, _: usize, _: &mut dyn FnMut(usize)) -> Option<Vec<u8>> {
    None
}

#[cfg(not(windows))]
pub fn sha256(_: &[u8]) -> Option<[u8; 32]> {
    None
}

/// Nombre de un programa para enseñarlo: el que él mismo dice o, si calla, el de
/// su archivo.
pub fn program_name(exe: &std::path::Path) -> String {
    #[cfg(windows)]
    let own = win::process::known_as(exe);
    #[cfg(not(windows))]
    let own = None::<String>;
    let own = own.unwrap_or_default().replace(['®', '™'], "");
    let name = own.split_whitespace().collect::<Vec<_>>().join(" ");
    if !name.is_empty() {
        return name;
    }
    exe.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}
