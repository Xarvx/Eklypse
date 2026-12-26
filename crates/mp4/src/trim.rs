//! Recorte sin recodificar.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom};
use std::path::Path;

use crate::{Kind, Movie, Tags, Track, write};

/// Copia el tramo `[from, to]`, en segundos, a otro archivo. Devuelve dónde ha
/// quedado de verdad el inicio.
///
/// El vídeo solo se puede decodificar desde un fotograma clave, así que el
/// inicio retrocede hasta el más cercano. Se podría ocultar lo que sobra con una
/// lista de edición, pero Windows las interpreta mal y desincroniza el sonido.
pub fn trim(input: &Path, output: &Path, from: f64, to: f64) -> io::Result<f64> {
    let mut file = BufReader::with_capacity(1 << 20, File::open(input)?);
    let movie = Movie::read(&mut file)?;
    let from = movie.key_before(from.max(0.0));
    let to = to.min(movie.seconds());
    if to - from < 0.05 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "recorte vacío"));
    }

    let mut tracks = Vec::new();
    let mut offsets = Vec::new();
    for (track, positions) in movie.tracks.iter().zip(&movie.offsets) {
        if let Some((first, cut)) = cut(track, from, to) {
            offsets.push(positions[first..first + cut.samples.len()].to_vec());
            tracks.push(cut);
        }
    }
    let rate = f64::from(Tags::WAVE_RATE);
    let wave = &movie.tags.wave;
    let index = |t: f64, round: fn(f64) -> f64| (round(t * rate) as usize).min(wave.len());
    let tags = Tags {
        wave: wave[index(from, f64::floor)..index(to, f64::ceil)].to_vec(),
        ..movie.tags.clone()
    };

    // Se escribe en un temporal: si falla a medias, no queda un clip roto.
    let partial = output.with_extension("parcial");
    let result = (|| {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(&partial)?);
        let mut data = Vec::new();
        write(&mut out, &tracks, &tags, |out, t, i| {
            data.resize(tracks[t].samples[i].size as usize, 0);
            file.seek(SeekFrom::Start(offsets[t][i]))?;
            file.read_exact(&mut data)?;
            io::Write::write_all(out, &data)
        })?;
        drop(out);
        std::fs::rename(&partial, output)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&partial);
    }
    result.map(|()| from)
}

/// Primera muestra que hace falta y la pista resultante.
fn cut(track: &Track, from: f64, to: f64) -> Option<(usize, Track)> {
    let units = |t: f64| (t * f64::from(track.timescale)).round() as i64;
    let (from, to) = (units(from), units(to));
    // Posición de la primera muestra en el archivo original.
    let mut time = track.delay as i64 - track.start as i64;
    let mut first: Option<(usize, i64)> = None;
    let mut last = 0;
    for (i, sample) in track.samples.iter().enumerate() {
        let usable = track.kind == Kind::Audio || sample.sync;
        if first.is_none() && usable && time + i64::from(sample.shift) >= from {
            first = Some((i, time));
        }
        if time < to {
            last = i + 1;
        }
        time += i64::from(sample.duration);
    }
    let (first, base) = first?;
    if last <= first {
        return None;
    }
    let mut out = track.clone();
    out.samples = track.samples[first..last].to_vec();
    out.start = 0;
    out.delay = (base - from).max(0) as u64;
    out.length = None;
    Some((first, out))
}
