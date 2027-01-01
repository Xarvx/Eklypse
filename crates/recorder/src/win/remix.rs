//! Cambiar el volumen de un clip ya guardado, entero o por pistas.
//!
//! El vídeo se copia tal cual. Solo se vuelve a comprimir el sonido que cambia, y para
//! oír cómo quedará antes de guardarlo se hace la misma mezcla al vuelo.

use std::collections::VecDeque;
use std::io;
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Instant;

use anyhow::{Context as _, Result};
use eklypse_core::clip::Levels;
use eklypse_mp4::{Cut, Kind, Track, codec};
use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::GUID;

use super::aac::Aac;
use super::stream::time_of;
use super::{Owned, Runtime};
use crate::mix::{CHANNELS, Limiter, Stereo, add};
use crate::save::{AUDIO_FRAME, AUDIO_RATE};

const BLOCK: usize = AUDIO_FRAME as usize;

/// Nombres de lo que tiene pista propia en un clip. `None` si no se le puede cambiar el
/// sonido, porque no lo tiene o porque no lo grabó Eklypse.
pub fn voices(tracks: &[Track], tool: &str) -> Option<Vec<String>> {
    let sound: Vec<&Track> = tracks.iter().filter(|t| t.kind == Kind::Audio).collect();
    let ours = |t: &&Track| t.timescale == AUDIO_RATE && codec::own_sound(&t.entry).is_some();
    if sound.is_empty() || !tool.starts_with("Eklypse") || !sound.iter().all(ours) {
        return None;
    }
    // La primera es la mezcla de las demás.
    Some(sound.iter().skip(1).map(|t| t.name.clone()).collect())
}

/// Descodificador AAC de Windows.
struct Decoder {
    transform: IMFTransform,
}

impl Decoder {
    fn new() -> Result<Self> {
        // SAFETY: configuración estándar de un descodificador síncrono.
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CMSAACDecMFT, None, CLSCTX_INPROC_SERVER)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
            input.SetUINT32(&MF_MT_AAC_PAYLOAD_TYPE, 0)?;
            // El resto de HEAACWAVEINFO y la configuración: AAC-LC, 48 kHz, estéreo.
            let mut about = [0u8; 14];
            about[2] = 0xFE;
            about[12..].copy_from_slice(&[0x11, 0x90]);
            input.SetBlob(&MF_MT_USER_DATA, &about)?;
            transform.SetInputType(0, &input, 0).context("entrada AAC")?;
            let output = (0..)
                .map_while(|i| transform.GetOutputAvailableType(0, i).ok())
                .find(|kind| kind.GetGUID(&MF_MT_SUBTYPE).is_ok_and(|k| k == MFAudioFormat_Float))
                .context("el descodificador no da muestras en coma flotante")?;
            transform.SetOutputType(0, &output, 0).context("salida AAC")?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { transform })
        }
    }

    /// Olvida lo anterior, para seguir desde otro sitio.
    fn reset(&self) -> Result<()> {
        // SAFETY: mensaje sin datos.
        unsafe { self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0)? };
        Ok(())
    }

    fn decode(&self, packet: &[u8], time: i64, mut sink: impl FnMut(&[Stereo])) -> Result<()> {
        // SAFETY: los búferes se leen y escriben dentro de lo que miden.
        unsafe {
            let buffer = MFCreateMemoryBuffer(packet.len() as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            std::ptr::copy_nonoverlapping(packet.as_ptr(), data, packet.len());
            buffer.Unlock()?;
            buffer.SetCurrentLength(packet.len() as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            self.transform.ProcessInput(0, &sample, 0)?;
            loop {
                let info = self.transform.GetOutputStreamInfo(0)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(16 * 1024))?)?;
                let mut slot = [MFT_OUTPUT_DATA_BUFFER::default()];
                slot[0].pSample = ManuallyDrop::new(Some(sample));
                let mut status = 0;
                let result = self.transform.ProcessOutput(0, &mut slot, &mut status);
                let sample = ManuallyDrop::take(&mut slot[0].pSample);
                drop(ManuallyDrop::take(&mut slot[0].pEvents));
                match result {
                    Ok(()) => {}
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(e.into()),
                }
                let buffer = sample.context("AAC sin salida")?.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                sink(std::slice::from_raw_parts(data.cast(), len as usize / size_of::<Stereo>()));
                buffer.Unlock()?;
            }
        }
    }
}

