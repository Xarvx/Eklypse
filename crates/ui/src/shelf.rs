//! La estantería de clips y las imágenes, fuera del hilo de la interfaz.
//!
//! Cada clip lleva dentro su juego, su fecha y su tira de volumen, así que la
//! biblioteca es la propia carpeta: se pueden mover o borrar archivos por fuera
//! sin que nada se descuadre.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use egui::{ColorImage, Context, TextureFilter, TextureHandle, TextureId, TextureOptions, Vec2};
use eklypse_core::game::fnv1a;
use eklypse_core::paths::Paths;
use eklypse_mp4::Movie;
use serde::{Deserialize, Serialize};

use crate::player;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub path: PathBuf,
    pub game: String,
    pub game_id: String,
    /// Segundos desde 1970.
    pub when: i64,
    pub modified: u64,
    pub seconds: f32,
    pub bytes: u64,
    pub size: (u32, u32),
    pub hevc: bool,
    /// Lleva las teclas, el ratón o el mando dibujados.
    #[serde(default)]
    pub controls: bool,
    pub wave: Vec<u8>,
}

impl Clip {
    pub fn read(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let movie = Movie::read(&mut BufReader::new(file))?;
        let video = movie.video().ok_or(io::ErrorKind::InvalidData)?;
        let modified = seconds(&meta);
        // La fecha de grabación sobrevive a copiar el archivo; la del disco, no.
        let when = NaiveDateTime::parse_from_str(&movie.tags.date, "%Y-%m-%dT%H:%M:%S")
            .ok()
            .and_then(|d| Local.from_local_datetime(&d).earliest())
            .map_or(modified as i64, |d| d.timestamp());
        let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
        Ok(Self {
            game: if movie.tags.game.is_empty() {
                folder.to_string_lossy().into_owned()
            } else {
                movie.tags.game.clone()
            },
            game_id: movie.tags.game_id.clone(),
            when,
            modified,
            seconds: movie.seconds() as f32,
            bytes: meta.len(),
            size: video.size,
            hevc: matches!(video.entry.get(4..8), Some(b"hvc1" | b"hev1")),
            controls: movie.tags.controls,
            wave: movie.tags.wave.clone(),
            path: path.to_path_buf(),
        })
    }

    pub fn date(&self) -> DateTime<Local> {
        Local.timestamp_opt(self.when, 0).earliest().unwrap_or_else(Local::now)
    }

    /// Nombre del archivo sin extensión.
    pub fn name(&self) -> String {
        self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }
}

fn seconds(meta: &fs::Metadata) -> u64 {
    let since = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |d| d.as_secs())
}

/// Qué se pide dibujar.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    Cover(PathBuf),
    /// Fotograma de un clip.
    Frame(PathBuf),
}

enum Job {
    Scan(Vec<PathBuf>),
    Draw(Picture),
}

enum Reply {
    Clips(Vec<Clip>),
    Drawn(Picture, Option<ColorImage>),
}

enum Slot {
    Loading,
    Missing,
    Ready { texture: TextureHandle, used: f64 },
}

pub struct Shelf {
    /// Del más reciente al más antiguo.
    pub clips: Vec<Clip>,
    /// Ya ha terminado la primera lectura de la carpeta.
    pub loaded: bool,
    pub favorites: HashSet<String>,
    favorites_file: PathBuf,
    pictures: HashMap<Picture, Slot>,
    jobs: Sender<Job>,
    replies: Receiver<Reply>,
    folders: Vec<PathBuf>,
}

/// Imágenes que se conservan aunque no estén a la vista.
const KEEP: usize = 90;
/// Las carátulas se enseñan a un tercio de su tamaño: sin versiones reducidas,
/// la gráfica se salta píxeles y salen con grano, sobre todo al moverse.
const REDUCED: TextureOptions =
    TextureOptions { mipmap_mode: Some(TextureFilter::Linear), ..TextureOptions::LINEAR };

impl Shelf {
    pub fn new(ctx: &Context, paths: &Paths) -> Self {
        let (jobs, inbox) = channel();
        let (outbox, replies) = channel();
        let (thumbs, index) = (paths.thumbs(), paths.cache.join("clips.json"));
        let ctx = ctx.clone();
        thread::spawn(move || {
            worker(&inbox, &thumbs, &index, &|reply| {
                let _ = outbox.send(reply);
                ctx.request_repaint();
            })
        });
        let favorites_file = paths.config.join("favorites.json");
        let favorites = fs::read(&favorites_file)
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        Self {
            clips: Vec::new(),
            loaded: false,
            favorites,
            favorites_file,
            pictures: HashMap::new(),
            jobs,
            replies,
            folders: Vec::new(),
        }
    }

    /// Vuelve a leer las carpetas; sin cambios es casi gratis.
    pub fn scan(&mut self, folders: Vec<PathBuf>) {
        self.folders = folders;
        self.rescan();
    }

    pub fn rescan(&self) {
        let _ = self.jobs.send(Job::Scan(self.folders.clone()));
    }

    pub fn watches(&self, folders: &[PathBuf]) -> bool {
        self.folders == folders
    }

