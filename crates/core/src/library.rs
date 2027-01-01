//! Lo que el usuario apunta de sus clips: título, carpeta y favoritos.
//!
//! Cada clip se reconoce por lo que es y no por dónde está: su fecha de grabación y
//! su tamaño. Así, mover la carpeta entera o cambiar un nombre desde el Explorador no
//! hace perder nada.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::store::{read_kept, write_kept};

/// Lo apuntado de un clip.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Note {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub folder: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub favorite: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    /// Carpetas, en el orden en que se enseñan.
    pub folders: Vec<String>,
    notes: BTreeMap<String, Note>,
    /// El último clip que se vio.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last: String,
    /// Favoritos de la 0.2, que los guardaba por su ruta. Se van reconociendo según
    /// aparecen sus clips.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    old: BTreeSet<String>,
    #[serde(skip)]
    file: PathBuf,
}

/// Como escribía las rutas la 0.2.
fn old_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

impl Library {
    pub const MAX_TITLE: usize = 120;
    const MAX_FOLDER: usize = 40;

    pub fn load(config: &Path) -> Self {
        let file = config.join("library.json");
        let parse = |text: &str| serde_json::from_str::<Self>(text).ok();
        let library = read_kept(&file, parse).unwrap_or_else(|| {
            let old = read_kept(&config.join("favorites.json"), |t| serde_json::from_str(t).ok());
            Self { old: old.unwrap_or_default(), ..Self::default() }
        });
        Self { file, ..library }
    }

    pub fn save(&self) -> io::Result<()> {
        if self.file.as_os_str().is_empty() {
            return Ok(());
        }
        write_kept(&self.file, &serde_json::to_vec_pretty(self)?)
    }

    pub fn title(&self, id: &str) -> Option<&str> {
        self.notes.get(id).map(|n| &*n.title).filter(|t| !t.is_empty())
    }

    pub fn folder(&self, id: &str) -> Option<&str> {
        self.notes.get(id).map(|n| &*n.folder).filter(|f| !f.is_empty())
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.notes.get(id).is_some_and(|n| n.favorite)
    }