/// El sonido de una pista, que se pide por el momento en que suena.
struct Voice {
    decoder: Decoder,
    track: usize,
    /// Siguiente paquete.
    next: usize,
    ready: VecDeque<Stereo>,
    /// Momento de la primera de `ready`, en muestras desde el inicio del clip.
    at: i64,
    packet: Vec<u8>,
}

impl Voice {
    /// Paquetes que se descodifican antes del que interesa: cada uno se apoya en el
    /// anterior.
    const RUNUP: i64 = 2;

    fn new(track: usize) -> Result<Self> {
        let (ready, packet) = (VecDeque::new(), Vec::new());
        Ok(Self { decoder: Decoder::new()?, track, next: 0, ready, at: i64::MIN, packet })
    }

    /// Llena `out` con lo que suena a partir de `at`. Donde no haya nada, silencio.
    fn read(&mut self, clip: &mut Cut, at: i64, out: &mut [Stereo]) -> Result<()> {
        let track = &clip.tracks[self.track];
        let (start, count) = (track.delay as i64, track.samples.len());
        let end = self.at.saturating_add(self.ready.len() as i64);
        // Por delante de la primera que se puede descodificar no hay nada que buscar.
        let first = start + BLOCK as i64;
        if (at < self.at && self.at > first) || at > end + BLOCK as i64 * 4 {
            self.decoder.reset()?;
            self.ready.clear();
            let first = (at - start).div_euclid(BLOCK as i64) - Self::RUNUP;
            self.next = first.clamp(0, count as i64) as usize;
            // De lo primero que se le da, el descodificador de Windows no devuelve nada: lo
            // toma por el arranque del códec.
            self.at = start + ((self.next + 1) * BLOCK) as i64;
        }
        while self.at + (self.ready.len() as i64) < at + out.len() as i64 && self.next < count {
            clip.read(self.track, self.next, &mut self.packet)?;
            let time = time_of((self.next * BLOCK) as i64);
            self.next += 1;
            let ready = &mut self.ready;
            self.decoder.decode(&self.packet, time, |sound| ready.extend(sound))?;
        }
        let old = (at - self.at).clamp(0, self.ready.len() as i64);
        self.ready.drain(..old as usize);
        self.at += old;
        let skip = (self.at - at).clamp(0, out.len() as i64) as usize;
        out.fill([0.0; CHANNELS]);
        out[skip..].iter_mut().zip(&self.ready).for_each(|(o, s)| *o = *s);
        Ok(())
    }
}

/// La mezcla de un clip con otros volúmenes.
struct Blend {
    voices: Vec<(Voice, usize)>,
    limiter: Limiter,
    scratch: Vec<Stereo>,
}

/// Las pistas de sonido de un clip: primero la mezcla.
fn sounds(clip: &Cut) -> Vec<usize> {
    (0..clip.tracks.len()).filter(|t| clip.tracks[*t].kind == Kind::Audio).collect()
}

impl Blend {
    fn new(clip: &Cut) -> Result<Self> {
        let voices = sounds(clip).into_iter().enumerate();
        let voices = voices.map(|(i, track)| Ok((Voice::new(track)?, i)));
        let voices = voices.collect::<Result<_>>()?;
        Ok(Self { voices, limiter: Limiter::default(), scratch: Vec::new() })
    }

