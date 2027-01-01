//! De los paquetes del búfer a un archivo MP4.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};

use chrono::{DateTime, Local};
use eklypse_core::clip;
use eklypse_core::i18n::T;
use eklypse_core::profile::Codec;
use eklypse_core::protocol::{Job, Problem, SavedClip};
use eklypse_mp4::{Kind, Progressive, Sample, Tags, Track, codec};

use crate::SECOND;
use crate::nal::Params;
use crate::ring::{Snapshot, film};

pub const AUDIO_RATE: u32 = 48_000;
/// Muestras por bloque de AAC.
pub const AUDIO_FRAME: u32 = 1024;

/// Formato de lo que sale de los codificadores.
#[derive(Clone, Debug)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: Codec,
    pub params: Params,
    /// Nombre y caudal de cada pista de audio.
    pub audio: Vec<(String, u32)>,
    /// Pista del búfer en la que va este vídeo.
    pub track: u8,
    /// Es el de los controles, y hay otro igual sin ellos: se nota en el nombre.
    pub marked: bool,
}

impl Format {
    /// Qué pista del archivo le toca a una del búfer. `None` si es del otro vídeo.
    fn place(&self, track: u8) -> Option<usize> {
        match film(track) {
            Some(_) => (track == self.track).then_some(0),
            None => Some(usize::from(track)).filter(|t| *t <= self.audio.len()),
        }
    }

    fn tracks(&self, title: &str) -> Vec<Track> {
        let (w, h, p) = (self.width, self.height, &self.params);
        let entry = match self.codec {
            Codec::H264 => codec::avc1(w, h, &p.sps, &p.pps),
            Codec::Hevc => codec::hvc1(w, h, &p.vps, &p.sps, &p.pps),
        };
        let base = Track {
            kind: Kind::Video,
            name: title.to_owned(),
            timescale: self.fps * 1000,
            size: (w, h),
            entry,
            samples: Vec::new(),
            start: 0,
            delay: 0,
            length: None,
        };
        let audio = self.audio.iter().map(|(name, kbps)| Track {
            kind: Kind::Audio,
            name: name.clone(),
            timescale: AUDIO_RATE,
            size: (0, 0),
            // AAC-LC, 48 kHz, estéreo.
            entry: codec::mp4a(AUDIO_RATE, 2, kbps * 1000, &[0x11, 0x90]),
            ..base.clone()
        });
        let audio: Vec<_> = audio.collect();
        std::iter::once(base).chain(audio).collect()
    }
}

fn units(time: i64, scale: u32) -> u64 {
    ((i128::from(time.max(0)) * i128::from(scale) + i128::from(SECOND / 2)) / i128::from(SECOND))
        as u64
}

/// Guarda del búfer hasta el instante `to`.
///
/// Empieza en el fotograma clave anterior a lo que se pidió, hasta medio segundo antes.
/// Ocultar esa parte con una lista de edición daría la duración exacta, pero el
/// reproductor de Windows las interpreta mal y desincroniza el sonido.
pub fn clip(
    shot: &Snapshot,
    format: &Format,
    job: &Job,
    to: i64,
    when: DateTime<Local>,
) -> io::Result<SavedClip> {
    let mut tracks = format.tracks(&job.game);
    let mut keys = shot.packets.iter().filter(|p| p.track == format.track && p.key);
    let before = keys.clone().take_while(|p| p.time <= shot.from).last();
    let Some(first) = before.or_else(|| keys.next()) else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "búfer vacío"));
    };
    let from = first.time;
    let mut order: Vec<Vec<usize>> = vec![Vec::new(); tracks.len()];
    for (i, p) in shot.packets.iter().enumerate().filter(|(_, p)| p.time >= from) {
        if let Some(place) = format.place(p.track) {
            order[place].push(i);
        }
    }

    for (track, list) in tracks.iter_mut().zip(&order) {
        let Some(&first) = list.first() else { continue };
        let base = shot.packets[first].time;
        track.delay = units(base - from, track.timescale);
        let at = |i: usize| units(shot.packets[list[i]].time - base, track.timescale);
        let samples = (0..list.len()).map(|i| {
            let p = shot.packets[list[i]];
            let duration = match track.kind {
                Kind::Audio => AUDIO_FRAME,
                Kind::Video if i + 1 < list.len() => (at(i + 1) - at(i)) as u32,
                Kind::Video => track.timescale / format.fps,
            };
            Sample { size: p.len, duration, shift: 0, sync: p.key }
        });
        let samples = samples.collect();
        track.samples = samples;
    }
    // Una pista sin una sola muestra confunde a los reproductores.
    let kept: Vec<usize> = (0..tracks.len()).filter(|t| !order[*t].is_empty()).collect();
    let tracks: Vec<Track> = kept.iter().map(|t| tracks[*t].clone()).collect();
    let seconds = tracks[0].seconds() as f32;

    let draft = Draft::new(job, when, format.marked)?;
    let tags = tags(job, when, wave(&shot.levels, from, to), format.marked);
    let mut out = BufWriter::with_capacity(1 << 20, File::create(&draft.partial)?);
    let mut scratch = Vec::new();
    eklypse_mp4::write(&mut out, &tracks, &tags, |out, t, i| {
        let packet = &shot.packets[order[kept[t]][i]];
        out.write_all(shot.read(packet, &mut scratch)?)
    })?;
    let (path, bytes) = draft.publish(out)?;
    Ok(SavedClip {
        path,
        game: job.game.clone(),
        seconds,
        bytes,
        recording: false,
        shot: false,
        copy: None,
    })
}

