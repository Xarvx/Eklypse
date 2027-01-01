//! La versión completa de los clips que se han recortado en su sitio.
//!
//! Espera en una carpeta escondida junto a los clips, así que moverla es inmediato por
//! grande que sea. De cada una se apunta en un archivo aparte qué es y de dónde salió: la
//! ventana los crea y el proceso central los borra cuando les toca, sin estorbarse.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::clip::free_path;
use crate::game::fnv1a;
use crate::settings::{Keep, Settings};
use crate::store::write_atomic;

/// Donde esperan. El punto la deja fuera de la biblioteca.
pub const FOLDER: &str = ".recuperables";

const DAY: i64 = 24 * 60 * 60;

/// Una versión completa.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Full {
    /// Lo que la distingue, como a cualquier clip.
    pub id: String,
    pub file: PathBuf,
    /// Nombre que tenía, sin extensión.
    pub name: String,
    /// El recorte que ha ocupado su sitio.
    pub by: String,
    /// Cuándo se apartó, en segundos desde 1970.
    pub since: i64,
}

impl Full {
    /// Días que le quedan, contando el de hoy. `None` si espera a que se reinicie Eklypse.
    pub fn days_left(&self, keep: Keep, now: i64) -> Option<i64> {
        let left = self.since + keep.days()? * DAY - now;
        Some((left + DAY - 1).div_euclid(DAY).max(1))
    }
}

pub struct Recovery {
    notes: PathBuf,
}