    fn read(&mut self, clip: &mut Cut, levels: &Levels, at: i64, out: &mut [Stereo]) -> Result<()> {
        out.fill([0.0; CHANNELS]);
        self.scratch.resize(out.len(), [0.0; CHANNELS]);
        for (voice, place) in &mut self.voices {
            // Mientras todo esté parejo vale la mezcla que ya había, que no pierde nada.
            let volume = match (levels.uneven(), *place) {
                (false, 0) => 1.0,
                (true, n @ 1..) => levels.tracks.get(n - 1).copied().unwrap_or(1.0),
                _ => 0.0,
            };
            if volume > 0.0 {
                voice.read(clip, at, &mut self.scratch)?;
                add(out, &self.scratch, volume * levels.whole);
            }
        }
        self.limiter.run(out);
        Ok(())
    }
}

/// Comprime el sonido que va dando `source` para que ocupe el sitio de otra pista.
fn compress(
    count: usize,
    kbps: u32,
    mut source: impl FnMut(i64, &mut [Stereo]) -> Result<()>,
) -> Result<Vec<Vec<u8>>> {
    let mut encoder = Aac::new(kbps)?;
    let mut block = vec![[0.0; CHANNELS]; BLOCK];
    let mut packets = Vec::with_capacity(count + 1);
    let mut i = 0;
    // El codificador va un paquete por detrás: el primero no lleva nada de la señal.
    while packets.len() <= count {
        anyhow::ensure!(i < count + 16, "el codificador no devuelve todo el sonido");
        let at = (i * BLOCK) as i64;
        source(at, &mut block)?;
        encoder.encode(&block, time_of(at), |data| packets.push(data.to_vec()))?;
        i += 1;
    }
    packets.truncate(count + 1);
    packets.remove(0);
    Ok(packets)
}

/// Guarda en `output` el tramo `[from, to]` de un clip, con otro volumen. Lo que se haya
/// dejado en silencio se quita del todo. Devuelve dónde ha quedado de verdad el inicio.
pub fn remix(input: &Path, output: &Path, from: f64, to: f64, levels: &Levels) -> io::Result<f64> {
    let mut cut = Cut::open(input, from, to)?;
    if levels.changed() {
        let _runtime = Runtime::start().map_err(io::Error::other)?;
        louder(&mut cut, levels).map_err(|e| match e.downcast::<io::Error>() {
            Ok(e) => e,
            Err(e) => io::Error::other(e),
        })?;
    }
    cut.save(output)?;
    Ok(cut.from)
}

fn louder(cut: &mut Cut, levels: &Levels) -> Result<()> {
    let sounds = sounds(cut);
    let mut fresh = Vec::new();
    let mut silent = Vec::new();
    for (place, &track) in sounds.iter().enumerate() {
        let own = match place {
            0 => 1.0,
            n => levels.tracks.get(n - 1).copied().unwrap_or(1.0),
        };
        let volume = own * levels.whole;
        if place > 0 && volume == 0.0 {
            silent.push(track);
            continue;
        }
        if place > 0 && volume == 1.0 {
            continue;
        }
        let about = &cut.tracks[track];
        let (start, count) = (about.delay as i64, about.samples.len());
        let kbps = codec::own_sound(&about.entry).context("sonido de otro programa")? / 1000;
        let packets = if place == 0 {
            let mut blend = Blend::new(cut)?;
            compress(count, kbps, |at, out| blend.read(cut, levels, start + at, out))?
        } else {
            let (mut voice, mut limiter) = (Voice::new(track)?, Limiter::default());
            compress(count, kbps, |at, out| {
                voice.read(cut, start + at, out)?;
                out.as_flattened_mut().iter_mut().for_each(|s| *s *= volume);
                limiter.run(out);
                Ok(())
            })?
        };
        fresh.push((track, packets));
    }
    // Al final: la mezcla se hace con las pistas como estaban.
    for (track, packets) in fresh {
        cut.replace(track, packets);
    }
    for track in silent.into_iter().rev() {
        cut.remove(track);
    }
    Ok(())
}

/// Lo que se le ha pedido al hilo que suena.
struct Wish {
    levels: Levels,
    volume: f32,
    /// Por dónde iba la imagen, y cuándo. `None` es en pausa.
    picture: Option<(f64, Instant)>,
    over: bool,
}