/// Archivo a medio escribir. Lleva otro nombre hasta que está completo, así que
/// nunca aparece un clip roto en la carpeta; si algo falla, se borra solo.
struct Draft {
    partial: PathBuf,
    folder: PathBuf,
    stem: String,
}

impl Draft {
    fn new(job: &Job, when: DateTime<Local>, marked: bool) -> io::Result<Self> {
        // Se puede guardar un clip en plena grabación y con el mismo nombre.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        fs::create_dir_all(&job.folder)?;
        let mut stem = clip::file_stem(&job.template, &job.game, &job.profile, when);
        if marked {
            stem = format!("{stem} ({})", T::ClipWithControls.s());
        }
        let (id, n) = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let partial = job.folder.join(format!("{stem}.{id}-{n}.parcial"));
        Ok(Self { partial, folder: job.folder.clone(), stem })
    }

    fn publish(self, out: BufWriter<File>) -> io::Result<(PathBuf, u64)> {
        let file = out.into_inner().map_err(io::IntoInnerError::into_error)?;
        let bytes = file.metadata()?.len();
        drop(file);
        let path = clip::free_path(&self.folder, &self.stem, "mp4");
        fs::rename(&self.partial, &path)?;
        Ok((path, bytes))
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        // Tras `publish` ya no existe y esto no hace nada.
        let _ = fs::remove_file(&self.partial);
    }
}

fn tags(job: &Job, when: DateTime<Local>, wave: Vec<u8>, controls: bool) -> Tags {
    Tags {
        title: job.game.clone(),
        tool: concat!("Eklypse ", env!("CARGO_PKG_VERSION")).into(),
        date: when.format(clip::DATE).to_string(),
        game: job.game.clone(),
        game_id: job.game_id.clone(),
        wave,
        controls,
    }
}

fn wave(levels: &[(i64, u8)], from: i64, to: i64) -> Vec<u8> {
    if levels.is_empty() {
        return Vec::new();
    }
    let rate = i64::from(Tags::WAVE_RATE);
    let mut out = vec![0u8; (((to - from) * rate + SECOND - 1) / SECOND).max(1) as usize];
    for &(time, level) in levels {
        if let Some(slot) = out.get_mut(((time - from).max(0) * rate / SECOND) as usize) {
            *slot = (*slot).max(level);
        }
    }
    out
}

pub fn problem(error: &io::Error) -> Problem {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Problem::DiskFull,
        io::ErrorKind::NotFound if error.get_ref().is_some() => Problem::NothingToSave,
        io::ErrorKind::PermissionDenied
        | io::ErrorKind::NotFound
        | io::ErrorKind::ReadOnlyFilesystem
        | io::ErrorKind::InvalidFilename => Problem::FolderUnavailable,
        _ => Problem::Unexpected,
    }
}

