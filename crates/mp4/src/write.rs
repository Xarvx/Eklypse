//! Escritura.

use std::io::{self, Seek, SeekFrom, Write};

use crate::{Kind, MOVIE_SCALE, Sample, Tags, Track};

/// Cajas en construcción. MP4 es todo big-endian.
#[derive(Default)]
pub(crate) struct Buf(pub Vec<u8>);

impl Buf {
    pub fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    pub fn u16(&mut self, v: u16) {
        self.bytes(&v.to_be_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.bytes(&v.to_be_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.bytes(&v.to_be_bytes());
    }
}

/// Caja con contenido; el tamaño se rellena al cerrar.
pub(crate) fn nested(b: &mut Buf, name: &[u8; 4], body: impl FnOnce(&mut Buf)) {
    let at = b.0.len();
    b.u32(0);
    b.bytes(name);
    body(b);
    let size = (b.0.len() - at) as u32;
    b.0[at..at + 4].copy_from_slice(&size.to_be_bytes());
}

pub(crate) fn full(
    b: &mut Buf,
    name: &[u8; 4],
    version: u8,
    flags: u32,
    body: impl FnOnce(&mut Buf),
) {
    nested(b, name, |b| {
        b.u32(u32::from(version) << 24 | flags);
        body(b);
    });
}

/// Muestras seguidas de una misma pista dentro del archivo.
#[derive(Clone, Copy, Debug)]
struct Chunk {
    track: usize,
    first: usize,
    count: usize,
    offset: u64,
    bytes: u64,
}

/// Escribe un MP4 completo con el índice delante. `data` vuelca cada muestra
/// directamente en la salida, sin copias intermedias.
pub fn write<W: Write>(
    out: &mut W,
    tracks: &[Track],
    tags: &Tags,
    mut data: impl FnMut(&mut W, usize, usize) -> io::Result<()>,
) -> io::Result<()> {
    let mut chunks = interleave(tracks);
    let total: u64 = chunks.iter().map(|c| c.bytes).sum();
    let wide = total > u64::from(u32::MAX) - (64 << 20);

    let mut head = Buf::default();
    ftyp(&mut head);
    // El índice mide lo mismo sean cuales sean las posiciones: se calcula una
    // vez para saber dónde empiezan los datos y otra con los valores buenos.
    let index = moov(tracks, &chunks, wide, tags).0.len() as u64;
    let start = head.0.len() as u64 + index + if wide { 16 } else { 8 };
    for chunk in &mut chunks {
        chunk.offset += start;
    }
    head.bytes(&moov(tracks, &chunks, wide, tags).0);
    if wide {
        head.u32(1);
        head.bytes(b"mdat");
        head.u64(total + 16);
    } else {
        head.u32(total as u32 + 8);
        head.bytes(b"mdat");
    }
    out.write_all(&head.0)?;
    for chunk in &chunks {
        for i in chunk.first..chunk.first + chunk.count {
            data(out, chunk.track, i)?;
        }
    }
    out.flush()
}

/// Alterna las pistas cada medio segundo: ni el disco ni el reproductor tienen
/// que ir dando saltos.
fn interleave(tracks: &[Track]) -> Vec<Chunk> {
    let mut next = vec![(0usize, 0u64); tracks.len()];
    let mut chunks = Vec::new();
    let mut offset = 0;
    let mut half = 1u64;
    while next.iter().zip(tracks).any(|((i, _), t)| *i < t.samples.len()) {
        for (track, (index, time)) in next.iter_mut().enumerate() {
            let t = &tracks[track];
            let until = half * u64::from(t.timescale) / 2;
            let (first, mut bytes) = (*index, 0u64);
            while *index < t.samples.len() && *time < until {
                bytes += u64::from(t.samples[*index].size);
                *time += u64::from(t.samples[*index].duration);
                *index += 1;
            }
            if *index > first {
                chunks.push(Chunk { track, first, count: *index - first, offset, bytes });
                offset += bytes;
            }
        }
        half += 1;
    }
    chunks
}

fn ftyp(b: &mut Buf) {
    nested(b, b"ftyp", |b| {
        b.bytes(b"isom");
        b.u32(0x200);
        b.bytes(b"isomiso2mp41");
    });
}

fn to_movie(value: u64, scale: u32) -> u64 {
    (u128::from(value) * u128::from(MOVIE_SCALE) / u128::from(scale.max(1))) as u64
}

/// Con varias pistas de sonido, cuál hay que repetir al final del índice.
///
/// Casi todos los reproductores hacen sonar la primera; el de Windows, la última,
/// digan lo que digan sus marcas. Repetida, suena la misma en todos. Los datos no
/// se copian: las dos apuntan al mismo sitio.
fn doubled(tracks: &[Track]) -> Option<usize> {
    let mut sounds = tracks.iter().enumerate().filter(|(_, t)| t.kind == Kind::Audio);
    let first = sounds.next()?.0;
    sounds.next().map(|_| first)
}

fn moov(tracks: &[Track], chunks: &[Chunk], wide: bool, tags: &Tags) -> Buf {
    let mut out = Buf::default();
    let shown = |t: &Track| to_movie(t.shown() + t.delay, t.timescale);
    let order: Vec<usize> = (0..tracks.len()).chain(doubled(tracks)).collect();
    nested(&mut out, b"moov", |b| {
        full(b, b"mvhd", 1, 0, |b| {
            b.u64(0);
            b.u64(0);
            b.u32(MOVIE_SCALE);
            b.u64(tracks.iter().map(shown).max().unwrap_or(0));
            b.u32(0x0001_0000);
            b.u16(0x0100);
            b.bytes(&[0; 10]);
            matrix(b);
            b.bytes(&[0; 24]);
            b.u32(order.len() as u32 + 1);
        });
        for (id, i) in order.into_iter().enumerate() {
            let other = tracks[..i].iter().any(|t| t.kind == tracks[i].kind);
            // Solo la primera pista de cada tipo está activa: el resto se elige en
            // el reproductor o en el editor. La repetida no se ofrece.
            let flags = match (id == i, other) {
                (true, false) => 7,
                (true, true) => 6,
                _ => 0,
            };
            let head = Head { id: id as u32 + 1, flags, shown: shown(&tracks[i]) };
            trak(b, head, i, &tracks[i], chunks, wide);
        }
        udta(b, tags);
    });
    out
}

fn matrix(b: &mut Buf) {
    for v in [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        b.u32(v);
    }
}

struct Head {
    id: u32,
    /// 1 si está activa, más 2 y 4 si forma parte de la película.
    flags: u32,
    /// Duración, en la escala de la película.
    shown: u64,
}

fn trak(b: &mut Buf, head: Head, index: usize, track: &Track, chunks: &[Chunk], wide: bool) {
    let video = track.kind == Kind::Video;
    nested(b, b"trak", |b| {
        full(b, b"tkhd", 1, head.flags, |b| {
            b.u64(0);
            b.u64(0);
            b.u32(head.id);
            b.u32(0);
            b.u64(head.shown);
            b.bytes(&[0; 8]);
            b.u16(0);
            b.u16(if video { 0 } else { 1 });
            b.u16(if video { 0 } else { 0x0100 });
            b.u16(0);
            matrix(b);
            b.u32(track.size.0 << 16);
            b.u32(track.size.1 << 16);
        });
        if track.start > 0 || track.delay > 0 || track.length.is_some() {
            nested(b, b"edts", |b| {
                full(b, b"elst", 1, 0, |b| {
                    b.u32(if track.delay > 0 { 2 } else { 1 });
                    if track.delay > 0 {
                        b.u64(to_movie(track.delay, track.timescale));
                        b.u64(u64::MAX);
                        b.u32(0x0001_0000);
                    }
                    b.u64(to_movie(track.shown(), track.timescale));
                    b.u64(track.start);
                    b.u32(0x0001_0000);
                });
            });
        }
        nested(b, b"mdia", |b| {
            full(b, b"mdhd", 1, 0, |b| {
                b.u64(0);
                b.u64(0);
                b.u32(track.timescale);
                b.u64(track.media_duration());
                b.u16(0x55C4); // «und»
                b.u16(0);
            });
            full(b, b"hdlr", 0, 0, |b| {
                b.u32(0);
                b.bytes(if video { b"vide" } else { b"soun" });
                b.bytes(&[0; 12]);
                b.bytes(track.name.as_bytes());
                b.bytes(&[0]);
            });
            nested(b, b"minf", |b| {
                if video {
                    full(b, b"vmhd", 0, 1, |b| b.bytes(&[0; 8]));
                } else {
                    full(b, b"smhd", 0, 0, |b| b.bytes(&[0; 4]));
                }
                nested(b, b"dinf", |b| {
                    full(b, b"dref", 0, 0, |b| {
                        b.u32(1);
                        full(b, b"url ", 0, 1, |_| {});
                    });
                });
                nested(b, b"stbl", |b| stbl(b, index, track, chunks, wide));
            });
        });
    });
}

fn stbl(b: &mut Buf, index: usize, track: &Track, chunks: &[Chunk], wide: bool) {
    full(b, b"stsd", 0, 0, |b| {
        b.u32(1);
        b.bytes(&track.entry);
    });
    full(b, b"stts", 0, 0, |b| {
        runs(b, track.samples.iter().map(|s| s.duration));
    });
    if track.samples.iter().any(|s| s.shift != 0) {
        full(b, b"ctts", 1, 0, |b| {
            runs(b, track.samples.iter().map(|s| s.shift as u32));
        });
    }
    if track.samples.iter().any(|s| !s.sync) {
        full(b, b"stss", 0, 0, |b| {
            let at = b.0.len();
            b.u32(0);
            let mut count = 0u32;
            for (i, _) in track.samples.iter().enumerate().filter(|(_, s)| s.sync) {
                b.u32(i as u32 + 1);
                count += 1;
            }
            b.0[at..at + 4].copy_from_slice(&count.to_be_bytes());
        });
    }
    let own = || chunks.iter().filter(|c| c.track == index);
    full(b, b"stsc", 0, 0, |b| {
        let at = b.0.len();
        b.u32(0);
        let (mut entries, mut last) = (0u32, 0);
        for (i, chunk) in own().enumerate() {
            if chunk.count != last {
                b.u32(i as u32 + 1);
                b.u32(chunk.count as u32);
                b.u32(1);
                last = chunk.count;
                entries += 1;
            }
        }
        b.0[at..at + 4].copy_from_slice(&entries.to_be_bytes());
    });
    full(b, b"stsz", 0, 0, |b| {
        b.u32(0);
        b.u32(track.samples.len() as u32);
        for s in &track.samples {
            b.u32(s.size);
        }
    });
    full(b, if wide { b"co64" } else { b"stco" }, 0, 0, |b| {
        b.u32(own().count() as u32);
        for chunk in own() {
            if wide {
                b.u64(chunk.offset);
            } else {
                b.u32(chunk.offset as u32);
            }
        }
    });
}

/// Tabla comprimida por repeticiones: `(cuántas, valor)`.
fn runs(b: &mut Buf, values: impl Iterator<Item = u32>) {
    let at = b.0.len();
    b.u32(0);
    let mut entries = 0u32;
    let mut run: Option<(u32, u32)> = None;
    let mut flush = |b: &mut Buf, (count, value): (u32, u32)| {
        b.u32(count);
        b.u32(value);
        entries += 1;
    };
    for value in values {
        match &mut run {
            Some((count, v)) if *v == value => *count += 1,
            _ => {
                if let Some(done) = run.replace((1, value)) {
                    flush(b, done);
                }
            }
        }
    }
    if let Some(done) = run {
        flush(b, done);
    }
    b.0[at..at + 4].copy_from_slice(&entries.to_be_bytes());
}

pub(crate) const VENDOR: &str = "eklypse";

fn udta(b: &mut Buf, tags: &Tags) {
    let data = |b: &mut Buf, kind: u32, value: &[u8]| {
        nested(b, b"data", |b| {
            b.u32(kind);
            b.u32(0);
            b.bytes(value);
        });
    };
    nested(b, b"udta", |b| {
        full(b, b"meta", 0, 0, |b| {
            full(b, b"hdlr", 0, 0, |b| {
                b.u32(0);
                b.bytes(b"mdirappl");
                b.bytes(&[0; 9]);
            });
            nested(b, b"ilst", |b| {
                let standard: [(&[u8; 4], &str); 3] =
                    [(b"\xA9nam", &tags.title), (b"\xA9too", &tags.tool), (b"\xA9day", &tags.date)];
                for (name, value) in standard {
                    if !value.is_empty() {
                        nested(b, name, |b| data(b, 1, value.as_bytes()));
                    }
                }
                let own: [(&str, u32, &[u8]); 4] = [
                    ("game", 1, tags.game.as_bytes()),
                    ("game_id", 1, tags.game_id.as_bytes()),
                    ("wave", 0, &tags.wave),
                    ("controls", 1, if tags.controls { b"1" } else { b"" }),
                ];
                for (name, kind, value) in own {
                    if !value.is_empty() {
                        nested(b, b"----", |b| {
                            full(b, b"mean", 0, 0, |b| b.bytes(VENDOR.as_bytes()));
                            full(b, b"name", 0, 0, |b| b.bytes(name.as_bytes()));
                            data(b, kind, value);
                        });
                    }
                }
            });
        });
    });
}

/// Escritura sobre la marcha para grabaciones largas: los datos van al disco
/// según llegan y el índice se añade al terminar.
pub struct Progressive<W> {
    out: W,
    tracks: Vec<Track>,
    chunks: Vec<Chunk>,
    position: u64,
}

impl<W: Write + Seek> Progressive<W> {
    /// Las muestras que traigan las pistas se ignoran: solo cuenta su formato.
    pub fn new(mut out: W, mut tracks: Vec<Track>) -> io::Result<Self> {
        for track in &mut tracks {
            track.samples.clear();
        }
        let mut head = Buf::default();
        ftyp(&mut head);
        head.u32(1);
        head.bytes(b"mdat");
        head.u64(16);
        out.write_all(&head.0)?;
        Ok(Self { out, tracks, chunks: Vec::new(), position: head.0.len() as u64 })
    }

    /// Añade una muestra, que puede venir en varios trozos.
    pub fn push(&mut self, track: usize, sample: Sample, parts: &[&[u8]]) -> io::Result<()> {
        for part in parts {
            self.out.write_all(part)?;
        }
        let bytes = u64::from(sample.size);
        let first = self.tracks[track].samples.len();
        self.tracks[track].samples.push(sample);
        match self.chunks.last_mut() {
            Some(c) if c.track == track && c.bytes < (1 << 20) => {
                c.count += 1;
                c.bytes += bytes;
            }
            _ => self.chunks.push(Chunk { track, first, count: 1, offset: self.position, bytes }),
        }
        self.position += bytes;
        Ok(())
    }

    pub fn bytes(&self) -> u64 {
        self.position
    }

    pub fn track_mut(&mut self, index: usize) -> &mut Track {
        &mut self.tracks[index]
    }

    pub fn finish(mut self, tags: &Tags) -> io::Result<W> {
        let mut head = Buf::default();
        ftyp(&mut head);
        let mdat = head.0.len() as u64;
        self.out.write_all(&moov(&self.tracks, &self.chunks, true, tags).0)?;
        self.out.seek(SeekFrom::Start(mdat + 8))?;
        self.out.write_all(&(self.position - mdat).to_be_bytes())?;
        self.out.flush()?;
        Ok(self.out)
    }
}
