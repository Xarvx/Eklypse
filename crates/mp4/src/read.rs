//! Lectura del índice. Los archivos pueden venir de cualquier sitio, así que
//! todo se comprueba antes de creérselo.

use std::io::{self, Read, Seek, SeekFrom};

use crate::write::VENDOR;
use crate::{Kind, MOVIE_SCALE, Sample, Tags, Track};

/// Índice de un MP4 ya abierto.
#[derive(Clone, Debug, Default)]
pub struct Movie {
    pub tracks: Vec<Track>,
    /// Posición de cada muestra en el archivo, por pista.
    pub offsets: Vec<Vec<u64>>,
    pub tags: Tags,
}

/// Un índice mayor que esto no es de un clip.
const MAX_INDEX: u64 = 128 << 20;

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("MP4 no válido: {what}"))
}

impl Movie {
    pub fn read(file: &mut (impl Read + Seek)) -> io::Result<Self> {
        let length = file.seek(SeekFrom::End(0))?;
        let mut at = 0u64;
        while at + 8 <= length {
            file.seek(SeekFrom::Start(at))?;
            let mut head = [0u8; 16];
            let have = usize::try_from(length - at).unwrap_or(16).min(16);
            file.read_exact(&mut head[..have])?;
            let short = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
            let (size, skip) = match short {
                0 => (length - at, 8),
                1 if have == 16 => {
                    (u64::from_be_bytes(head[8..16].try_into().map_err(|_| bad("tamaño"))?), 16)
                }
                n => (u64::from(n), 8),
            };
            if size < skip || size > length - at {
                return Err(bad("caja fuera del archivo"));
            }
            if &head[4..8] == b"moov" {
                if size > MAX_INDEX {
                    return Err(bad("índice demasiado grande"));
                }
                let mut body = vec![0; (size - skip) as usize];
                file.seek(SeekFrom::Start(at + skip))?;
                file.read_exact(&mut body)?;
                return Self::parse(&body, length);
            }
            at += size;
        }
        Err(bad("falta el índice"))
    }

    fn parse(moov: &[u8], file_length: u64) -> io::Result<Self> {
        let mut movie = Self::default();
        let mut scale = MOVIE_SCALE;
        for (name, body) in boxes(moov) {
            match &name {
                b"mvhd" => {
                    let at = if body.first() == Some(&1) { 20 } else { 12 };
                    scale = Cursor(body).skip(at)?.u32()?.max(1);
                }
                b"trak" => {
                    if let Some((track, offsets)) = trak(body, scale, file_length)? {
                        movie.tracks.push(track);
                        movie.offsets.push(offsets);
                    }
                }
                b"udta" => movie.tags = tags(body),
                _ => {}
            }
        }
        // La que se repite al final para el reproductor de Windows no cuenta.
        if let Some((last, rest)) = movie.offsets.split_last()
            && !last.is_empty()
            && rest.contains(last)
        {
            movie.offsets.pop();
            movie.tracks.pop();
        }
        if movie.tracks.is_empty() { Err(bad("sin pistas")) } else { Ok(movie) }
    }

    pub fn video(&self) -> Option<&Track> {
        self.tracks.iter().find(|t| t.kind == Kind::Video)
    }

    /// Fotogramas clave del vídeo, en segundos: donde puede empezar un recorte.
    pub fn keys(&self) -> Vec<f64> {
        let Some(track) = self.video() else { return Vec::new() };
        let mut time = track.delay as i64 - track.start as i64;
        let mut keys = Vec::new();
        for sample in &track.samples {
            if sample.sync {
                let shown = time + i64::from(sample.shift);
                keys.push(shown.max(0) as f64 / f64::from(track.timescale));
            }
            time += i64::from(sample.duration);
        }
        keys
    }

    /// El último fotograma clave que no pasa de `time`.
    pub fn key_before(&self, time: f64) -> f64 {
        // Medio milisegundo de margen para los redondeos.
        let keys = self.keys();
        keys.iter().rev().find(|k| **k <= time + 0.0005).or(keys.first()).copied().unwrap_or(time)
    }