/// Paquete camino del disco en una grabación larga.
struct Piece {
    /// Pista del archivo.
    track: usize,
    time: i64,
    key: bool,
    data: Vec<u8>,
}

/// Grabación larga: escribe en su propio hilo para que un disco lento no frene
/// la captura.
pub struct Recording {
    pub started: i64,
    format: Format,
    pieces: Sender<Piece>,
    writer: JoinHandle<io::Result<SavedClip>>,
}

impl Recording {
    pub fn start(format: Format, job: &Job, now: i64, when: DateTime<Local>) -> io::Result<Self> {
        let draft = Draft::new(job, when, format.marked)?;
        let file = BufWriter::with_capacity(1 << 20, File::create(&draft.partial)?);
        let out = Progressive::new(file, format.tracks(&job.game))?;
        let (pieces, inbox) = channel();
        let (tags, game) = (tags(job, when, Vec::new(), format.marked), job.game.clone());
        let (fps, count) = (format.fps, format.audio.len() + 1);
        let writer = thread::Builder::new().name("grabación".into()).spawn(move || {
            let (out, seconds) = write_pieces(out, &inbox, fps, count, &tags)?;
            let (path, bytes) = draft.publish(out)?;
            Ok(SavedClip { path, game, seconds, bytes, recording: true, shot: false, copy: None })
        })?;
        Ok(Self { started: now, format, pieces, writer })
    }

    pub fn push(&self, track: u8, time: i64, key: bool, data: &[u8]) {
        if let Some(track) = self.format.place(track) {
            // Si el hilo ya falló, el error se recoge en `finish`.
            let _ = self.pieces.send(Piece { track, time, key, data: data.to_vec() });
        }
    }

    pub fn failed(&self) -> bool {
        self.writer.is_finished()
    }

    pub fn finish(self) -> io::Result<SavedClip> {
        drop(self.pieces);
        self.writer.join().unwrap_or_else(|_| Err(io::Error::other("el hilo de escritura falló")))
    }
}

fn write_pieces(
    mut out: Progressive<BufWriter<File>>,
    inbox: &Receiver<Piece>,
    fps: u32,
    tracks: usize,
    tags: &Tags,
) -> io::Result<(BufWriter<File>, f32)> {
    let mut start: Option<i64> = None;
    // El vídeo se escribe con un fotograma de retraso para saber cuánto dura.
    let mut held: Option<Piece> = None;
    // El audio de los primeros instantes puede llegar antes que la imagen.
    let mut early: Vec<Piece> = Vec::new();
    let mut seen = vec![false; tracks];
    let mut end = 0;

    let mut audio = |out: &mut Progressive<_>, piece: Piece, from: i64| -> io::Result<()> {
        if piece.time < from {
            return Ok(());
        }
        if !std::mem::replace(&mut seen[piece.track], true) {
            let track = out.track_mut(piece.track);
            track.delay = units(piece.time - from, track.timescale);
        }
        let size = piece.data.len() as u32;
        let sample = Sample { size, duration: AUDIO_FRAME, shift: 0, sync: true };
        out.push(piece.track, sample, &[&piece.data])
    };

    for piece in inbox {
        if piece.track > 0 {
            match start {
                Some(from) => audio(&mut out, piece, from)?,
                None => early.push(piece),
            }
            continue;
        }
        let Some(from) = start else {
            if piece.key {
                start = Some(piece.time);
                for p in early.drain(..) {
                    audio(&mut out, p, piece.time)?;
                }
                held = Some(piece);
            }
            continue;
        };
        end = piece.time;
        if let Some(last) = held.replace(piece) {
            let scale = fps * 1000;
            let next = held.as_ref().map_or(end, |p| p.time);
            let duration = units(next - from, scale) - units(last.time - from, scale);
            let sample = Sample {
                size: last.data.len() as u32,
                duration: duration as u32,
                shift: 0,
                sync: last.key,
            };
            out.push(0, sample, &[&last.data])?;
        }
    }
    let Some(from) = start.filter(|_| end > 0) else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "grabación vacía"));
    };
    if let Some(last) = held {
        let size = last.data.len() as u32;
        out.push(0, Sample { size, duration: 1000, shift: 0, sync: last.key }, &[&last.data])?;
    }
    Ok((out.finish(tags)?, (end - from) as f32 / SECOND as f32))
}