    pub fn poll(&mut self, ctx: &Context) {
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                Reply::Clips(clips) => {
                    self.clips = clips;
                    self.loaded = true;
                }
                Reply::Drawn(picture, image) => self.insert(ctx, picture, image),
            }
        }
    }

    pub fn insert(&mut self, ctx: &Context, picture: Picture, image: Option<ColorImage>) {
        let used = ctx.input(|i| i.time);
        let slot = match image {
            Some(image) => {
                Slot::Ready { texture: ctx.load_texture("imagen", image, REDUCED), used }
            }
            None => Slot::Missing,
        };
        self.pictures.insert(picture, slot);
        if self.pictures.len() > KEEP {
            let oldest = self
                .pictures
                .iter()
                .filter_map(|(k, s)| match s {
                    Slot::Ready { used, .. } => Some((k, *used)),
                    _ => None,
                })
                .min_by(|a, b| a.1.total_cmp(&b.1))
                .map(|(k, _)| k.clone());
            if let Some(oldest) = oldest {
                self.pictures.remove(&oldest);
            }
        }
    }

    /// La imagen si ya está lista; si no, la encarga.
    pub fn picture(&mut self, ctx: &Context, picture: &Picture) -> Option<(TextureId, Vec2)> {
        match self.pictures.get_mut(picture) {
            Some(Slot::Ready { texture, used }) => {
                *used = ctx.input(|i| i.time);
                Some((texture.id(), texture.resolution_vec2()))
            }
            Some(_) => None,
            None => {
                self.pictures.insert(picture.clone(), Slot::Loading);
                let _ = self.jobs.send(Job::Draw(picture.clone()));
                None
            }
        }
    }

    /// La imagen ha cambiado en disco.
    pub fn forget(&mut self, picture: &Picture) {
        self.pictures.remove(picture);
    }

    pub fn is_favorite(&self, clip: &Clip) -> bool {
        self.favorites.contains(&key(&clip.path))
    }

    pub fn set_favorite(&mut self, path: &Path, on: bool) {
        let key = key(path);
        if on {
            self.favorites.insert(key);
        } else {
            self.favorites.remove(&key);
        }
        let saved = serde_json::to_vec(&self.favorites)
            .map_err(io::Error::from)
            .and_then(|data| fs::write(&self.favorites_file, data));
        if let Err(e) = saved {
            log::warn!("no se pudieron guardar los favoritos: {e}");
        }
    }

    /// Cambia el nombre del archivo y devuelve la ruta nueva.
    pub fn rename(&mut self, path: &Path, name: &str) -> io::Result<PathBuf> {
        let name = eklypse_core::clip::sanitize(name);
        let folder = path.parent().unwrap_or(Path::new(""));
        if path.file_stem().is_some_and(|s| s.to_string_lossy() == name) {
            return Ok(path.to_path_buf());
        }
        let target = eklypse_core::clip::free_path(folder, &name, "mp4");
        fs::rename(path, &target)?;
        if self.favorites.contains(&key(path)) {
            self.set_favorite(path, false);
            self.set_favorite(&target, true);
        }
        if let Some(clip) = self.clips.iter_mut().find(|c| c.path == path) {
            clip.path.clone_from(&target);
        }
        self.rescan();
        Ok(target)
    }
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

fn worker(inbox: &Receiver<Job>, thumbs: &Path, index: &Path, reply: &dyn Fn(Reply)) {
    let mut known: HashMap<PathBuf, Clip> = fs::read(index)
        .ok()
        .and_then(|data| serde_json::from_slice::<Vec<Clip>>(&data).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|c| (c.path.clone(), c))
        .collect();
    let mut pending: Vec<Picture> = Vec::new();
    let mut frames = player::Frames::default();
    loop {
        // Primero lo último que se ha pedido: es lo que está a la vista.
        let job = if pending.is_empty() { inbox.recv().ok() } else { inbox.try_recv().ok() };
        match job {
            Some(Job::Scan(folders)) => {
                let clips = scan(&folders, &known);
                let changed = clips.len() != known.len()
                    || clips.iter().any(|c| known.get(&c.path) != Some(c));
                if changed {
                    known = clips.iter().map(|c| (c.path.clone(), c.clone())).collect();
                    let saved = serde_json::to_vec(&clips).map(|data| fs::write(index, data));
                    if !matches!(saved, Ok(Ok(()))) {
                        log::debug!("no se pudo guardar el índice de clips");
                    }
                }
                reply(Reply::Clips(clips));
            }
            Some(Job::Draw(picture)) => pending.push(picture),
            None => {
                let Some(picture) = pending.pop() else { return };
                let image = match &picture {
                    Picture::Cover(path) => load(path),
                    Picture::Frame(path) => {
                        let modified = fs::metadata(path).map_or(0, |m| seconds(&m));
                        let name = format!("{:08x}{modified:x}.jpg", fnv1a(key(path).as_bytes()));
                        let file = thumbs.join(name);
                        load(&file).or_else(|| frames.grab(path, &file))
                    }
                };
                reply(Reply::Drawn(picture, image));
            }
        }
    }
}

fn load(path: &Path) -> Option<ColorImage> {
    let data = fs::read(path).ok()?;
    let image = image::load_from_memory(&data).ok()?.into_rgba8();
    let size = [image.width() as usize, image.height() as usize];
    Some(ColorImage::from_rgba_unmultiplied(size, &image))
}

fn scan(folders: &[PathBuf], known: &HashMap<PathBuf, Clip>) -> Vec<Clip> {
    let mut clips = Vec::new();
    for folder in folders {
        // Un nivel de subcarpetas: la que se crea para cada juego.
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                    clips.extend(entry_clip(&entry, known));
                }
            } else {
                clips.extend(entry_clip(&entry, known));
            }
        }
    }
    clips.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| b.path.cmp(&a.path)));
    clips.dedup_by(|a, b| a.path == b.path);
    clips
}

fn entry_clip(entry: &fs::DirEntry, known: &HashMap<PathBuf, Clip>) -> Option<Clip> {
    let path = entry.path();
    if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mp4")) {
        return None;
    }
    let meta = entry.metadata().ok()?;
    match known.get(&path) {
        Some(clip) if clip.bytes == meta.len() && clip.modified == seconds(&meta) => {
            Some(clip.clone())
        }
        _ => Clip::read(&path).ok(),
    }
}