    pub fn seconds(&self) -> f64 {
        let main = self.video().map(Track::seconds);
        main.unwrap_or_else(|| self.tracks.iter().map(Track::seconds).fold(0.0, f64::max))
    }
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (head, tail) = self.0.split_at_checked(n).ok_or_else(|| bad("caja cortada"))?;
        self.0 = tail;
        Ok(head)
    }
    fn skip(mut self, n: usize) -> io::Result<Self> {
        self.take(n)?;
        Ok(self)
    }
    fn u32(&mut self) -> io::Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from(self.u32()?) << 32 | u64::from(self.u32()?))
    }
    /// 32 o 64 bits según la versión de la caja.
    fn word(&mut self, wide: bool) -> io::Result<u64> {
        if wide { self.u64() } else { self.u32().map(u64::from) }
    }
}

/// Cajas hijas; se detiene en la primera que no cuadre.
fn boxes(mut data: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let head = data.get(..8)?;
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let name = [head[4], head[5], head[6], head[7]];
        let body = data.get(8..size)?;
        data = &data[size..];
        Some((name, body))
    })
}

fn child<'a>(data: &'a [u8], name: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(data).find(|(n, _)| n == name).map(|(_, b)| b)
}

fn need<'a>(data: &'a [u8], name: &[u8; 4]) -> io::Result<&'a [u8]> {
    child(data, name).ok_or_else(|| bad(&String::from_utf8_lossy(name)))
}

fn trak(body: &[u8], movie_scale: u32, file: u64) -> io::Result<Option<(Track, Vec<u64>)>> {
    let mdia = need(body, b"mdia")?;
    let hdlr = need(mdia, b"hdlr")?;
    let kind = match hdlr.get(8..12) {
        Some(b"vide") => Kind::Video,
        Some(b"soun") => Kind::Audio,
        _ => return Ok(None),
    };
    let name = hdlr.get(24..).unwrap_or_default();
    let name = String::from_utf8_lossy(name).trim_matches('\0').to_owned();

    let mdhd = need(mdia, b"mdhd")?;
    let at = if mdhd.first() == Some(&1) { 20 } else { 12 };
    let timescale = Cursor(mdhd).skip(at)?.u32()?.max(1);

    let tkhd = need(body, b"tkhd")?;
    let mut tail = Cursor(tkhd).skip(tkhd.len().saturating_sub(8))?;
    let size = (tail.u32()? >> 16, tail.u32()? >> 16);

    let stbl = need(need(mdia, b"minf")?, b"stbl")?;
    let entry = need(stbl, b"stsd")?.get(8..).ok_or_else(|| bad("stsd"))?.to_vec();
    let (samples, offsets) = samples(stbl, file)?;

    let mut track =
        Track { kind, name, timescale, size, entry, samples, start: 0, delay: 0, length: None };
    if let Some(elst) = child(body, b"edts").and_then(|e| child(e, b"elst")) {
        edits(elst, movie_scale, &mut track)?;
    }
    Ok(Some((track, offsets)))
}

/// Se entiende la forma habitual: un hueco opcional y un tramo.
fn edits(elst: &[u8], movie_scale: u32, track: &mut Track) -> io::Result<()> {
    let wide = elst.first() == Some(&1);
    let mut c = Cursor(elst).skip(4)?;
    let to_track = |v: u64| {
        let v = u128::from(v) * u128::from(track.timescale) + u128::from(movie_scale) / 2;
        u64::try_from(v / u128::from(movie_scale)).unwrap_or(u64::MAX)
    };
    let mut delay = 0u64;
    for _ in 0..c.u32()? {
        let duration = to_track(c.word(wide)?);
        let media = c.word(wide)?;
        c.take(4)?;
        if media == if wide { u64::MAX } else { u64::from(u32::MAX) } {
            delay = delay.saturating_add(duration);
            continue;
        }
        track.start = media.min(track.media_duration());
        // Solo cuenta como recorte si de verdad quita algo del final; los
        // redondeos entre escalas dejan diferencias de una unidad.
        let rest = track.media_duration() - track.start;
        track.length = (duration > 0 && duration + 2 < rest).then_some(duration);
        break;
    }
    track.delay = delay.min(u64::from(u32::MAX));
    Ok(())
}