#[cfg(test)]
mod tests {
    use eklypse_core::color::Rgb;
    use eklypse_core::i18n::Lang;
    use eklypse_core::profile::{Audio, Capture, Controls};
    use eklypse_mp4::Movie;

    use super::*;
    use crate::ring::{Ring, TWIN};

    fn setup(name: &str) -> (Format, Job) {
        let folder = std::env::temp_dir().join(format!("ek-{name}-{}", std::process::id()));
        let format = Format {
            width: 1280,
            height: 720,
            fps: 60,
            codec: Codec::H264,
            params: Params { vps: vec![], sps: vec![0x67, 100, 0, 31, 9], pps: vec![0x68, 1] },
            audio: vec![("Juego".into(), 160)],
            track: 0,
            marked: false,
        };
        let job = Job {
            window: 0,
            pid: 0,
            game_id: "known-prueba".into(),
            game: "Juego: de prueba".into(),
            profile: "Principal".into(),
            lang: Lang::Es,
            capture: Capture::default(),
            audio: Audio::default(),
            controls: Controls::default(),
            accent: Rgb::WHITE,
            folder,
            template: "{game}".into(),
            cache: PathBuf::new(),
        };
        (format, job)
    }

    /// Vídeo a 60 y audio en bloques de 1024, como llegan de verdad.
    fn feed(seconds: i64, mut push: impl FnMut(u8, i64, bool, &[u8])) {
        let mut block = 0i64;
        for i in 0..seconds * 60 {
            let time = i * SECOND / 60;
            push(0, time, i % 60 == 0, &[i as u8; 900]);
            while block * 1024 * SECOND / 48_000 < time - SECOND / 5 {
                push(1, block * 1024 * SECOND / 48_000, true, &[block as u8; 300]);
                block += 1;
            }
        }
    }

    #[test]
    fn un_clip_dura_lo_pedido_y_va_sincronizado() {
        let (format, job) = setup("clip");
        let mut ring = Ring::new(6 * SECOND, None);
        feed(12, |track, time, key, data| {
            ring.push(track, time, data.len(), |out| {
                out.extend_from_slice(data);
                key
            })
            .unwrap();
        });
        for i in 0..44 {
            ring.push_level(i * SECOND / 4, i as u8);
        }
        let to = 23 * SECOND / 2;
        let shot = ring.snapshot(to - 5 * SECOND, to).unwrap();
        let saved = clip(&shot, &format, &job, to, Local::now()).unwrap();
        assert!(saved.path.ends_with("Juego de prueba.mp4"));
        // Pedido desde 6,5 s; el fotograma clave anterior está en el 6.
        assert!((saved.seconds - 5.5).abs() < 0.02, "{}", saved.seconds);

        let movie = Movie::read(&mut File::open(&saved.path).unwrap()).unwrap();
        fs::remove_dir_all(&job.folder).unwrap();
        assert_eq!(movie.tags.game_id, "known-prueba");
        assert_eq!(movie.tags.wave[0], 24, "6 s × 4 valores");
        let (video, audio) = (&movie.tracks[0], &movie.tracks[1]);
        assert!(video.samples[0].sync);
        assert!(video.samples.iter().all(|s| s.duration == 1000), "ritmo constante exacto");
        // Nada de inicios ocultos, que Windows interpreta mal.
        assert_eq!((video.start, video.delay, audio.start), (0, 0, 0));
        // El primer bloque de audio empieza dentro de los 21 ms siguientes.
        assert_eq!((6 * 48_000 + audio.delay) % 1024, 0, "{}", audio.delay);
        assert!(audio.delay < 1024);
    }

    #[test]
    fn una_grabacion_larga_se_puede_leer() {
        let (format, job) = setup("larga");
        let recording = Recording::start(format, &job, 0, Local::now()).unwrap();
        feed(3, |track, time, key, data| recording.push(track, time, key, data));
        let saved = recording.finish().unwrap();
        let movie = Movie::read(&mut File::open(&saved.path).unwrap()).unwrap();
        fs::remove_dir_all(&job.folder).unwrap();
        assert!(saved.recording);
        assert_eq!(movie.tracks[0].samples.len(), 180);
        assert!((movie.seconds() - 3.0).abs() < 0.01, "{}", movie.seconds());
        assert_eq!((movie.tracks[1].start, movie.tracks[1].delay), (0, 0));
    }