struct Desk {
    wish: Mutex<Wish>,
    changed: Condvar,
}

impl Desk {
    fn lock(&self) -> MutexGuard<'_, Wish> {
        self.wish.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Hace sonar un clip con otros volúmenes, a la par de la imagen.
pub struct Listener {
    desk: Arc<Desk>,
}

impl Listener {
    pub fn open(clip: PathBuf, levels: Levels) -> Self {
        let wish = Wish { levels, volume: 1.0, picture: None, over: false };
        let desk = Arc::new(Desk { wish: Mutex::new(wish), changed: Condvar::new() });
        let inside = desk.clone();
        thread::spawn(move || {
            if let Err(e) =
                Runtime::start().map_err(Into::into).and_then(|_r| sound(&clip, &inside))
            {
                log::warn!("no se puede oír la mezcla: {e:#}");
            }
        });
        Self { desk }
    }

    pub fn set(&self, levels: &Levels, volume: f32) {
        let mut wish = self.desk.lock();
        if wish.levels != *levels {
            wish.levels.clone_from(levels);
        }
        wish.volume = volume;
    }

    /// La imagen va por `time`, en segundos, y sigue en marcha. `None` si se ha parado.
    pub fn follow(&self, time: Option<f64>) {
        let mut wish = self.desk.lock();
        let was = wish.picture.is_some();
        wish.picture = time.map(|t| (t, Instant::now()));
        if was != time.is_some() {
            self.desk.changed.notify_all();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.desk.lock().over = true;
        self.desk.changed.notify_all();
    }
}

/// Lo que se admite que el sonido se separe de la imagen antes de recolocarlo.
const APART: f64 = 0.06;

fn sound(path: &Path, desk: &Desk) -> Result<()> {
    let mut clip = Cut::open(path, 0.0, f64::MAX)?;
    let mut blend = Blend::new(&clip)?;
    let mut block = Vec::new();
    loop {
        {
            let mut wish = desk.lock();
            while wish.picture.is_none() && !wish.over {
                wish = desk.changed.wait(wish).unwrap_or_else(PoisonError::into_inner);
            }
            if wish.over {
                return Ok(());
            }
        }
        // Se abre cada vez: así sale por los altavoces que toquen ahora.
        speak(&mut clip, &mut blend, desk, &mut block)?;
    }
}

/// Suena hasta que se pare la imagen.
fn speak(clip: &mut Cut, blend: &mut Blend, desk: &Desk, block: &mut Vec<Stereo>) -> Result<()> {
    /// Sesión propia: el reproductor tiene la suya en silencio, y Windows comparte el
    /// volumen entre las que no se distinguen.
    const SESSION: GUID = GUID::from_u128(0x6f0c7c8e_2b0e_4d57_9a39_c5a1d2f6e0b4);
    let format = WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            // WAVE_FORMAT_EXTENSIBLE.
            wFormatTag: 0xFFFE,
            nChannels: CHANNELS as u16,
            nSamplesPerSec: AUDIO_RATE,
            nAvgBytesPerSec: AUDIO_RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 22,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 32 },
        dwChannelMask: 3,
        SubFormat: MFAudioFormat_Float,
    };
    // SAFETY: reproducción compartida corriente; solo se escriben las muestras que el
    // propio búfer dice tener libres.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
            400_000,
            0,
            &format.Format,
            Some(&SESSION),
        )?;
        let wake = Owned(CreateEventW(None, false, false, None)?);
        client.SetEventHandle(HANDLE(wake.0.0))?;
        let size = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        let latency = client.GetStreamLatency()? as f64 / crate::SECOND as f64;
        let rate = f64::from(AUDIO_RATE);
        let mut next: Option<i64> = None;
        let mut started = false;
        loop {
            let (levels, volume, picture) = {
                let wish = desk.lock();
                let Some(picture) = wish.picture.filter(|_| !wish.over) else { break };
                (wish.levels.clone(), wish.volume, picture)
            };
            let queued = client.GetCurrentPadding()?;
            let free = (size - queued) as usize;
            if free > 0 {
                // Lo que se escriba ahora se oirá cuando salga lo que hay en cola.
                let heard = picture.0 + picture.1.elapsed().as_secs_f64();
                let heard = heard + f64::from(queued) / rate + latency;
                let at = next
                    .filter(|at| (*at as f64 / rate - heard).abs() < APART)
                    .unwrap_or((heard * rate) as i64);
                // El limitador trabaja por trozos enteros.
                let count = free / 32 * 32;
                block.resize(count, [0.0; CHANNELS]);
                blend.read(clip, &levels, at, block)?;
                let data = render.GetBuffer(count as u32)?.cast::<Stereo>();
                let out = std::slice::from_raw_parts_mut(data, count);
                for (o, s) in out.iter_mut().zip(&*block) {
                    *o = s.map(|s| s * volume);
                }
                render.ReleaseBuffer(count as u32, 0)?;
                next = Some(at + count as i64);
            }
            if !std::mem::replace(&mut started, true) {
                client.Start()?;
            }
            if WaitForSingleObject(wake.0, 500) != WAIT_OBJECT_0 {
                anyhow::bail!("los altavoces han dejado de responder");
            }
        }
        client.Stop()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use eklypse_mp4::{Movie, Sample, Tags};

    use super::*;

    const RATE: f32 = AUDIO_RATE as f32;

    /// Un clip de 4 s con la mezcla y dos pistas, cada una con su tono. La segunda da
    /// además un golpe a los dos segundos.
    fn clip(name: &str) -> PathBuf {
        let dir = std::env::temp_dir();
        let path = dir.join(format!("ek-remix-{name}-{}.mp4", std::process::id()));
        let tone = |step: f32, n: i64| (n as f32 * step * std::f32::consts::TAU / RATE).sin() * 0.2;
        let knock = |n: i64| if (96_000..96_100).contains(&n) { 0.7 } else { 0.0 };
        let sounds: [&dyn Fn(i64) -> f32; 3] =
            [&|n| tone(440.0, n) + tone(1500.0, n) + knock(n), &|n| tone(440.0, n), &|n| {
                tone(1500.0, n) + knock(n)
            }];
        let count = 188;
        let mut packets = vec![(0..240).map(|i| vec![i as u8; 30]).collect::<Vec<_>>()];
        let video = Track {
            kind: Kind::Video,
            name: "Juego".into(),
            timescale: 60_000,
            size: (64, 64),
            entry: codec::avc1(64, 64, &[0x67, 100, 0, 42, 1, 2], &[0x68, 3, 4]),
            samples: (0..240)
                .map(|i| Sample { size: 30, duration: 1000, shift: 0, sync: i % 30 == 0 })
                .collect(),
            start: 0,
            delay: 0,
            length: None,
        };
        let mut tracks = vec![video.clone()];
        for (sound, name) in sounds.iter().zip(["Mezcla", "Juego", "Voz"]) {
            let fill = |at: i64, out: &mut [Stereo]| {
                for (n, o) in (at..).zip(out) {
                    *o = [sound(n); CHANNELS];
                }
                Ok(())
            };
            let made = compress(count, 160, fill).unwrap();
            let size =
                |p: &Vec<u8>| Sample { size: p.len() as u32, duration: 1024, shift: 0, sync: true };
            tracks.push(Track {
                kind: Kind::Audio,
                name: name.into(),
                timescale: AUDIO_RATE,
                size: (0, 0),
                entry: codec::mp4a(AUDIO_RATE, 2, 160_000, &[0x11, 0x90]),
                samples: made.iter().map(size).collect(),
                ..video.clone()
            });
            packets.push(made);
        }
        let tags = Tags { tool: "Eklypse 0.4.0".into(), ..Tags::default() };
        let mut file = std::fs::File::create(&path).unwrap();
        eklypse_mp4::write(&mut file, &tracks, &tags, |out, t, i| {
            io::Write::write_all(out, &packets[t][i])
        })
        .unwrap();
        path
    }

    /// Lo que suena en una pista: cuánto hay de cada tono y dónde está lo más fuerte.
    fn heard(path: &Path, place: usize) -> (f32, f32, i64) {
        let mut cut = Cut::open(path, 0.0, f64::MAX).unwrap();
        let track = sounds(&cut)[place];
        let mut voice = Voice::new(track).unwrap();
        let mut sound = vec![[0.0; CHANNELS]; 150_000];
        for (i, block) in sound.chunks_mut(480).enumerate() {
            voice.read(&mut cut, i as i64 * 480, block).unwrap();
        }
        let loud = (0..sound.len()).max_by(|a, b| sound[*a][0].total_cmp(&sound[*b][0])).unwrap();
        let part = &sound[10_000..58_000];
        (strength(part, 440.0), strength(part, 1500.0), loud as i64)
    }

    /// Cuánto hay de un tono.
    fn strength(part: &[Stereo], step: f32) -> f32 {
        let turn = |n: usize| (n as f32 * step / RATE).fract() * std::f32::consts::TAU;
        let sum = |wave: fn(f32) -> f32| -> f32 {
            part.iter().enumerate().map(|(n, s)| s[0] * wave(turn(n))).sum()
        };
        2.0 * sum(f32::sin).hypot(sum(f32::cos)) / part.len() as f32
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn cada_pista_con_su_volumen_y_en_su_sitio() {
        let _runtime = Runtime::start().unwrap();
        let from = clip("pistas");
        let to = from.with_extension("nuevo");
        let before = heard(&from, 0);
        assert!(near(before.0, 0.2) && near(before.1, 0.2), "{before:?}");
        assert!((before.2 - 96_050).abs() < 1100, "{before:?}");

        // La primera a la mitad y la segunda igual.
        let levels = Levels { whole: 1.0, tracks: vec![0.5, 1.0] };
        remix(&from, &to, 0.0, 99.0, &levels).unwrap();
        let after = heard(&to, 0);
        assert!(near(after.0, 0.1) && near(after.1, 0.2), "{after:?}");
        assert!((after.2 - before.2).abs() < 80, "se ha movido: {before:?} {after:?}");
        assert!(near(heard(&to, 1).0, 0.1));
        // La que no cambia se copia sin volver a comprimirla.
        let same = |path: &Path| {
            let mut cut = Cut::open(path, 0.0, 99.0).unwrap();
            let mut data = Vec::new();
            cut.read(3, 50, &mut data).unwrap();
            data
        };
        assert_eq!(same(&from), same(&to));

        // Todo al doble, recortando: lo que falta por delante no descoloca nada.
        let levels = Levels { whole: 1.5, tracks: vec![1.0, 1.0] };
        assert_eq!(remix(&from, &to, 1.0, 3.5, &levels).unwrap(), 1.0);
        let after = heard(&to, 0);
        assert!(near(after.0, 0.3) && near(after.1, 0.3), "{after:?}");
        assert!((after.2 + 48_000 - before.2).abs() < 80, "{before:?} {after:?}");
        let _ = (std::fs::remove_file(from), std::fs::remove_file(to));
    }

    #[test]
    fn lo_que_se_silencia_no_queda_en_el_archivo() {
        let _runtime = Runtime::start().unwrap();
        let from = clip("silencio");
        let to = from.with_extension("nuevo");
        let levels = Levels { whole: 1.0, tracks: vec![1.0, 0.0] };
        remix(&from, &to, 0.0, 99.0, &levels).unwrap();
        let read = |path: &Path| {
            Movie::read(&mut io::BufReader::new(std::fs::File::open(path).unwrap())).unwrap()
        };
        let movie = read(&to);
        assert_eq!(voices(&read(&from).tracks, "Eklypse 0.3.0").unwrap(), ["Juego", "Voz"]);
        assert_eq!(voices(&movie.tracks, "Eklypse 0.3.0").unwrap(), ["Juego"]);
        assert_eq!(voices(&movie.tracks, "Otro"), None);
        let after = heard(&to, 0);
        assert!(near(after.0, 0.2) && after.1 < 0.0005, "{after:?}");
        let _ = (std::fs::remove_file(from), std::fs::remove_file(to));
    }

    #[test]
    fn se_puede_saltar_a_cualquier_sitio() {
        let _runtime = Runtime::start().unwrap();
        let path = clip("saltos");
        let mut cut = Cut::open(&path, 0.0, f64::MAX).unwrap();
        let (mut whole, mut jumpy) = (Voice::new(2).unwrap(), Voice::new(2).unwrap());
        let mut all = vec![[0.0; CHANNELS]; 120_000];
        whole.read(&mut cut, 0, &mut all).unwrap();
        for at in [70_000, 30_011, 90_500, 90_980, 5] {
            let mut part = [[0.0; CHANNELS]; 480];
            jumpy.read(&mut cut, at, &mut part).unwrap();
            let same =
                part.iter().zip(&all[at as usize..]).all(|(a, b)| (a[0] - b[0]).abs() < 0.002);
            assert!(same, "al saltar a {at}");
        }
        drop(cut);
        let _ = std::fs::remove_file(path);
    }

    /// Se escucha a sí mismo, muy bajito. Necesita altavoces.
    #[test]
    #[ignore = "suena"]
    fn lo_que_se_oye_sigue_a_la_imagen() {
        use crate::win::now;
        use crate::win::stream::{Input, Stream};

        let _runtime = Runtime::start().unwrap();
        let path = clip("escucha");
        let quiet = 0.001;
        let listener = Listener::open(path.clone(), Levels { whole: 1.0, tracks: vec![1.0, 0.5] });
        let ear = Stream::open(&Input::Process(std::process::id())).unwrap();
        // La imagen empieza a medio segundo del principio. A los 2,5 s se pausa.
        let start = now();
        let mut heard: Vec<(i64, Stereo)> = Vec::new();
        loop {
            let time = (now() - start) as f64 / crate::SECOND as f64;
            if time > 3.1 {
                break;
            }
            let second = if time > 1.8 { 2.0 } else { 0.5 };
            listener.set(&Levels { whole: 1.0, tracks: vec![1.0, second] }, quiet);
            listener.follow((time < 2.5).then_some(time + 0.5));
            ear.read(|at, block| {
                let at = at - start;
                heard.extend(block.iter().enumerate().map(|(n, s)| (at + time_of(n as i64), *s)));
            })
            .unwrap();
            thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(listener);
        let part = |from: f64, to: f64| -> Vec<Stereo> {
            let inside = |t: i64| (from..to).contains(&(t as f64 / crate::SECOND as f64));
            heard.iter().filter(|(t, _)| inside(*t)).map(|(_, s)| s.map(|s| s / quiet)).collect()
        };
        let (one, two, after) = (part(0.4, 1.3), part(1.95, 2.4), part(2.7, 3.1));
        let tones = |p: &[Stereo]| (strength(p, 440.0), strength(p, 1500.0));
        let knock = heard
            .iter()
            .filter(|(t, _)| *t < crate::SECOND * 17 / 10)
            .max_by(|a, b| a.1[0].total_cmp(&b.1[0]))
            .map(|(t, _)| *t as f64 / crate::SECOND as f64 + 0.5)
            .unwrap();
        println!("{:?} {:?} {:?}, golpe en {knock:.3}", tones(&one), tones(&two), tones(&after));
        assert!((knock - 2.0).abs() < 0.1, "el sonido no va con la imagen");
        // Los efectos de sonido de Windows suben lo flojo, y cada tono a su manera: solo se
        // puede mirar uno respecto al otro. Aquí tocan 0,5 y 2.
        let ratio = |p: &[Stereo]| tones(p).1 / tones(p).0;
        assert!((0.35..0.7).contains(&ratio(&one)) && (1.3..2.6).contains(&ratio(&two)));
        assert!(tones(&after).0 < 0.001, "en pausa no suena nada");
        let _ = std::fs::remove_file(path);
    }
}
