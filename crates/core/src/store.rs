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

    pub fn load_settings(&self) -> Settings {
        read_or_default(&self.settings_path(), |text| toml::from_str(text))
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
                let mut profile = file.is_file().then(|| read_or_default(&file, Profile::parse))?;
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
        for name in ["profile.toml", "emblem.png"] {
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

/// Lee un TOML. Si está dañado lo aparta con extensión `.roto` en vez de
/// machacarlo: el usuario puede querer rescatar algo.
fn read_or_default<T: Default>(
    path: &Path,
    parse: impl Fn(&str) -> Result<T, toml::de::Error>,
) -> T {
    let Ok(text) = fs::read_to_string(path) else { return T::default() };
    parse(&text).unwrap_or_else(|_| {
        let _ = fs::rename(path, path.with_extension("roto"));
        T::default()
    })
}

fn write_toml(path: &Path, value: &impl Serialize) -> io::Result<()> {
    let text = toml::to_string_pretty(value).map_err(io::Error::other)?;
    write_atomic(path, text.as_bytes())
}

/// Escribe en un temporal y renombra: un corte de luz deja el archivo viejo o
/// el nuevo, nunca medio.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let temp = path.with_extension("tmp");
    let mut file = fs::File::create(&temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&temp, path)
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
    fn un_identificador_malicioso_no_sale_de_la_carpeta() {
        let store = Store::new("C:/datos");
        let dir = store.profile_dir("../../Windows");
        assert!(dir.ends_with("profiles/windows"), "{dir:?}");
    }
}
