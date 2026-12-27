//! Compresión del sonido con el codificador AAC de Windows.

use std::mem::ManuallyDrop;

use anyhow::{Context as _, Result};
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::*;
use windows::core::GUID;

use super::stream::time_of;
use crate::mix::{CHANNELS, Stereo};
use crate::save::AUDIO_RATE;

/// Codificador AAC de Windows.
pub struct Aac {
    transform: IMFTransform,
    packet: Vec<u8>,
}

/// Adelanto con el que se colocan los paquetes para compensar el arranque del
/// códec. El codificador mete 1024 muestras delante de la señal; casi todos los
/// reproductores las hacen sonar, pero el de Windows las descarta y adelanta el
/// resto. Con la mitad, en ambos queda a 11 ms de su sitio, que no se aprecia.
pub const PRIMING: i64 = 512;

impl Aac {
    pub fn new(kbps: u32) -> Result<Self> {
        const ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);
        // SAFETY: configuración estándar de un codificador síncrono.
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let kind = |subtype: &GUID, bytes: u32| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(t)
            };
            let input = kind(&MFAudioFormat_PCM, AUDIO_RATE * 4)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            transform.SetInputType(0, &input, 0)?;
            transform.SetOutputType(0, &kind(&MFAudioFormat_AAC, kbps * 125)?, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { transform, packet: Vec::new() })
        }
    }

    /// Codifica un bloque de 1024 muestras y entrega lo que salga.
    pub fn encode(
        &mut self,
        block: &[Stereo],
        time: i64,
        mut sink: impl FnMut(&[u8]),
    ) -> Result<()> {
        let bytes = size_of::<[i16; CHANNELS]>() * block.len();
        // SAFETY: el búfer se pide con el tamaño exacto que se escribe.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            let out = std::slice::from_raw_parts_mut(data, bytes);
            for (o, s) in out.as_chunks_mut::<2>().0.iter_mut().zip(block.as_flattened()) {
                o.copy_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(time_of(block.len() as i64))?;
            self.transform.ProcessInput(0, &sample, 0)?;

            loop {
                let info = self.transform.GetOutputStreamInfo(0)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(2048))?)?;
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
                self.packet.clear();
                self.packet.extend_from_slice(std::slice::from_raw_parts(data, len as usize));
                buffer.Unlock()?;
                if !self.packet.is_empty() {
                    sink(&self.packet);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use eklypse_mp4::{Kind, Sample, Tags, Track, codec};
    use windows::core::HSTRING;

    use super::*;
    use crate::save::AUDIO_FRAME;
    use crate::win::Runtime;

    #[test]
    fn el_codificador_aac_funciona() {
        let _runtime = Runtime::start().unwrap();
        let mut aac = Aac::new(160).unwrap();
        let (mut packets, mut bytes) = (0, 0);
        for i in 0..100i64 {
            let block: Vec<_> =
                (0..1024).map(|n| [((i * 1024 + n) as f32 * 0.05).sin() * 0.5; CHANNELS]).collect();
            aac.encode(&block, time_of(i * 1024), |d| {
                packets += 1;
                bytes += d.len();
            })
            .unwrap();
        }
        assert!((95..=100).contains(&packets), "{packets}");
        // 160 kbps son unos 427 bytes por bloque.
        assert!((200..600).contains(&(bytes / packets)), "{}", bytes / packets);
    }

    fn track(packets: &[Vec<u8>], start: u64, delay: u64) -> Track {
        let sample = |p: &Vec<u8>| Sample {
            size: p.len() as u32,
            duration: AUDIO_FRAME,
            shift: 0,
            sync: true,
        };
        Track {
            kind: Kind::Audio,
            name: String::new(),
            timescale: AUDIO_RATE,
            size: (0, 0),
            entry: codec::mp4a(AUDIO_RATE, 2, 192_000, &[0x11, 0x90]),
            samples: packets.iter().map(sample).collect(),
            start,
            delay,
            length: None,
        }
    }

    /// Lo que Windows hace sonar de un archivo con estas pistas: de cada trozo, la
    /// muestra en que empieza y el sonido del canal izquierdo.
    fn played(name: &str, tracks: &[Track], packets: &[Vec<Vec<u8>>]) -> Vec<(f64, Vec<f32>)> {
        let path = std::env::temp_dir().join(format!("ek-{name}-{}.mp4", std::process::id()));
        let mut file = std::fs::File::create(&path).unwrap();
        eklypse_mp4::write(&mut file, tracks, &Tags::default(), |out, t, i| {
            std::io::Write::write_all(out, &packets[t][i])
        })
        .unwrap();
        drop(file);
        let mut out = Vec::new();
        // SAFETY: lectura estándar con Media Foundation.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_path()), None).unwrap();
            let kind = MFCreateMediaType().unwrap();
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).unwrap();
            // La que viene elegida, que es la que suena si nadie dice otra cosa.
            let on = |i: &u32| reader.GetStreamSelection(*i).is_ok_and(|on| on.as_bool());
            let stream = (0..8).find(on).unwrap();
            reader.SetCurrentMediaType(stream, None, &kind).unwrap();
            let mut flags = 0;
            while flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 == 0 {
                let (mut time, mut sample) = (0, None);
                let (at, into) = (Some(&raw mut time), Some(&raw mut sample));
                reader.ReadSample(stream, 0, None, Some(&mut flags), at, into).unwrap();
                let Some(sample) = sample else { continue };
                let buffer = sample.ConvertToContiguousBuffer().unwrap();
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len)).unwrap();
                let data = std::slice::from_raw_parts(data.cast::<Stereo>(), len as usize / 8);
                out.push((time as f64 * 0.0048, data.iter().map(|s| s[0]).collect()));
                buffer.Unlock().unwrap();
            }
        }
        let _ = std::fs::remove_file(path);
        out
    }

    /// Instante en que Windows reproduce un chasquido situado en la muestra
    /// `click`, dentro de un MP4 cuya pista empieza en `start` o con `delay`.
    fn heard(click: usize, start: u64, delay: u64) -> f64 {
        let mut aac = Aac::new(192).unwrap();
        let mut packets = Vec::new();
        for i in 0..40usize {
            let mut block = vec![[0.0; CHANNELS]; 1024];
            if i == click / 1024 {
                block[click % 1024] = [0.9; CHANNELS];
            }
            aac.encode(&block, time_of(i as i64 * 1024), |d| packets.push(d.to_vec())).unwrap();
        }
        let tracks = [track(&packets, start, delay)];
        let sound = played(&format!("clic-{click}-{start}-{delay}"), &tracks, &[packets]);
        let loud = sound
            .iter()
            .flat_map(|(at, data)| {
                data.iter().enumerate().map(move |(i, s)| (s.abs(), at + i as f64))
            })
            .max_by(|a, b| a.0.total_cmp(&b.0));
        loud.unwrap().1
    }

    #[test]
    fn windows_reproduce_el_sonido_en_su_sitio() {
        let _runtime = Runtime::start().unwrap();
        for delay in [0, 700, 5000] {
            let at = heard(12_000, 0, delay);
            assert!((at - 12_000.0 - delay as f64).abs() < 30.0, "retardo {delay}: {at}");
        }
        // Windows 10 no hace caso a un inicio oculto y las versiones recientes sí.
        // Como el mismo clip sonaría distinto en cada una, Eklypse no los usa.
        let at = heard(12_000, 3000, 0);
        let (ignored, honored) = (at - 15_000.0, at - 9000.0);
        assert!(ignored.abs() < 30.0 || honored.abs() < 30.0, "{at}");
    }

    #[test]
    fn con_varias_pistas_windows_hace_sonar_la_primera() {
        let _runtime = Runtime::start().unwrap();
        // Tres tonos distintos; el primero hace de mezcla.
        let step = |i: usize| 0.03 * (i + 1) as f32;
        let sound = |i: usize| {
            let mut aac = Aac::new(160).unwrap();
            let mut packets = Vec::new();
            for block in 0..60i64 {
                let at = |n: i64| ((block * 1024 + n) as f32 * step(i)).sin() * 0.5;
                let data: Vec<Stereo> = (0..1024).map(|n| [at(n); CHANNELS]).collect();
                aac.encode(&data, time_of(block * 1024), |d| packets.push(d.to_vec())).unwrap();
            }
            packets
        };
        let packets: Vec<_> = (0..3).map(sound).collect();
        let tracks: Vec<_> = packets.iter().map(|p| track(p, 0, 0)).collect();
        let sound: Vec<f32> =
            played("pistas", &tracks, &packets).into_iter().flat_map(|p| p.1).collect();
        let part = &sound[8000..40_000];
        let strength = |i: usize| {
            let turn = |n: usize| n as f32 * step(i);
            let sum = |wave: fn(f32) -> f32| -> f32 {
                part.iter().enumerate().map(|(n, s)| s * wave(turn(n))).sum()
            };
            2.0 * sum(f32::sin).hypot(sum(f32::cos)) / part.len() as f32
        };
        let found = [strength(0), strength(1), strength(2)];
        assert!(found[0] > 0.4 && found[1] < 0.05 && found[2] < 0.05, "{found:?}");
    }
}
