//! La estantería de clips y las imágenes, fuera del hilo de la interfaz.
//!
//! Cada clip lleva dentro su juego, su fecha y su tira de volumen, así que la
//! biblioteca es la propia carpeta: se pueden mover o borrar archivos por fuera
//! sin que nada se descuadre. Los títulos, las carpetas y los favoritos van aparte, en
//! [`Library`], y siguen a cada clip por lo que es y no por dónde está.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::UNIX_EPOCH;

use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
use egui::{ColorImage, Context, TextureFilter, TextureHandle, TextureId, TextureOptions, Vec2};
use eklypse_core::clip::{self, shot};
use eklypse_core::game::fnv1a;
use eklypse_core::i18n::T;
use eklypse_core::library::{Library, Origin};
use eklypse_core::paths::Paths;
use eklypse_core::store::write_atomic;
use eklypse_mp4::Movie;
use serde::{Deserialize, Serialize};

use crate::player;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    /// Lo que lo distingue de los demás, esté donde esté y se llame como se llame.
    #[serde(default)]
    pub id: String,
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
    /// Es una captura de pantalla.
    #[serde(default)]
    pub shot: bool,
    pub wave: Vec<u8>,
    /// El que se le ha puesto, si tiene.
    #[serde(skip)]
    pub title: String,
}

/// La fecha escrita dentro del archivo, que sobrevive a copiarlo; la del disco, no.
fn date_inside(text: &str, modified: u64) -> i64 {
    NaiveDateTime::parse_from_str(text, clip::DATE)
        .ok()
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map_or(modified as i64, |d| d.timestamp())
}

fn identity(date: &str, modified: u64, bytes: u64) -> String {
    if date.is_empty() { format!("{modified}-{bytes}") } else { format!("{date}-{bytes}") }
}

impl Clip {
    pub fn read(path: &Path) -> io::Result<Self> {
        if is(path, "png") {
            return Self::read_shot(path);
        }
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let movie = Movie::read(&mut BufReader::new(file))?;
        let video = movie.video().ok_or(io::ErrorKind::InvalidData)?;
        let modified = seconds(&meta);
        let when = date_inside(&movie.tags.date, modified);
        let folder = path.parent().and_then(Path::file_name).unwrap_or_default();
        Ok(Self {
            id: identity(&movie.tags.date, modified, meta.len()),
            shot: false,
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
            title: String::new(),
            path: path.to_path_buf(),
        })
    }

    /// Una captura de pantalla. Las imágenes que no haya hecho Eklypse no interesan.
    fn read_shot(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let image = png::Decoder::new(BufReader::new(file)).read_info()?;
        let info = image.info();
        let inside = |key: &str| -> String {
            let text = info.utf8_text.iter().find(|t| t.keyword == key);
            text.and_then(|t| t.get_text().ok()).unwrap_or_default()
        };
        if !inside(shot::TOOL).starts_with(shot::MAKER) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let (date, modified) = (inside(shot::DATE), seconds(&meta));
        Ok(Self {
            id: identity(&date, modified, meta.len()),
            path: path.to_path_buf(),
            game: inside(shot::GAME),
            game_id: inside(shot::GAME_ID),
            when: date_inside(&date, modified),
            modified,
            seconds: 0.0,
            bytes: meta.len(),
            size: info.size(),
            hevc: false,
            controls: false,
            shot: true,
            wave: Vec::new(),
            title: String::new(),
        })
    }

    /// Con qué se le nombra: su título o, si no tiene, el juego.
    pub fn label(&self) -> &str {
        if self.title.is_empty() { &self.game } else { &self.title }
    }

    pub fn date(&self) -> DateTime<Local> {
        Local.timestamp_opt(self.when, 0).earliest().unwrap_or_else(Local::now)
    }

    /// Nombre del archivo sin extensión.
    pub fn name(&self) -> String {
        self.path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    pub fn extension(&self) -> &'static str {
        if self.shot { "png" } else { "mp4" }
    }
}

fn is(path: &Path, extension: &str) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension))
}

fn seconds(meta: &fs::Metadata) -> u64 {
    let since = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok());
    since.map_or(0, |d| d.as_secs())
}