fn samples(stbl: &[u8], file: u64) -> io::Result<(Vec<Sample>, Vec<u64>)> {
    let mut sizes = Cursor(need(stbl, b"stsz")?).skip(4)?;
    let (fixed, count) = (sizes.u32()?, sizes.u32()? as usize);
    // Cada muestra ocupa 4 bytes de tabla, o al menos uno de archivo.
    let possible = if fixed == 0 { sizes.0.len() as u64 / 4 } else { file.min(1 << 22) };
    if count as u64 > possible {
        return Err(bad("demasiadas muestras"));
    }
    let mut samples = Vec::with_capacity(count);
    for _ in 0..count {
        let size = if fixed == 0 { sizes.u32()? } else { fixed };
        samples.push(Sample { size, duration: 0, shift: 0, sync: true });
    }

    let mut fill = |name: &[u8; 4], set: fn(&mut Sample, u32)| -> io::Result<bool> {
        let Some(table) = child(stbl, name) else { return Ok(false) };
        let mut c = Cursor(table).skip(4)?;
        let mut index = 0usize;
        for _ in 0..c.u32()? {
            let (run, value) = (c.u32()? as usize, c.u32()?);
            for sample in samples.iter_mut().skip(index).take(run) {
                set(sample, value);
            }
            index = index.saturating_add(run);
        }
        Ok(true)
    };
    if !fill(b"stts", |s, v| s.duration = v)? {
        return Err(bad("stts"));
    }
    fill(b"ctts", |s, v| s.shift = v as i32)?;

    if let Some(stss) = child(stbl, b"stss") {
        for s in &mut samples {
            s.sync = false;
        }
        let mut c = Cursor(stss).skip(4)?;
        for _ in 0..c.u32()? {
            let index = c.u32()? as usize;
            if let Some(s) = index.checked_sub(1).and_then(|i| samples.get_mut(i)) {
                s.sync = true;
            }
        }
    }

    let (table, wide) = match child(stbl, b"stco") {
        Some(t) => (t, false),
        None => (need(stbl, b"co64")?, true),
    };
    let mut chunks = Cursor(table).skip(4)?;
    let chunk_count = chunks.u32()?;
    let mut map = Cursor(need(stbl, b"stsc")?).skip(4)?;
    let mut entries = Vec::new();
    for _ in 0..map.u32()? {
        let (first, per) = (map.u32()?, map.u32()?);
        map.take(4)?;
        entries.push((first, per));
    }

    let mut offsets = Vec::with_capacity(count);
    let mut entry = 0;
    for chunk in 1..=chunk_count {
        let mut at = chunks.word(wide)?;
        while entries.get(entry + 1).is_some_and(|e| e.0 <= chunk) {
            entry += 1;
        }
        let per = entries.get(entry).map_or(0, |e| e.1);
        for _ in 0..per {
            let Some(sample) = samples.get(offsets.len()) else { break };
            let end = at.checked_add(u64::from(sample.size)).filter(|e| *e <= file);
            offsets.push(at);
            at = end.ok_or_else(|| bad("muestra fuera del archivo"))?;
        }
    }
    if offsets.len() != count {
        return Err(bad("tabla de posiciones"));
    }
    Ok((samples, offsets))
}

fn tags(udta: &[u8]) -> Tags {
    let mut tags = Tags::default();
    let ilst = child(udta, b"meta").and_then(|m| child(m.get(4..)?, b"ilst"));
    for (name, body) in boxes(ilst.unwrap_or_default()) {
        let Some(value) = child(body, b"data").and_then(|d| d.get(8..)) else { continue };
        let text = || String::from_utf8_lossy(value).into_owned();
        match &name {
            b"\xA9nam" => tags.title = text(),
            b"\xA9too" => tags.tool = text(),
            b"\xA9day" => tags.date = text(),
            b"----" if child(body, b"mean").and_then(|m| m.get(4..)) == Some(VENDOR.as_bytes()) => {
                match child(body, b"name").and_then(|n| n.get(4..)) {
                    Some(b"game") => tags.game = text(),
                    Some(b"game_id") => tags.game_id = text(),
                    Some(b"wave") => tags.wave = value.to_vec(),
                    Some(b"controls") => tags.controls = value == b"1",
                    _ => {}
                }
            }
            _ => {}
        }
    }
    tags
}