    #[test]
    fn un_clip_durante_una_grabacion_no_la_pisa() {
        let (format, job) = setup("colision");
        let recording = Recording::start(format.clone(), &job, 0, Local::now()).unwrap();
        let mut ring = Ring::new(5 * SECOND, None);
        feed(3, |track, time, key, data| {
            recording.push(track, time, key, data);
            ring.push(track, time, data.len(), |out| {
                out.extend_from_slice(data);
                key
            })
            .unwrap();
        });
        let shot = ring.snapshot(0, 3 * SECOND).unwrap();
        let short = clip(&shot, &format, &job, 3 * SECOND, Local::now()).unwrap();
        let long = recording.finish().unwrap();
        assert_ne!(short.path, long.path);
        for saved in [&short, &long] {
            let movie = Movie::read(&mut File::open(&saved.path).unwrap()).unwrap();
            assert_eq!(movie.tracks[0].samples.len(), 180);
        }
        assert_eq!(fs::read_dir(&job.folder).unwrap().count(), 2, "sin temporales");
        fs::remove_dir_all(&job.folder).unwrap();
    }

    #[test]
    fn dos_videos_dan_dos_archivos_con_el_mismo_sonido() {
        let (clean, job) = setup("doble");
        let marked = Format { track: TWIN, marked: true, ..clean.clone() };
        let when = Local::now();
        let long = [&clean, &marked]
            .map(|format| Recording::start(format.clone(), &job, 0, when).unwrap());
        let mut ring = Ring::new(6 * SECOND, None);
        feed(5, |track, time, key, data| {
            // El segundo vídeo pesa el doble, para distinguirlo.
            let heavy = data.repeat(2);
            let both = [(track, data), (TWIN, &heavy)];
            for (track, data) in both.into_iter().take(if track == 0 { 2 } else { 1 }) {
                long.iter().for_each(|recording| recording.push(track, time, key, data));
                let write = |out: &mut Vec<u8>| {
                    out.extend_from_slice(data);
                    key
                };
                ring.push(track, time, data.len(), write).unwrap();
            }
        });
        let to = 4 * SECOND;
        let shot = ring.snapshot(SECOND, to).unwrap();
        let short = [&clean, &marked].map(|f| clip(&shot, f, &job, to, when).unwrap());
        let long = long.map(|recording| recording.finish().unwrap());
        for (pair, frames) in [(&short, 180), (&long, 300)] {
            let movies = [0, 1].map(|i| {
                let movie = Movie::read(&mut File::open(&pair[i].path).unwrap()).unwrap();
                let name = pair[i].path.file_stem().unwrap().to_string_lossy().into_owned();
                assert_eq!(movie.tags.controls, i == 1, "{name}");
                assert_eq!(name.contains("(con controles)"), i == 1, "{name}");
                movie
            });
            let sizes = [0, 1].map(|i| movies[i].tracks[0].samples[7].size);
            assert_eq!(sizes, [900, 1800]);
            assert!(movies.iter().all(|m| m.tracks.len() == 2));
            assert!(movies.iter().all(|m| m.tracks[0].samples.len() == frames));
            assert_eq!(movies[0].tracks[1].samples.len(), movies[1].tracks[1].samples.len());
        }
        fs::remove_dir_all(&job.folder).unwrap();
    }

    #[test]
    fn sin_nada_que_guardar_lo_dice() {
        let (format, job) = setup("vacio");
        let mut ring = Ring::new(SECOND, None);
        let shot = ring.snapshot(0, SECOND).unwrap();
        let error = clip(&shot, &format, &job, SECOND, Local::now()).unwrap_err();
        assert_eq!(problem(&error), Problem::NothingToSave);
        let recording = Recording::start(format, &job, 0, Local::now()).unwrap();
        let error = recording.finish().unwrap_err();
        assert_eq!(problem(&error), Problem::NothingToSave);
        assert_eq!(fs::read_dir(&job.folder).unwrap().count(), 0, "sin restos");
        fs::remove_dir_all(&job.folder).unwrap();
    }
}
