//! Persistencia en TOML con escritura atómica.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::game::slug;
use crate::profile::Profile;
use crate::settings::Settings;

/// Perfiles y ajustes en disco. Solo escribe el proceso central, así que no hay
/// dos escritores compitiendo.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    pub fn new(config_dir: impl Into<PathBuf>) -> Self {
        Self { root: config_dir.into() }
    }

    fn settings_path(&self) -> PathBuf {
        self.root.join("settings.toml")
    }

    pub fn profile_dir(&self, id: &str) -> PathBuf {
        // `slug` garantiza que un identificador manipulado no salga de aquí.
        self.root.join("profiles").join(slug(id))
    }

    pub fn emblem_path(&self, id: &str) -> PathBuf {
        self.profile_dir(id).join("emblem.png")
    }

    /// Aquí no ha guardado nada nadie todavía.
    pub fn is_empty(&self) -> bool {
        let names = ["settings.toml", "profiles", "library.json", "favorites.json"];
        !names.iter().any(|name| self.root.join(name).exists())
    }

    pub fn load_settings(&self) -> Settings {
        read_kept(&self.settings_path(), |text| toml::from_str(text).ok()).unwrap_or_default()
    }

    /// Guarda aparte todo lo del usuario tal como lo dejó otra versión, antes de que
    /// esta lo toque. Se conservan las últimas.
    pub fn snapshot(&self, version: &str) -> io::Result<()> {
        const KEEP: usize = 3;
        let all = self.root.join("backups");
        let target = all.join(version);
        if target.exists() {
            return Ok(());
        }
        // Con otro nombre hasta que esté entera.
        let partial = all.join(format!("{version}.parcial"));
        let _ = fs::remove_dir_all(&partial);
        copy_files(&self.root, &partial)?;
        for entry in fs::read_dir(self.root.join("profiles")).into_iter().flatten().flatten() {
            if entry.file_type()?.is_dir() {
                copy_files(&entry.path(), &partial.join("profiles").join(entry.file_name()))?;
            }
        }
        fs::rename(&partial, &target)?;
        let mut old: Vec<_> = fs::read_dir(&all)?
            .flatten()
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        old.sort();
        for (_, path) in old.iter().rev().skip(KEEP) {
            let _ = fs::remove_dir_all(path);
        }
        Ok(())
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        write_toml(&self.settings_path(), settings)
    }

    /// Todos los perfiles, por nombre. Siempre hay al menos uno.
    pub fn load_profiles(&self) -> Vec<Profile> {
        let mut profiles: Vec<Profile> = fs::read_dir(self.root.join("profiles"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| {
                let file = entry.path().join("profile.toml");
                let here = file.is_file() || beside(&file).is_file();
                let read = |text: &str| Profile::parse(text).ok();
                let mut profile = here.then(|| read_kept(&file, read).unwrap_or_default())?;
                // Manda el nombre de la carpeta: permite copiar un perfil a mano.
                profile.id = entry.file_name().to_str()?.to_owned();
                profile.sanitize();
                Some(profile)
            })
            .collect();
        if profiles.is_empty() {
            profiles.push(Profile::default());
        }
        profiles.sort_by_key(|p| p.name.to_lowercase());
        profiles
    }

    pub fn save_profile(&self, profile: &Profile) -> io::Result<()> {
        write_toml(&self.profile_dir(&profile.id).join("profile.toml"), profile)
    }

    pub fn delete_profile(&self, id: &str) -> io::Result<()> {
        let dir = self.profile_dir(id);
        // Se borra lo que Eklypse creó; si el usuario dejó algo más, se respeta.
        for name in ["profile.toml", "profile.toml.bak", "profile.roto", "emblem.png"] {
            match fs::remove_file(dir.join(name)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        let _ = fs::remove_dir(dir);
        Ok(())
    }

    /// Identificador libre para un perfil nuevo.
    pub fn free_id(name: &str, taken: &[Profile]) -> String {
        let base = slug(name);
        let mut id = base.clone();
        let mut n = 2;
        while taken.iter().any(|p| p.id == id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        id
    }
}

/// Los archivos de una carpeta, sin lo que haya dentro de otras.
fn copy_files(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            fs::copy(entry.path(), to.join(entry.file_name()))?;
        }
    }
    Ok(())
}

/// Donde se guarda la versión anterior de un archivo.
fn beside(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    name.into()
}

/// Lee un archivo escrito con [`write_kept`]. Si está dañado lo aparta con extensión
/// `.roto`, por si se puede rescatar algo, y recurre a la versión anterior.
pub fn read_kept<T>(path: &Path, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    // Si no está, puede que el equipo se apagara justo entre los dos pasos de guardarlo.
    if let Ok(data) = read_patiently(path) {
        if let Some(value) = std::str::from_utf8(&data).ok().and_then(&parse) {
            return Some(value);
        }
        let _ = fs::rename(path, path.with_extension("roto"));
    }
    parse(&fs::read_to_string(beside(path)).ok()?)
}

/// Un antivirus puede tener el archivo cogido un momento, y darlo por perdido sería
/// empezar de cero.
fn read_patiently(path: &Path) -> io::Result<Vec<u8>> {
    let mut tries = 0;
    loop {
        match fs::read(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound && tries < 10 => {
                tries += 1;
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            done => return done,
        }
    }
}

fn write_toml(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let text = toml::to_string_pretty(value).map_err(io::Error::other)?;
    write_kept(path, text.as_bytes())
}

/// Como [`write_atomic`], y además conserva al lado lo que había.
pub fn write_kept(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|now| now == bytes) {
        return Ok(());
    }
    let temp = write_temp(path, bytes)?;
    // Si no se puede conservar lo anterior, al menos que se guarde lo nuevo.
    let _ = fs::rename(path, beside(path));
    fs::rename(temp, path)
}

/// Escribe en un temporal y renombra: un corte de luz deja el archivo viejo o
/// el nuevo, nunca medio.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    fs::rename(write_temp(path, bytes)?, path)
}