/// Un antivirus o el reproductor pueden tener el archivo cogido un momento más.
pub fn rename(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = 0;
    loop {
        match fs::rename(from, to) {
            Err(e) if e.kind() != io::ErrorKind::NotFound && tries < 20 => {
                tries += 1;
                thread::sleep(Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

impl Recovery {
    pub fn new(config: &Path) -> Self {
        Self { notes: config.join("recovery") }
    }

    fn note(&self, id: &str) -> PathBuf {
        self.notes.join(format!("{:08x}.json", fnv1a(id.as_bytes())))
    }

    /// La versión completa con ese identificador, si sigue ahí.
    pub fn find(&self, id: &str) -> Option<Full> {
        let data = fs::read(self.note(id)).ok().filter(|_| !id.is_empty())?;
        let full: Full = serde_json::from_slice(&data).ok()?;
        (full.id == id && full.file.is_file()).then_some(full)
    }

    fn write(&self, full: &Full) -> io::Result<()> {
        write_atomic(&self.note(&full.id), &serde_json::to_vec_pretty(full)?)
    }

    /// Aparta un clip porque otro, `by`, va a ocupar su sitio.
    pub fn keep(&self, clip: &Path, id: &str, by: &str, now: i64) -> io::Result<Full> {
        let folder = clip.parent().unwrap_or(Path::new("")).join(FOLDER);
        fs::create_dir_all(&folder)?;
        let name = clip.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        let file = free_path(&folder, &name, "mp4");
        let full = Full { id: id.into(), file, name, by: by.into(), since: now };
        // Primero la nota: un archivo apartado del que nadie supiera se quedaría para
        // siempre.
        self.write(&full)?;
        if let Err(e) = rename(clip, &full.file) {
            self.forget(&full);
            return Err(e);
        }
        Ok(full)
    }

    /// Se ha vuelto a recortar lo que ya era un recorte: la versión completa sigue siendo
    /// la misma, y su plazo empieza otra vez.
    pub fn renew(&self, full: &Full, by: &str, now: i64) -> io::Result<()> {
        self.write(&Full { by: by.into(), since: now, ..full.clone() })
    }

    /// Devuelve una versión completa a la biblioteca.
    pub fn restore(&self, full: &Full, to: &Path) -> io::Result<()> {
        rename(&full.file, to)?;
        self.forget(full);
        Ok(())
    }

    /// Quita la nota, y la carpeta si se ha quedado vacía.
    fn forget(&self, full: &Full) {
        let _ = fs::remove_file(self.note(&full.id));
        if let Some(folder) = full.file.parent() {
            let _ = fs::remove_dir(folder);
        }
    }

    /// Borra las que ya han cumplido. `start` es al arrancar Eklypse, cuando también se van
    /// las que solo esperaban a eso. Devuelve cuántas.
    pub fn sweep(&self, settings: &Settings, start: bool, now: i64) -> usize {
        let mut gone = 0;
        for entry in fs::read_dir(&self.notes).into_iter().flatten().flatten() {
            let full = fs::read(entry.path()).ok();
            let Some(full) = full.and_then(|d| serde_json::from_slice::<Full>(&d).ok()) else {
                continue;
            };
            let over = match settings.recover_for.days().filter(|_| settings.recover) {
                Some(days) => now - full.since >= days * DAY,
                None => start && full.since <= now,
            };
            // Nunca nada que no esté donde Eklypse las aparta.
            let ours = full.file.parent().is_some_and(|p| p.ends_with(FOLDER));
            if !over || !ours || entry.path() != self.note(&full.id) {
                continue;
            }
            match fs::remove_file(&full.file) {
                Ok(()) => gone += 1,
                // Si falta la carpeta entera, puede que el disco no esté conectado.
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        && full.file.parent().is_some_and(Path::is_dir) => {}
                Err(e) => {
                    log::warn!("no se pudo borrar una versión completa: {e}");
                    continue;
                }
            }
            self.forget(&full);
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Bench {
        root: PathBuf,
        recovery: Recovery,
        clip: PathBuf,
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ek-vuelve-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("clips")).unwrap();
            let clip = root.join("clips/Jugada.mp4");
            fs::write(&clip, "entero").unwrap();
            Self { recovery: Recovery::new(&root.join("config")), root, clip }
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn va_y_vuelve() {
        let b = Bench::new("vuelta");
        let full = b.recovery.keep(&b.clip, "a", "b", 100).unwrap();
        assert!(!b.clip.exists() && full.file.is_file() && full.name == "Jugada");
        fs::write(&b.clip, "recorte").unwrap();
        assert_eq!(b.recovery.find("a"), Some(full.clone()));
        assert_eq!(b.recovery.find("b"), None, "un clip cualquiera no tiene versión completa");
        assert_eq!(b.recovery.find(""), None);

        // Otro recorte encima: la completa es la misma.
        b.recovery.renew(&full, "c", 500).unwrap();
        let full = b.recovery.find("a").unwrap();
        assert_eq!((&*full.by, full.since), ("c", 500));

        let to = b.root.join("clips/De vuelta.mp4");
        b.recovery.restore(&full, &to).unwrap();
        assert_eq!(fs::read_to_string(to).unwrap(), "entero");
        assert_eq!(b.recovery.find("a"), None);
        assert!(!b.root.join("clips").join(FOLDER).exists(), "no deja carpetas vacías");
    }

    #[test]
    fn se_borran_cuando_les_toca() {
        let b = Bench::new("plazo");
        let mut settings = Settings::default();
        let keep = || {
            fs::write(&b.clip, "entero").unwrap();
            b.recovery.keep(&b.clip, "a", "b", 1000).unwrap()
        };
        let full = keep();
        assert!(settings.recover && settings.recover_for == Keep::Week, "viene encendido");
        assert_eq!(full.days_left(Keep::Week, 1000), Some(7));
        assert_eq!(full.days_left(Keep::Week, 1001 + 6 * DAY), Some(1));
        assert_eq!(full.days_left(Keep::Restart, 1000), None);
        assert_eq!(b.recovery.sweep(&settings, true, 999 + 7 * DAY), 0);
        assert_eq!(b.recovery.sweep(&settings, false, 1000 + 7 * DAY), 1);
        assert!(!full.file.exists() && b.recovery.find("a").is_none());

        // Hasta reiniciar: abrir la ventana no cuenta.
        keep();
        settings.recover_for = Keep::Restart;
        assert_eq!(b.recovery.sweep(&settings, false, i64::MAX), 0);
        assert_eq!(b.recovery.sweep(&settings, true, 2000), 1);

        // Al apagarlo se van las que quedaran, también al reiniciar.
        keep();
        settings = Settings { recover: false, ..Settings::default() };
        assert_eq!(b.recovery.sweep(&settings, false, 2000), 0);
        assert_eq!(b.recovery.sweep(&settings, true, 2000), 1);
    }

    #[test]
    fn nunca_se_borra_nada_de_fuera() {
        let b = Bench::new("fuera");
        let outside = Full {
            id: "x".into(),
            file: b.clip.clone(),
            name: "Jugada".into(),
            by: "y".into(),
            since: 0,
        };
        b.recovery.write(&outside).unwrap();
        assert_eq!(b.recovery.sweep(&Settings::default(), true, 1_000 * DAY), 0);
        assert!(b.clip.is_file());

        // Con el disco desconectado, la nota espera.
        let file = b.root.join("otro disco").join(FOLDER).join("z.mp4");
        b.recovery.write(&Full { id: "z".into(), file, ..outside }).unwrap();
        b.recovery.sweep(&Settings::default(), true, 1_000 * DAY);
        assert!(b.recovery.note("z").exists());
    }
}
