//! Recorte sin recodificar.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek};
use std::path::Path;

use crate::{Kind, Movie, Sample, Tags, Track, write};

/// Copia el tramo `[from, to]`, en segundos, a otro archivo. Devuelve dónde ha
/// quedado de verdad el inicio.
pub fn trim(input: &Path, output: &Path, from: f64, to: f64) -> io::Result<f64> {
    let mut cut = Cut::open(input, from, to)?;
    cut.save(output)?;
    Ok(cut.from)
}

/// De dónde salen los datos de una pista.
enum Data {
    /// Del clip original, en estas posiciones.
    File(Vec<u64>),
    /// Hechos de nuevo.
    Fresh(Vec<Vec<u8>>),
}

/// Un tramo de un clip, todavía sin guardar. Se puede cambiar el sonido antes de hacerlo.
pub struct Cut {
    file: BufReader<File>,
    pub tracks: Vec<Track>,
    data: Vec<Data>,
    pub tags: Tags,
    /// Dónde empieza de verdad, en segundos.
    ///
    /// El vídeo solo se puede decodificar desde un fotograma clave, así que el
    /// inicio retrocede hasta el más cercano. Se podría ocultar lo que sobra con una
    /// lista de edición, pero Windows las interpreta mal y desincroniza el sonido.
    pub from: f64,
}

impl Cut {
    pub fn open(input: &Path, from: f64, to: f64) -> io::Result<Self> {
        let mut file = BufReader::with_capacity(1 << 20, File::open(input)?);
        let movie = Movie::read(&mut file)?;
        let from = movie.key_before(from.max(0.0));
        let to = to.min(movie.seconds());
        if to - from < 0.05 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "recorte vacío"));
        }

        let mut tracks = Vec::new();
        let mut data = Vec::new();
        for (track, positions) in movie.tracks.iter().zip(&movie.offsets) {
            if let Some((first, cut)) = cut(track, from, to) {
                data.push(Data::File(positions[first..first + cut.samples.len()].to_vec()));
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
        Ok(Self { file, tracks, data, tags, from })
    }

    /// Deja en `out` una muestra de una pista.
    pub fn read(&mut self, track: usize, index: usize, out: &mut Vec<u8>) -> io::Result<()> {
        out.clear();
        match &self.data[track] {
            Data::File(offsets) => {
                out.resize(self.tracks[track].samples[index].size as usize, 0);
                // Sin tirar lo ya leído si la siguiente está al lado.
                let here = self.file.stream_position()?;
                self.file.seek_relative(offsets[index] as i64 - here as i64)?;
                self.file.read_exact(out)
            }
            Data::Fresh(packets) => {
                out.extend_from_slice(&packets[index]);
                Ok(())
            }
        }
    }

    /// Cambia los datos de una pista de sonido por otros que duran lo mismo.
    pub fn replace(&mut self, track: usize, packets: Vec<Vec<u8>>) {
        let samples = &mut self.tracks[track].samples;
        let duration = samples.first().map_or(0, |s| s.duration);
        let sample = |p: &Vec<u8>| Sample { size: p.len() as u32, duration, shift: 0, sync: true };
        *samples = packets.iter().map(sample).collect();
        self.data[track] = Data::Fresh(packets);
    }

    /// Quita una pista.
    pub fn remove(&mut self, track: usize) {
        self.tracks.remove(track);
        self.data.remove(track);
    }

    pub fn save(&mut self, output: &Path) -> io::Result<()> {
        // Se escribe en un temporal: si falla a medias, no queda un clip roto.
        let partial = output.with_extension("parcial");
        let result = (|| {
            let mut out = BufWriter::with_capacity(1 << 20, File::create(&partial)?);
            let mut data = Vec::new();
            let (tracks, tags) = (self.tracks.clone(), self.tags.clone());
            write(&mut out, &tracks, &tags, |out, t, i| {
                self.read(t, i, &mut data)?;
                io::Write::write_all(out, &data)
            })?;
            // Al soltarlo se perdería un fallo, y con el disco lleno hay que saberlo.
            io::Write::flush(&mut out)?;
            drop(out);
            std::fs::rename(&partial, output)
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&partial);
        }
        result
    }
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