/// Qué se pide dibujar.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Picture {
    Cover(PathBuf),
    /// Fotograma de un clip, o una captura de pantalla en pequeño.
    Frame(PathBuf),
    /// Una captura de pantalla entera.
    Whole(PathBuf),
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
    /// Títulos, carpetas y favoritos.
    pub library: Library,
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
        Self {
            clips: Vec::new(),
            loaded: false,
            library: Library::load(&paths.config),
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
                    let known = clips.iter().map(|c| (c.path.as_path(), c.id.as_str()));
                    if let Err(e) = self.library.adopt(known) {
                        log::warn!("no se pudieron pasar los favoritos: {e}");
                    }
                    self.clips = clips;
                    self.entitle();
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
        // Las enteras ocupan mucho, y solo se mira una.
        if matches!(picture, Picture::Whole(_)) {
            self.pictures.retain(|other, _| !matches!(other, Picture::Whole(_)));
        }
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
        self.library.is_favorite(&clip.id)
    }

    /// Pone a cada clip su título.
    fn entitle(&mut self) {
        for clip in &mut self.clips {
            clip.title = title(&self.library, clip);
        }
    }

    /// Lee un clip que puede no estar todavía en la lista.
    pub fn read(&self, path: &Path) -> io::Result<Clip> {
        let mut clip = Clip::read(path)?;
        clip.title = title(&self.library, &clip);
        Ok(clip)
    }

    /// Cambia el título, y con él el nombre del archivo: así se reconoce también fuera de
    /// Eklypse. El juego y la fecha van dentro del clip, de modo que se sigue encontrando
    /// por ellos. Devuelve dónde ha quedado.
    pub fn set_title(&mut self, clip: &Clip, title: &str) -> io::Result<PathBuf> {
        let title = title.trim();
        self.library.set_title(&clip.id, title)?;
        if let Some(known) = self.clips.iter_mut().find(|c| c.id == clip.id) {
            known.title = title.to_owned();
        }
        let name = if title.is_empty() {
            clip::file_stem("{game} {date} {time}", &clip.game, "", clip.date())
        } else {
            clip::sanitize(title)
        };
        if clip.name() == name {
            return Ok(clip.path.clone());
        }
        let folder = clip.path.parent().unwrap_or(Path::new(""));
        let target = clip::free_path(folder, &name, clip.extension());
        if let Err(e) = fs::rename(&clip.path, &target) {
            // El título ya está puesto, que es lo que importa.
            log::warn!("el archivo se queda con su nombre: {e}");
            return Ok(clip.path.clone());
        }
        if let Some(known) = self.clips.iter_mut().find(|c| c.path == clip.path) {
            known.path.clone_from(&target);
        }
        self.rescan();
        Ok(target)
    }

    /// Una copia recién hecha hereda la carpeta de su clip.
    pub fn inherit(&mut self, from: &str, clip: &Clip, origin: Origin) {
        if let Err(e) = self.library.inherit(from, &clip.id, T::EditorSuffix.s(), origin) {
            log::warn!("el recorte se queda sin carpeta: {e}");
        }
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
        // Los que apuntó la 0.2 no llevan con qué reconocerlos: se vuelven a leer.
        .filter(|c| !c.id.is_empty())
        .map(|c| (c.path.clone(), c))
        .collect();
    let mut useless = HashMap::new();
    let mut pending: Vec<Picture> = Vec::new();
    let mut frames = player::Frames::default();
    loop {
        // Primero lo último que se ha pedido: es lo que está a la vista.
        let job = if pending.is_empty() { inbox.recv().ok() } else { inbox.try_recv().ok() };
        match job {
            Some(Job::Scan(folders)) => {
                let clips = scan(&folders, &known, &mut useless);
                let changed = clips.len() != known.len()
                    || clips.iter().any(|c| known.get(&c.path) != Some(c));
                if changed {
                    known = clips.iter().map(|c| (c.path.clone(), c.clone())).collect();
                    let saved = serde_json::to_vec(&clips).map(|data| write_atomic(index, &data));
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
                    Picture::Cover(path) | Picture::Whole(path) => load(path),
                    Picture::Frame(path) => {
                        let modified = fs::metadata(path).map_or(0, |m| seconds(&m));
                        let name = format!("{:08x}{modified:x}.jpg", fnv1a(key(path).as_bytes()));
                        let file = thumbs.join(name);
                        load(&file).or_else(|| match is(path, "png") {
                            true => image::open(path).ok().map(|i| player::shrink(i, &file)),
                            false => frames.grab(path, &file),
                        })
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

/// El título que se le ha puesto a un clip. En la 0.2 era el nombre del archivo.
fn title(library: &Library, clip: &Clip) -> String {
    let own = || {
        let name = clip.name();
        clip::given_name(&name, &clip.game, clip.date()).map(str::to_owned)
    };
    library.title(&clip.id).map(str::to_owned).or_else(own).unwrap_or_default()
}

/// Archivos que no son clips, con su tamaño y su fecha: así no se vuelven a abrir.
type Useless = HashMap<PathBuf, (u64, u64)>;

fn scan(folders: &[PathBuf], known: &HashMap<PathBuf, Clip>, useless: &mut Useless) -> Vec<Clip> {
    /// La de cada juego, y una más por si alguien señala la que contiene a todas.
    const DEPTH: usize = 2;
    let mut clips = Vec::new();
    let mut pending: Vec<(PathBuf, usize)> = folders.iter().map(|f| (f.clone(), 0)).collect();
    while let Some((folder, depth)) = pending.pop() {
        for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                // Ni la papelera ni lo que otros programas esconden.
                let hidden = entry.file_name().to_string_lossy().starts_with(['$', '.']);
                if depth < DEPTH && !hidden {
                    pending.push((entry.path(), depth + 1));
                }
            } else {
                clips.extend(entry_clip(&entry, known, useless));
            }
        }
    }
    clips.sort_by(|a, b| b.when.cmp(&a.when).then_with(|| b.path.cmp(&a.path)));
    clips.dedup_by(|a, b| key(&a.path) == key(&b.path));
    clips
}

fn entry_clip(
    entry: &fs::DirEntry,
    known: &HashMap<PathBuf, Clip>,
    useless: &mut Useless,
) -> Option<Clip> {
    let path = entry.path();
    if !is(&path, "mp4") && !is(&path, "png") {
        return None;
    }
    let meta = entry.metadata().ok()?;
    let now = (meta.len(), seconds(&meta));
    if let Some(clip) = known.get(&path).filter(|clip| (clip.bytes, clip.modified) == now) {
        return Some(clip.clone());
    }
    if useless.get(&path) == Some(&now) {
        return None;
    }
    let clip = Clip::read(&path).ok();
    if clip.is_none() {
        useless.insert(path, now);
    }
    clip
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_png(path: &Path, tool: &str) {
        let mut png = png::Encoder::new(File::create(path).unwrap(), 4, 2);
        png.set_color(png::ColorType::Rgb);
        for (key, value) in [
            (shot::TOOL, tool),
            (shot::DATE, "2026-12-31T10:20:30"),
            (shot::GAME, "Pokémon™"),
            (shot::GAME_ID, "steam-1"),
        ] {
            png.add_itxt_chunk(key.into(), value.into()).unwrap();
        }
        png.write_header().unwrap().write_image_data(&[9; 24]).unwrap();
    }

    #[test]
    fn las_capturas_se_reconocen_y_las_demas_imagenes_no() {
        let root = std::env::temp_dir().join(format!("eklypse-estante-{}", std::process::id()));
        let deep = root.join("Clips").join("Pokémon");
        fs::create_dir_all(&deep).unwrap();
        write_png(&deep.join("a.png"), "Eklypse 0.3.0");
        write_png(&root.join("b.png"), "Otro programa");
        fs::write(root.join("roto.mp4"), "no es un vídeo").unwrap();

        let mut useless = Useless::new();
        let clips = scan(&[root.clone(), deep.clone()], &HashMap::new(), &mut useless);
        assert_eq!(clips.len(), 1, "sin repetir aunque se llegue por dos sitios");
        let clip = &clips[0];
        assert!(clip.shot && clip.size == (4, 2) && clip.game == "Pokémon™");
        assert_eq!(clip.date().format(clip::DATE).to_string(), "2026-12-31T10:20:30");
        assert_eq!(useless.len(), 2);

        // Se le reconoce aunque cambie de sitio y de nombre.
        let moved = root.join("otra cosa.png");
        fs::rename(&clip.path, &moved).unwrap();
        assert_eq!(Clip::read(&moved).unwrap().id, clip.id);
        fs::remove_dir_all(root).unwrap();
    }
}
