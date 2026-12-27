//! De los paquetes del búfer a un archivo MP4.

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};

use chrono::{DateTime, Local};
use eklypse_core::clip;
use eklypse_core::profile::Codec;
use eklypse_core::protocol::{Job, Problem, SavedClip};
use eklypse_mp4::{Kind, Progressive, Sample, Tags, Track, codec};

use crate::SECOND;
use crate::nal::Params;
use crate::ring::Snapshot;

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
}

impl Format {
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

/// Guarda el tramo `[from, to)` del búfer.
///
/// Empieza en el fotograma clave anterior a `from`, hasta medio segundo antes.
/// Ocultar esa parte con una lista de edición daría la duración exacta, pero el
/// reproductor de Windows las interpreta mal y desincroniza el sonido.
pub fn clip(shot: &Snapshot, format: &Format, job: &Job, to: i64) -> io::Result<SavedClip> {
    let mut tracks = format.tracks(&job.game);
    let Some(first) = shot.packets.iter().find(|p| p.track == 0 && p.key) else {
        return Err(io::Error::new(io::ErrorKind::NotFound, "búfer vacío"));
    };
    let from = first.time;
    let mut order: Vec<Vec<usize>> = vec![Vec::new(); tracks.len()];
    for (i, p) in shot.packets.iter().enumerate().filter(|(_, p)| p.time >= from) {
        if let Some(list) = order.get_mut(usize::from(p.track)) {
            list.push(i);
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

    let when = Local::now();
    let draft = Draft::new(job, when)?;
    let tags = tags(job, when, wave(&shot.levels, from, to));
    let mut out = BufWriter::with_capacity(1 << 20, File::create(&draft.partial)?);
    let mut scratch = Vec::new();
    eklypse_mp4::write(&mut out, &tracks, &tags, |out, t, i| {
        let packet = &shot.packets[order[kept[t]][i]];
        out.write_all(shot.read(packet, &mut scratch)?)
    })?;
    let (path, bytes) = draft.publish(out)?;
    Ok(SavedClip { path, game: job.game.clone(), seconds, bytes, recording: false })
}

/// Archivo a medio escribir. Lleva otro nombre hasta que está completo, así que
/// nunca aparece un clip roto en la carpeta; si algo falla, se borra solo.
struct Draft {
    partial: PathBuf,
    folder: PathBuf,
    stem: String,
}

impl Draft {
    fn new(job: &Job, when: DateTime<Local>) -> io::Result<Self> {
        // Se puede guardar un clip en plena grabación y con el mismo nombre.
        static NEXT: AtomicU32 = AtomicU32::new(0);
        fs::create_dir_all(&job.folder)?;
        let stem = clip::file_stem(&job.template, &job.game, &job.profile, when);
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

fn tags(job: &Job, when: DateTime<Local>, wave: Vec<u8>) -> Tags {
    Tags {
        title: job.game.clone(),
        tool: concat!("Eklypse ", env!("CARGO_PKG_VERSION")).into(),
        date: when.format("%Y-%m-%dT%H:%M:%S").to_string(),
        game: job.game.clone(),
        game_id: job.game_id.clone(),
        wave,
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
    track: u8,
    time: i64,
    key: bool,
    data: Vec<u8>,
}

/// Grabación larga: escribe en su propio hilo para que un disco lento no frene
/// la captura.
pub struct Recording {
    pub started: i64,
    pieces: Sender<Piece>,
    writer: JoinHandle<io::Result<SavedClip>>,
}

impl Recording {
    pub fn start(format: &Format, job: &Job, now: i64) -> io::Result<Self> {
        let when = Local::now();
        let draft = Draft::new(job, when)?;
        let file = BufWriter::with_capacity(1 << 20, File::create(&draft.partial)?);
        let out = Progressive::new(file, format.tracks(&job.game))?;
        let (pieces, inbox) = channel();
        let (fps, tags, game) = (format.fps, tags(job, when, Vec::new()), job.game.clone());
        let writer = thread::Builder::new().name("grabación".into()).spawn(move || {
            let (out, seconds) = write_pieces(out, &inbox, fps, &tags)?;
            let (path, bytes) = draft.publish(out)?;
            Ok(SavedClip { path, game, seconds, bytes, recording: true })
        })?;
        Ok(Self { started: now, pieces, writer })
    }

    pub fn push(&self, track: u8, time: i64, key: bool, data: &[u8]) {
        // Si el hilo ya falló, el error se recoge en `finish`.
        let _ = self.pieces.send(Piece { track, time, key, data: data.to_vec() });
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
    tags: &Tags,
) -> io::Result<(BufWriter<File>, f32)> {
    let mut start: Option<i64> = None;
    // El vídeo se escribe con un fotograma de retraso para saber cuánto dura.
    let mut held: Option<Piece> = None;
    // El audio de los primeros instantes puede llegar antes que la imagen.
    let mut early: Vec<Piece> = Vec::new();
    let mut seen = [false; 8];
    let mut end = 0;

    let mut audio = |out: &mut Progressive<_>, piece: Piece, from: i64| -> io::Result<()> {
        if piece.time < from {
            return Ok(());
        }
        let track = usize::from(piece.track);
        if !std::mem::replace(&mut seen[track], true) {
            let track = out.track_mut(track);
            track.delay = units(piece.time - from, track.timescale);
        }
        let size = piece.data.len() as u32;
        let sample = Sample { size, duration: AUDIO_FRAME, shift: 0, sync: true };
        out.push(track, sample, &[&piece.data])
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
    use eklypse_core::i18n::Lang;
    use eklypse_core::profile::{Audio, Capture};
    use eklypse_mp4::Movie;

    use super::*;
    use crate::ring::Ring;

    fn setup(name: &str) -> (Format, Job) {
        let folder = std::env::temp_dir().join(format!("ek-{name}-{}", std::process::id()));
        let format = Format {
            width: 1280,
            height: 720,
            fps: 60,
            codec: Codec::H264,
            params: Params { vps: vec![], sps: vec![0x67, 100, 0, 31, 9], pps: vec![0x68, 1] },
            audio: vec![("Juego".into(), 160)],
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
        let saved = clip(&shot, &format, &job, to).unwrap();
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
        let recording = Recording::start(&format, &job, 0).unwrap();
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
        let recording = Recording::start(&format, &job, 0).unwrap();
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
        let short = clip(&shot, &format, &job, 3 * SECOND).unwrap();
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
    fn sin_nada_que_guardar_lo_dice() {
        let (format, job) = setup("vacio");
        let mut ring = Ring::new(SECOND, None);
        let shot = ring.snapshot(0, SECOND).unwrap();
        let error = clip(&shot, &format, &job, SECOND).unwrap_err();
        assert_eq!(problem(&error), Problem::NothingToSave);
        let error = Recording::start(&format, &job, 0).unwrap().finish().unwrap_err();
        assert_eq!(problem(&error), Problem::NothingToSave);
        assert_eq!(fs::read_dir(&job.folder).unwrap().count(), 0, "sin restos");
        fs::remove_dir_all(&job.folder).unwrap();
    }
}
