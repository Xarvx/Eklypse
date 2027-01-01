//! La mezcla: cada sonido en su instante, todos juntos y sin pasarse.

use std::collections::VecDeque;

use eklypse_core::i18n::T;
use eklypse_core::profile::{Audio, Voice};

use crate::save::AUDIO_RATE;

pub const CHANNELS: usize = 2;
pub type Stereo = [f32; CHANNELS];

/// Desfase por debajo del cual dos paquetes se consideran seguidos. Menor que un
/// paquete (10 ms) para que la pérdida de uno se note y se rellene en su sitio.
const JITTER: i64 = AUDIO_RATE as i64 / 125;
/// Desfase medio a partir del cual se corrige: 1 ms.
const DRIFT: f32 = AUDIO_RATE as f32 / 1000.0;

/// Lo que ha llegado de una fuente y falta por mezclar, colocado en la línea de
/// tiempo.
#[derive(Debug, Default)]
pub struct Queue {
    pending: VecDeque<Stereo>,
    /// Muestra de la línea de tiempo que corresponde a la primera.
    start: i64,
    drift: f32,
}

impl Queue {
    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Coloca un paquete en su sitio: rellena los huecos y descarta solapes.
    pub fn put(&mut self, index: i64, data: &[Stereo]) {
        let end = self.start + self.pending.len() as i64;
        let gap = index - end;
        if gap.abs() <= JITTER && !self.pending.is_empty() {
            return self.join(gap as f32, data);
        }
        self.drift = 0.0;
        if gap < 0 {
            self.pending.extend(data.iter().skip(-gap as usize));
            return;
        }
        // Nunca más de 2 s de silencio de golpe: sería un salto de reloj.
        if self.pending.is_empty() || gap > 2 * i64::from(AUDIO_RATE) {
            self.pending.clear();
            self.start = index;
        } else {
            self.pending.extend(std::iter::repeat_n([0.0; CHANNELS], gap as usize));
        }
        self.pending.extend(data);
    }

    /// Añade un paquete seguido. El reloj de la tarjeta de sonido y el del equipo
    /// no van exactamente iguales: la diferencia se reparte estirando de vez en
    /// cuando un paquete en una muestra, que no se oye. Si se dejara crecer,
    /// acabaría en un corte cada pocos minutos.
    fn join(&mut self, gap: f32, data: &[Stereo]) {
        self.drift += (gap - self.drift) * 0.02;
        let count = data.len();
        if self.drift.abs() < DRIFT || count < 64 {
            self.pending.extend(data);
            return;
        }
        let target = if self.drift > 0.0 { count + 1 } else { count - 1 };
        self.drift -= self.drift.signum();
        let step = count as f32 / target as f32;
        self.pending.extend((0..target).map(|i| {
            let at = i as f32 * step;
            let (first, t) = (at as usize, at.fract());
            let (a, b) = (data[first.min(count - 1)], data[(first + 1).min(count - 1)]);
            [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
        }));
    }

    /// Si hay sonido para todo ese tramo.
    pub fn covers(&self, from: i64, len: i64) -> bool {
        self.start <= from && from + len <= self.start + self.pending.len() as i64
    }

    /// Saca lo que suena desde la muestra `from`. Dice si había algo; si no,
    /// `out` se queda como estaba.
    pub fn take(&mut self, from: i64, out: &mut [Stereo]) -> bool {
        let old = (from - self.start).clamp(0, self.pending.len() as i64);
        self.pending.drain(..old as usize);
        self.start += old;
        let skip = (self.start - from).max(0) as usize;
        let count = self.pending.len().min(out.len().saturating_sub(skip));
        if count == 0 {
            return false;
        }
        out.fill([0.0; CHANNELS]);
        for (slot, sound) in out[skip..].iter_mut().zip(self.pending.drain(..count)) {
            *slot = sound;
        }
        self.start += count as i64;
        true
    }
}

pub fn add(out: &mut [Stereo], sound: &[Stereo], volume: f32) {
    for (o, s) in out.as_flattened_mut().iter_mut().zip(sound.as_flattened()) {
        *o += s * volume;
    }
}

/// Como `add`, con un volumen que cambia poco a poco a lo largo del bloque.
pub fn fade(out: &mut [Stereo], sound: &[Stereo], from: f32, to: f32) {
    if from == to {
        return add(out, sound, to);
    }
    let step = (to - from) / out.len() as f32;
    let mut volume = from;
    for (o, s) in out.iter_mut().zip(sound) {
        volume += step;
        o.iter_mut().zip(s).for_each(|(o, s)| *o += s * volume);
    }
}

const CHUNK: usize = 32;

/// Baja el volumen un instante cuando la suma no cabe, en lugar de recortar la
/// onda, que suena a roto. Va un trozo por detrás (0,7 ms) para poder bajar antes
/// de que llegue el golpe.
#[derive(Debug)]
pub struct Limiter {
    held: [Stereo; CHUNK],
    /// Volumen que admite el trozo retenido.
    room: f32,
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self { held: [[0.0; CHANNELS]; CHUNK], room: 1.0, gain: 1.0 }
    }
}

