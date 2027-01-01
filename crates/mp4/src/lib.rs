//! MP4 sin recodificar: lo justo para guardar, leer y recortar clips.
//!
//! Hecho a medida en lugar de usar una librería general porque Eklypse necesita
//! tres cosas concretas: escribir desde el búfer sin copiar los paquetes, poner
//! el índice delante para que el clip se pueda ver mientras se sube, y recortar
//! en cualquier punto con listas de edición. No depende de nada.

#![forbid(unsafe_code)]

pub mod codec;
mod read;
mod trim;
mod write;

pub use read::Movie;
pub use trim::{Cut, trim};
pub use write::{Progressive, write};

/// Escala de tiempo de la película; la de cada pista va aparte.
pub(crate) const MOVIE_SCALE: u32 = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Video,
    Audio,
}

/// Un fotograma o un bloque de audio ya codificado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    pub size: u32,
    /// En unidades de la escala de la pista.
    pub duration: u32,
    /// Diferencia entre el momento de mostrar y el de decodificar.
    pub shift: i32,
    /// Se puede empezar a decodificar aquí.
    pub sync: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track {
    pub kind: Kind,
    pub name: String,
    pub timescale: u32,
    /// Ancho y alto; cero en audio.
    pub size: (u32, u32),
    /// Caja con la configuración del códec, tal cual (ver [`codec`]).
    pub entry: Vec<u8>,
    pub samples: Vec<Sample>,
    /// Lo que hay antes de este punto se decodifica pero no se muestra.
    pub start: u64,
    /// Retraso con el que entra la pista, en la misma escala.
    pub delay: u64,
    /// Lo que se muestra a partir de `start`; `None` es hasta el final.
    pub length: Option<u64>,
}

impl Track {
    pub fn media_duration(&self) -> u64 {
        self.samples.iter().map(|s| u64::from(s.duration)).sum()
    }

    /// Duración visible, en la escala de la pista.
    pub fn shown(&self) -> u64 {
        let rest = self.media_duration().saturating_sub(self.start);
        self.length.map_or(rest, |l| l.min(rest))
    }

    pub fn seconds(&self) -> f64 {
        (self.shown() + self.delay) as f64 / f64::from(self.timescale.max(1))
    }
}

/// Datos propios que viajan dentro del archivo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tags {
    pub title: String,
    pub tool: String,
    /// ISO 8601.
    pub date: String,
    pub game: String,
    pub game_id: String,
    /// Volumen a lo largo del clip, [`Tags::WAVE_RATE`] valores por segundo.
    pub wave: Vec<u8>,
    /// Lleva dibujados los controles, y hay otro clip igual sin ellos.
    pub controls: bool,
}

impl Tags {
    pub const WAVE_RATE: u32 = 4;
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io::Cursor;

    use super::*;

    fn sample(size: u32, duration: u32, sync: bool) -> Sample {
        Sample { size, duration, shift: 0, sync }
    }

    /// 4 s de vídeo a 60 fps con un fotograma clave por segundo, más audio.
    fn clip() -> (Vec<Track>, Tags) {
        let video = Track {
            kind: Kind::Video,
            name: "Juego".into(),
            timescale: 60_000,
            size: (1920, 1080),
            entry: codec::avc1(1920, 1080, &[0x67, 100, 0, 42, 1, 2], &[0x68, 3, 4]),
            samples: (0..240).map(|i| sample(20 + i % 7, 1000, i % 60 == 0)).collect(),
            start: 0,
            delay: 0,
            length: None,
        };
        let audio = Track {
            kind: Kind::Audio,
            name: "Sonido".into(),
            timescale: 48_000,
            size: (0, 0),
            entry: codec::mp4a(48_000, 2, 160_000, &[0x11, 0x90]),
            samples: (0..188).map(|i| sample(10 + i % 5, 1024, true)).collect(),
            start: 1024,
            delay: 0,
            length: None,
        };
        let tags = Tags {
            title: "Portal 2".into(),
            tool: "Eklypse".into(),
            date: "2026-12-26T12:00:00".into(),
            game: "Pokémon™ 原神".into(),
            game_id: "steam-620".into(),
            wave: (0..16).collect(),
            controls: true,
        };
        (vec![video, audio], tags)
    }

    /// Cada muestra lleva su pista y su número, para saber si se mezclan.
    fn payload(track: usize, index: usize, size: u32) -> Vec<u8> {
        let mut data = vec![track as u8; size as usize];
        data[..4].copy_from_slice(&(index as u32).to_be_bytes());
        data
    }

    fn build() -> Vec<u8> {
        let (tracks, tags) = clip();
        let mut out = Vec::new();
        write(&mut out, &tracks, &tags, |out, t, i| {
            out.extend_from_slice(&payload(t, i, tracks[t].samples[i].size));
            Ok(())
        })
        .unwrap();
        out
    }

    fn check_payloads<const N: usize>(movie: &Movie, file: &[u8], first: [usize; N]) {
        for (t, track) in movie.tracks.iter().enumerate() {
            for (i, s) in track.samples.iter().enumerate() {
                let at = movie.offsets[t][i] as usize;
                let expected = payload(t, first[t] + i, s.size);
                assert_eq!(&file[at..at + s.size as usize], expected, "pista {t}, muestra {i}");
            }
        }
    }

    #[test]
    fn lo_escrito_se_lee_igual() {
        let (tracks, tags) = clip();
        let file = build();
        let movie = Movie::read(&mut Cursor::new(&file)).unwrap();
        assert_eq!(movie.tracks, tracks);
        assert_eq!(movie.tags, tags);
        assert!((movie.seconds() - 4.0).abs() < 0.02, "{}", movie.seconds());
        check_payloads(&movie, &file, [0, 0]);
    }