    /// Cambia lo apuntado de varios clips de una vez.
    fn edit<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
        change: impl Fn(&mut Note),
    ) -> io::Result<()> {
        for id in ids {
            let mut note = self.notes.remove(id).unwrap_or_default();
            change(&mut note);
            if note != Note::default() {
                self.notes.insert(id.to_owned(), note);
            }
        }
        self.save()
    }

    pub fn set_title(&mut self, id: &str, title: &str) -> io::Result<()> {
        let title: String = title.trim().chars().take(Self::MAX_TITLE).collect();
        self.edit([id], |note| note.title.clone_from(&title))
    }

    pub fn set_favorite<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
        on: bool,
    ) -> io::Result<()> {
        self.edit(ids, |note| note.favorite = on)
    }

    /// Mete clips en una carpeta, que se crea si no existe. Vacía es ninguna.
    pub fn put<'a>(
        &mut self,
        ids: impl IntoIterator<Item = &'a str>,
        folder: &str,
    ) -> io::Result<()> {
        let folder = if folder.is_empty() { String::new() } else { self.add_folder(folder)? };
        self.edit(ids, |note| note.folder.clone_from(&folder))
    }

    /// Crea una carpeta, o da con la que ya se llama así. Devuelve su nombre.
    pub fn add_folder(&mut self, name: &str) -> io::Result<String> {
        let name = Self::tidy(name);
        if name.is_empty() {
            return Ok(name);
        }
        if let Some(known) = self.folders.iter().find(|f| same(f, &name)) {
            return Ok(known.clone());
        }
        self.folders.push(name.clone());
        self.save()?;
        Ok(name)
    }

    fn tidy(name: &str) -> String {
        let words = name.split_whitespace().collect::<Vec<_>>().join(" ");
        words.chars().take(Self::MAX_FOLDER).collect::<String>().trim_end().to_owned()
    }

    /// Cambia el nombre de una carpeta. Si ya había otra así, se juntan.
    pub fn rename_folder(&mut self, old: &str, new: &str) -> io::Result<String> {
        let mut new = Self::tidy(new);
        if new.is_empty() {
            return Ok(old.to_owned());
        }
        let other = self.folders.iter().find(|f| same(f, &new) && *f != old).cloned();
        match other {
            Some(other) => {
                self.folders.retain(|f| f != old);
                new = other;
            }
            None => {
                for folder in self.folders.iter_mut().filter(|f| *f == old) {
                    folder.clone_from(&new);
                }
            }
        }
        for note in self.notes.values_mut().filter(|n| n.folder == old) {
            note.folder.clone_from(&new);
        }
        self.save()?;
        Ok(new)
    }

    /// Quita una carpeta. Sus clips siguen donde estaban, sin carpeta.
    pub fn remove_folder(&mut self, name: &str) -> io::Result<()> {
        self.folders.retain(|f| f != name);
        self.notes.values_mut().filter(|n| n.folder == name).for_each(|n| n.folder.clear());
        self.notes.retain(|_, note| *note != Note::default());
        self.save()
    }

    /// Un recorte va a la misma carpeta que su clip, y su título dice lo que es.
    pub fn inherit(&mut self, from: &str, to: &str, what: &str) -> io::Result<()> {
        let Some(Note { mut title, folder, .. }) = self.notes.get(from).cloned() else {
            return Ok(());
        };
        if !title.is_empty() {
            title = format!("{title} ({what})");
        }
        self.edit([to], |note| {
            note.title.clone_from(&title);
            note.folder.clone_from(&folder);
        })
    }

    /// Reconoce los favoritos de la 0.2 entre estos clips.
    pub fn adopt<'a>(
        &mut self,
        clips: impl IntoIterator<Item = (&'a Path, &'a str)>,
    ) -> io::Result<()> {
        if self.old.is_empty() {
            return Ok(());
        }
        let mut found = false;
        for (path, id) in clips {
            if self.old.remove(&old_key(path)) {
                self.notes.entry(id.to_owned()).or_default().favorite = true;
                found = true;
            }
        }
        if found { self.save() } else { Ok(()) }
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eklypse-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn titulos_y_carpetas_sobreviven() {
        let dir = temp("biblioteca");
        let mut library = Library::load(&dir);
        library.set_title("a", "  ¿Cómo ha entrado eso?  ").unwrap();
        library.put(["a", "b"], "  Mis   mejores ").unwrap();
        library.set_favorite(["b"], true).unwrap();
        library.put(["c"], "mis MEJORES").unwrap();
        assert_eq!(library.folders, ["Mis mejores"]);

        let mut library = Library::load(&dir);
        assert_eq!(library.title("a"), Some("¿Cómo ha entrado eso?"));
        assert_eq!(library.folder("c"), Some("Mis mejores"));
        assert!(library.is_favorite("b") && !library.is_favorite("a"));

        assert_eq!(library.rename_folder("Mis mejores", "Top").unwrap(), "Top");
        assert_eq!(library.folder("b"), Some("Top"));
        library.add_folder("Risas").unwrap();
        library.put(["c"], "Risas").unwrap();
        assert_eq!(library.rename_folder("Risas", "top").unwrap(), "Top", "se juntan");
        assert_eq!((library.folders.len(), library.folder("c")), (1, Some("Top")));
        library.remove_folder("Top").unwrap();
        assert_eq!(library.folder("a"), None);
        assert!(library.title("a").is_some() && !library.notes.contains_key("c"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn los_favoritos_de_antes_se_reconocen() {
        let dir = temp("favoritos");
        std::fs::write(dir.join("favorites.json"), r#"["d:\\clips\\uno.mp4","d:\\x.mp4"]"#)
            .unwrap();
        let mut library = Library::load(&dir);
        let clips = [(Path::new(r"D:\Clips\Uno.mp4"), "1"), (Path::new(r"D:\Clips\Dos.mp4"), "2")];
        library.adopt(clips).unwrap();
        assert!(library.is_favorite("1") && !library.is_favorite("2"));
        // El que aún no ha aparecido se sigue esperando.
        let mut library = Library::load(&dir);
        library.adopt([(Path::new(r"D:\X.mp4"), "3")]).unwrap();
        assert!(library.is_favorite("3") && library.old.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn un_archivo_roto_no_se_lleva_los_titulos() {
        let dir = temp("rota");
        let mut library = Library::load(&dir);
        library.set_title("a", "Uno").unwrap();
        library.set_title("b", "Dos").unwrap();
        std::fs::write(dir.join("library.json"), [0u8; 64]).unwrap();
        let library = Library::load(&dir);
        assert_eq!(library.title("a"), Some("Uno"), "sale de la copia anterior");
        assert!(dir.join("library.roto").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn un_recorte_hereda() {
        let mut library = Library::default();
        library.set_title("a", "Uno").unwrap();
        library.set_favorite(["a"], true).unwrap();
        library.put(["a"], "Top").unwrap();
        library.inherit("a", "b", "recorte").unwrap();
        assert_eq!((library.title("b"), library.folder("b")), (Some("Uno (recorte)"), Some("Top")));
        assert!(library.is_favorite("a") && !library.is_favorite("b"));
        library.inherit("nada", "c", "recorte").unwrap();
        assert_eq!(library.title("c"), None);
    }
}