impl Limiter {
    const CEILING: f32 = 0.98;
    /// Lo que se recupera por trozo: de cero a todo en unos 200 ms.
    const RELEASE: f32 = 1.0 / 300.0;

    pub fn run(&mut self, block: &mut [Stereo]) {
        for chunk in block.as_chunks_mut::<CHUNK>().0 {
            let peak = chunk.as_flattened().iter().fold(0.0f32, |p, s| p.max(s.abs()));
            let room = if peak > Self::CEILING { Self::CEILING / peak } else { 1.0 };
            let to = room.min(self.room).min(self.gain + Self::RELEASE);
            let step = (to - self.gain) / CHUNK as f32;
            for (i, (slot, held)) in chunk.iter_mut().zip(&mut self.held).enumerate() {
                std::mem::swap(slot, held);
                let gain = self.gain + step * (i + 1) as f32;
                slot.iter_mut().for_each(|s| *s *= gain);
            }
            (self.gain, self.room) = (to, room);
        }
    }
}

/// Volumen percibido por cuartos de segundo, de 0 a 255.
#[derive(Debug, Default)]
pub struct Loudness {
    energy: f64,
    count: u32,
}

impl Loudness {
    const QUARTER: u32 = AUDIO_RATE / eklypse_mp4::Tags::WAVE_RATE;

    /// Suma un bloque que empieza en la muestra `at`. Si completa un cuarto de
    /// segundo, dice dónde empezaba y cómo de fuerte sonó.
    pub fn add(&mut self, at: i64, block: &[Stereo]) -> Option<(i64, u8)> {
        let energy =
            |part: &[Stereo]| -> f64 { part.as_flattened().iter().map(|s| f64::from(s * s)).sum() };
        let left = (Self::QUARTER - self.count) as usize;
        let (now, later) = block.split_at(left.min(block.len()));
        self.energy += energy(now);
        self.count += now.len() as u32;
        if self.count < Self::QUARTER {
            return None;
        }
        let rms = (self.energy / f64::from(self.count) / CHANNELS as f64).sqrt();
        // Lo que sobra ya cuenta para el siguiente.
        *self = Self { energy: energy(later), count: later.len() as u32 };
        let start = at + now.len() as i64 - i64::from(Self::QUARTER);
        // De −48 dB (casi silencio) a −8 dB (una explosión).
        let level = ((20.0 * rms.max(1e-6).log10() + 48.0) / 40.0).clamp(0.0, 1.0);
        Some((start.max(0), (level * 255.0) as u8))
    }
}

/// Cómo se reparte el sonido en el archivo. No cambia mientras dura una captura.
#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// Lo que tiene pista propia. Vacío si va todo en una.
    own: Vec<Voice>,
    pub tracks: usize,
    pub kbps: u32,
}

impl Layout {
    pub fn new(audio: &Audio) -> Self {
        let tracks = audio.tracks();
        let own = if tracks > 1 { audio.voices() } else { Vec::new() };
        Self { own, tracks, kbps: audio.kbps }
    }

    /// Si lo que se quiere oír ahora cabe en este reparto, y por tanto se puede
    /// cambiar sin perder lo grabado. Las pistas que sobren quedan en silencio.
    pub fn fits(&self, audio: &Audio) -> bool {
        let new = Self::new(audio);
        let join = self.tracks > 1 && !audio.separate;
        !join
            && new.kbps == self.kbps
            && new.tracks <= self.tracks
            && new.own.iter().all(|voice| self.own.contains(voice))
    }

    /// Pista propia de algo que se oye, además de la primera.
    pub fn track_of(&self, voice: &Voice) -> Option<usize> {
        let place = self.own.iter().position(|v| v == voice)?;
        Some((place + 1).min(Audio::MAX_TRACKS - 1))
    }