    #[test]
    fn la_primera_pista_de_sonido_se_repite_al_final() {
        let (mut tracks, tags) = clip();
        for name in ["Micrófono", "Llamadas"] {
            tracks.push(Track { name: name.into(), ..tracks[1].clone() });
        }
        let mut file = Vec::new();
        write(&mut file, &tracks, &tags, |out, t, i| {
            out.extend_from_slice(&payload(t, i, tracks[t].samples[i].size));
            Ok(())
        })
        .unwrap();
        // En el archivo hay una más, con los mismos datos; al leerlo no se ve.
        assert_eq!(file.windows(4).filter(|w| *w == b"trak").count(), 5);
        let sizes = tracks.iter().flat_map(|t| &t.samples).map(|s| s.size as usize);
        assert!(file.len() - sizes.sum::<usize>() < 16_000);
        let movie = Movie::read(&mut Cursor::new(&file)).unwrap();
        assert_eq!(movie.tracks, tracks);
        check_payloads(&movie, &file, [0; 4]);
    }

    #[test]
    fn el_indice_va_delante_de_los_datos() {
        let file = build();
        let find = |name: &[u8]| file.windows(4).position(|w| w == name).unwrap();
        assert!(find(b"moov") < find(b"mdat"));
    }

    #[test]
    fn la_escritura_progresiva_da_el_mismo_contenido() {
        let (tracks, tags) = clip();
        let mut out = Progressive::new(Cursor::new(Vec::new()), tracks.clone()).unwrap();
        for second in 0..4usize {
            for (t, rate) in [(0usize, 60usize), (1, 47)] {
                let samples = tracks[t].samples.iter().copied().enumerate();
                for (i, s) in samples.skip(second * rate).take(rate) {
                    out.push(t, s, &[&payload(t, i, s.size)]).unwrap();
                }
            }
        }
        let file = out.finish(&tags).unwrap().into_inner();
        let movie = Movie::read(&mut Cursor::new(&file)).unwrap();
        assert_eq!(movie.tracks[0], tracks[0]);
        assert_eq!(movie.tracks[1].samples.len(), 188);
        assert_eq!(movie.tags, tags);
        check_payloads(&movie, &file, [0, 0]);
    }

    #[test]
    fn recorta_desde_el_fotograma_clave_anterior() {
        let dir = std::env::temp_dir();
        let id = std::process::id();
        let (from, to) =
            (dir.join(format!("ek-in-{id}.mp4")), dir.join(format!("ek-out-{id}.mp4")));
        fs::write(&from, build()).unwrap();
        assert_eq!(trim(&from, &to, 1.5, 3.25).unwrap(), 1.0);
        let file = fs::read(&to).unwrap();
        let movie = Movie::read(&mut Cursor::new(&file)).unwrap();
        let _ = (fs::remove_file(from), fs::remove_file(to));

        let (video, audio) = (&movie.tracks[0], &movie.tracks[1]);
        assert!(video.samples[0].sync);
        assert!((video.seconds() - 2.25).abs() < 0.001, "{}", video.seconds());
        // 1024 muestras de arranque del códec + 1 s = muestra 49 024, que cae
        // dentro del bloque 47: el primero entero es el 48.
        check_payloads(&movie, &file, [60, 48]);
        assert_eq!((video.start, video.delay, audio.start), (0, 0, 0));
        assert_eq!(audio.delay, 48 * 1024 - 49_024);
        assert!((audio.seconds() - 2.25).abs() < 0.03, "{}", audio.seconds());
        assert_eq!(movie.tags.wave, [4, 5, 6, 7, 8, 9, 10, 11, 12]);
    }

    #[test]
    fn el_sonido_se_puede_cambiar_sin_tocar_el_video() {
        let dir = std::env::temp_dir();
        let id = std::process::id();
        let (from, to) =
            (dir.join(format!("ek-son-{id}.mp4")), dir.join(format!("ek-son2-{id}.mp4")));
        fs::write(&from, build()).unwrap();
        let mut cut = Cut::open(&from, 0.0, 99.0).unwrap();
        assert_eq!(codec::own_sound(&cut.tracks[1].entry), Some(160_000));
        assert_eq!(codec::own_sound(&cut.tracks[0].entry), None);
        let fresh: Vec<Vec<u8>> =
            (0..cut.tracks[1].samples.len()).map(|i| vec![9; i + 1]).collect();
        cut.replace(1, fresh.clone());
        cut.save(&to).unwrap();
        let mut back = Cut::open(&to, 0.0, 99.0).unwrap();
        assert_eq!(back.tracks[0], clip().0[0]);
        let mut data = Vec::new();
        for (i, packet) in fresh.iter().enumerate() {
            back.read(1, i, &mut data).unwrap();
            assert_eq!(data, *packet);
        }
        drop((cut, back));
        let _ = (fs::remove_file(from), fs::remove_file(to));
    }

    /// Un archivo cortado o manipulado da error; nunca un pánico ni un consumo
    /// desbocado de memoria.
    #[test]
    fn los_archivos_danados_no_rompen_nada() {
        let file = build();
        let moov = file.windows(4).position(|w| w == b"mdat").unwrap();
        for cut in (0..moov).step_by(13) {
            assert!(Movie::read(&mut Cursor::new(&file[..cut])).is_err());
        }
        for at in 0..moov {
            for value in [0x00, 0x7F, 0xFF] {
                let mut bad = file.clone();
                bad[at] = value;
                let _ = Movie::read(&mut Cursor::new(&bad));
            }
        }
    }
}