fn write_temp(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(temp)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Carpeta temporal que se borra sola.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("eklypse-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            Self(dir)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn siempre_hay_un_perfil() {
        let temp = Temp::new("vacio");
        let store = Store::new(&temp.0);
        assert_eq!(store.load_profiles(), vec![Profile::default()]);
        assert_eq!(store.load_settings(), Settings::default());
    }

    #[test]
    fn crear_listar_y_borrar() {
        let temp = Temp::new("crud");
        let store = Store::new(&temp.0);
        let mut profile = Profile { name: "Competitivo".into(), ..Profile::default() };
        profile.id = Store::free_id(&profile.name, &[]);
        store.save_profile(&profile).unwrap();
        store.save_profile(&Profile::default()).unwrap();

        let loaded = store.load_profiles();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded[0].name, "Competitivo");
        assert_eq!(Store::free_id("Competitivo", &loaded), "competitivo-2");

        store.delete_profile("competitivo").unwrap();
        assert_eq!(store.load_profiles().len(), 1);
        store.delete_profile("no-existe").unwrap();
    }

    #[test]
    fn un_archivo_roto_se_aparta_sin_perderlo() {
        let temp = Temp::new("roto");
        let store = Store::new(&temp.0);
        fs::create_dir_all(&temp.0).unwrap();
        fs::write(temp.0.join("settings.toml"), "esto = [no es toml").unwrap();
        assert_eq!(store.load_settings(), Settings::default());
        assert!(temp.0.join("settings.roto").exists());
    }

    #[test]
    fn si_se_rompe_vuelve_lo_anterior() {
        let temp = Temp::new("anterior");
        let store = Store::new(&temp.0);
        let mut profile = Profile { name: "Uno".into(), ..Profile::default() };
        store.save_profile(&profile).unwrap();
        profile.capture.seconds = 45;
        store.save_profile(&profile).unwrap();
        profile.capture.seconds = 60;
        store.save_profile(&profile).unwrap();
        let file = store.profile_dir(&profile.id).join("profile.toml");
        fs::write(&file, [0u8; 200]).unwrap();
        assert_eq!(store.load_profiles()[0].capture.seconds, 45);
        // Un apagón entre los dos pasos de guardar deja solo la copia.
        store.save_profile(&profile).unwrap();
        fs::remove_file(&file).unwrap();
        assert_eq!(store.load_profiles()[0].name, "Uno");
        store.delete_profile(&profile.id).unwrap();
        assert!(!store.profile_dir(&profile.id).exists());
    }

    #[test]
    fn antes_de_actualizar_se_guarda_una_copia() {
        let temp = Temp::new("copias");
        let store = Store::new(&temp.0);
        store.save_settings(&Settings::default()).unwrap();
        store.save_profile(&Profile::default()).unwrap();
        for version in ["0.1.0", "0.2.0", "0.3.0", "0.4.0"] {
            store.snapshot(version).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let backups = temp.0.join("backups");
        assert!(!backups.join("0.1.0").exists() && backups.join("0.2.0").exists());
        let old = Store::new(backups.join("0.4.0"));
        assert_eq!(old.load_profiles(), store.load_profiles());
        assert!(backups.join("0.4.0/settings.toml").is_file());
    }

    #[test]
    fn un_identificador_malicioso_no_sale_de_la_carpeta() {
        let store = Store::new("C:/datos");
        let dir = store.profile_dir("../../Windows");
        assert!(dir.ends_with("profiles/windows"), "{dir:?}");
    }
}