    /// Nombre y caudal de cada pista.
    pub fn describe(&self, audio: &Audio) -> Vec<(String, u32)> {
        // Si no se oye nada más por su cuenta, los demás son el equipo entero.
        let alone = !audio.game && audio.apps_on().next().is_none();
        let name = |voice: &Voice| match voice {
            Voice::Game => T::TrackGame.s().to_owned(),
            Voice::Mic => T::TrackMic.s().to_owned(),
            Voice::App(exe) => {
                audio.apps.iter().find(|a| a.exe == *exe).map_or(exe, |a| &a.name).clone()
            }
            Voice::Others if alone => T::TrackSystem.s().to_owned(),
            Voice::Others => T::TrackOthers.s().to_owned(),
        };
        let mut names: Vec<String> = match (self.tracks, audio.voices().as_slice()) {
            (0, _) => Vec::new(),
            (1, [only]) => vec![name(only)],
            _ => std::iter::once(T::TrackMix.s().into()).chain(self.own.iter().map(name)).collect(),
        };
        if names.len() > self.tracks {
            names.truncate(self.tracks - 1);
            names.push(T::TrackOthers.s().into());
        }
        names.into_iter().map(|n| (n, self.kbps)).collect()
    }
}

#[cfg(test)]
mod tests {
    use eklypse_core::profile::AppSound;

    use super::*;

    fn taken(q: &mut Queue, from: i64, n: usize) -> Vec<f32> {
        let mut out = vec![[0.0; CHANNELS]; n];
        q.take(from, &mut out);
        out.iter().map(|f| f[0]).collect()
    }

    #[test]
    fn los_huecos_se_rellenan_con_silencio() {
        let mut q = Queue::default();
        q.put(100, &[[0.5; 2]; 10]);
        q.put(100 + 10 + 3000, &[[0.25; 2]; 10]);
        let out = taken(&mut q, 90, 3040);
        assert_eq!(out[..10], [0.0; 10]);
        assert_eq!(out[10..20], [0.5; 10]);
        assert_eq!(out[20..3020], [0.0; 3000]);
        assert_eq!(out[3020..3030], [0.25; 10]);
        assert_eq!(out[3030..], [0.0; 10]);
        assert!(!q.take(3130, &mut [[0.0; 2]; 8]), "ya no queda nada");
    }

    #[test]
    fn lo_que_llega_tarde_se_descarta() {
        let mut q = Queue::default();
        q.put(0, &[[0.5; 2]; 2000]);
        q.put(1000, &[[0.9; 2]; 1500]);
        let out = taken(&mut q, 0, 3000);
        assert_eq!(out[..2000], [0.5; 2000]);
        assert_eq!(out[2000..2500], [0.9; 500]);
        assert_eq!(out[2500..], [0.0; 500]);
    }

    #[test]
    fn el_temblor_de_reloj_no_corta_el_sonido() {
        let mut q = Queue::default();
        for (i, jitter) in [0i64, 30, -40, 120, -5].into_iter().enumerate() {
            q.put(i as i64 * 480 + jitter, &[[1.0; 2]; 480]);
        }
        assert_eq!(taken(&mut q, 0, 2400), vec![1.0; 2400]);
    }

    #[test]
    fn un_reloj_que_se_adelanta_no_acaba_en_un_corte() {
        // Un minuto de un tono con la tarjeta a 48 010 Hz o a 47 990 Hz.
        for ppm in [200.0, -200.0] {
            let mut q = Queue::default();
            let (mut from, mut last, mut worst) = (0i64, None::<f32>, 0f32);
            for i in 0..6000i64 {
                let at = (i * 480) as f64 * (1.0 + ppm * 1e-6);
                let data: Vec<Stereo> =
                    (0..480).map(|n| [((i * 480 + n) as f64 * 0.02).sin() as f32; 2]).collect();
                q.put(at as i64, &data);
                if i > 20 {
                    for s in taken(&mut q, from, 480) {
                        worst = worst.max(last.map_or(0.0, |l| (s - l).abs()));
                        last = Some(s);
                    }
                    from += 480;
                }
            }
            // Un seno así nunca salta más de 0,02 de una muestra a otra.
            assert!(worst < 0.025, "{ppm}: {worst}");
        }
    }

