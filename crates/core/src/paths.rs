//! Dónde vive cada cosa.

use std::path::{Path, PathBuf};

/// Carpetas de datos. Se resuelven una vez al arrancar.
#[derive(Clone, Debug)]
pub struct Paths {
    /// Perfiles y ajustes.
    pub config: PathBuf,
    /// Carátulas y miniaturas: se puede borrar sin perder nada.
    pub cache: PathBuf,
}

impl Paths {
    /// Orden: `EKLYPSE_HOME`, carpeta `eklypse-data` junto al ejecutable (modo
    /// portátil) y, por último, las carpetas estándar del sistema.
    pub fn discover() -> Self {
        if let Some(home) = std::env::var_os("EKLYPSE_HOME").filter(|v| !v.is_empty()) {
            return Self::under(Path::new(&home));
        }
        let portable = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.join("eklypse-data")))
            .filter(|dir| dir.is_dir());
        if let Some(dir) = portable {
            return Self::under(&dir);
        }
        let fallback = std::env::temp_dir();
        Self {
            config: dirs::config_dir().unwrap_or_else(|| fallback.clone()).join("Eklypse"),
            cache: dirs::cache_dir().unwrap_or(fallback).join("Eklypse"),
        }
    }

    pub fn under(root: &Path) -> Self {
        Self { config: root.to_path_buf(), cache: root.join("cache") }
    }

    pub fn covers(&self) -> PathBuf {
        self.cache.join("covers")
    }

    pub fn thumbs(&self) -> PathBuf {
        self.cache.join("thumbs")
    }

    pub fn log(&self) -> PathBuf {
        self.cache.join("eklypse.log")
    }

    /// La versión nueva recién descargada, hasta que ocupa su sitio.
    pub fn update(&self) -> PathBuf {
        self.cache.join("update").join("eklypse.exe")
    }

    /// Carpeta de clips si el perfil no indica otra.
    pub fn default_clips() -> PathBuf {
        dirs::video_dir()
            .or_else(|| Some(dirs::home_dir()?.join("Videos")))
            .unwrap_or_else(std::env::temp_dir)
            .join("Eklypse")
    }
}