    #[test]
    fn cada_fuente_suma_con_su_volumen() {
        let mut out = [[0.0; CHANNELS]; 8];
        add(&mut out, &[[0.2; 2]; 8], 1.0);
        add(&mut out[4..], &[[0.4; 2]; 4], 0.5);
        assert!((out[0][0] - 0.2).abs() < 1e-6);
        assert!((out[6][1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn la_suma_nunca_se_pasa_ni_se_recorta() {
        let mut limiter = Limiter::default();
        let mut out = Vec::new();
        for block in 0..40 {
            // Flojo, cuatro bloques muy por encima y otra vez flojo.
            let loud = if (10..14).contains(&block) { 2.4 } else { 0.5 };
            let mut data: Vec<Stereo> =
                (0..1024).map(|n| [((block * 1024 + n) as f32 * 0.05).sin() * loud; 2]).collect();
            limiter.run(&mut data);
            out.extend(data.iter().map(|s| s[0]));
        }
        let peak = out.iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!(peak <= Limiter::CEILING + 1e-4, "{peak}");
        // Lo que cabe pasa intacto, 32 muestras más tarde.
        for (n, s) in out[CHUNK..10 * 1024 - CHUNK].iter().enumerate() {
            assert!((s - (n as f32 * 0.05).sin() * 0.5).abs() < 1e-5, "{n}");
        }
        // Recortar dejaría mesetas; así la onda sigue siendo un seno.
        let flat = out[11 * 1024..13 * 1024].windows(3).filter(|w| w[0] == w[1] && w[1] == w[2]);
        assert_eq!(flat.count(), 0);
        let end = out[39 * 1024..].iter().fold(0.0f32, |p, s| p.max(s.abs()));
        assert!((end - 0.5).abs() < 0.01, "recupera el volumen: {end}");
    }

    #[test]
    fn el_medidor_distingue_silencio_y_ruido() {
        let quarter = Loudness::QUARTER as usize;
        let level = |v: f32| Loudness::default().add(0, &vec![[v; 2]; quarter]).unwrap().1;
        assert_eq!(level(0.0), 0);
        assert!(level(0.05) > 60 && level(0.05) < 180);
        assert_eq!(level(0.9), 255);
    }

    #[test]
    fn el_medidor_no_se_salta_ningun_cuarto_de_segundo() {
        let mut meter = Loudness::default();
        let marks: Vec<i64> = (0..470)
            .filter_map(|i| meter.add(i * 1024, &[[0.1; 2]; 1024]))
            .map(|(at, _)| at)
            .collect();
        assert_eq!(marks, (0..40).map(|i| i * 12_000).collect::<Vec<_>>());
    }

    #[test]
    fn reparto_en_pistas() {
        let mut audio = Audio {
            others: false,
            apps: vec![AppSound::new("llamadas.exe", "Llamadas")],
            ..Audio::default()
        };
        let names = |l: &Layout, a: &Audio| -> Vec<String> {
            l.describe(a).into_iter().map(|t| t.0).collect()
        };
        let joined = Layout::new(&audio);
        assert_eq!(names(&joined, &audio), ["Mezcla"]);
        assert_eq!(joined.track_of(&Voice::Mic), None);
        // Con todo en una pista, quitar o poner cosas no obliga a empezar de cero.
        audio.mic = false;
        audio.apps[0].on = false;
        assert!(joined.fits(&audio));
        assert_eq!(names(&joined, &audio), ["Juego"]);
        audio.game = false;
        assert!(joined.fits(&audio), "todo apagado: queda en silencio");
        assert!(!Layout::new(&audio).fits(&Audio::default()), "de nada a algo sí obliga");

        audio = Audio { separate: true, game: true, mic: true, ..audio };
        let split = Layout::new(&audio);
        assert_eq!(names(&split, &audio), ["Mezcla", "Juego", "Micrófono"]);
        assert_eq!(split.track_of(&Voice::Mic), Some(2));
        audio.mic = false;
        assert!(split.fits(&audio), "su pista se queda en silencio");
        audio.apps[0].on = true;
        assert!(!split.fits(&audio), "no hay pista para el programa nuevo");
        assert!(!split.fits(&Audio { separate: false, ..audio.clone() }));
        assert!(!split.fits(&Audio { kbps: 96, ..audio.clone() }));
        (audio.mic, audio.others) = (true, true);
        assert_eq!(
            names(&Layout::new(&audio), &audio),
            ["Mezcla", "Juego", "Micrófono", "Llamadas", "Otros programas"]
        );
        audio = Audio { game: false, others: true, separate: true, ..Audio::default() };
        assert_eq!(names(&Layout::new(&audio), &audio), ["Mezcla", "Micrófono", "Equipo"]);
    }

    #[test]
    fn si_no_caben_las_ultimas_comparten_pista() {
        let apps = (0..8).map(|i| AppSound::new(&format!("{i}.exe"), &format!("P{i}"))).collect();
        let audio = Audio { separate: true, apps, ..Audio::default() };
        let layout = Layout::new(&audio);
        let names: Vec<String> = layout.describe(&audio).into_iter().map(|t| t.0).collect();
        assert_eq!(names, ["Mezcla", "Juego", "Micrófono", "P0", "P1", "P2", "Otros programas"]);
        assert_eq!(layout.track_of(&Voice::App("2.exe".into())), Some(5));
        for shared in ["3.exe", "7.exe"] {
            assert_eq!(layout.track_of(&Voice::App(shared.into())), Some(6));
        }
    }
}
