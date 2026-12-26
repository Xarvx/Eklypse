//! El sonido de «clip guardado», sintetizado para no depender de archivos.

use std::f32::consts::TAU;

use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT, SND_PURGE};
use windows::core::PCWSTR;

const RATE: u32 = 44_100;

/// Reproduce y conserva el sonido: Windows lo lee mientras suena.
#[derive(Default)]
pub struct Player(Vec<u8>);

impl Player {
    pub fn saved(&mut self, volume: f32) {
        self.stop();
        self.0 = wav(&chime(volume.clamp(0.0, 1.0)));
        // SAFETY: la memoria sigue viva en `self` hasta la próxima parada.
        unsafe {
            let data = PCWSTR(self.0.as_ptr().cast());
            let _ = PlaySoundW(data, None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
        }
    }

    fn stop(&mut self) {
        // SAFETY: detiene cualquier lectura en curso antes de tocar la memoria.
        unsafe {
            let _ = PlaySoundW(PCWSTR::null(), None, SND_PURGE);
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Dos notas suaves, una quinta ascendente: el sol que reaparece.
fn chime(volume: f32) -> Vec<i16> {
    let notes = [(0.0, 587.33, 0.30), (0.085, 880.0, 0.42)];
    let total = (RATE as f32 * 0.55) as usize;
    (0..total)
        .map(|i| {
            let t = i as f32 / RATE as f32;
            let sum: f32 = notes
                .iter()
                .filter(|n| t >= n.0)
                .map(|(start, hz, decay)| {
                    let t = t - start;
                    let attack = (t / 0.006).min(1.0);
                    let envelope = attack * (-t / decay * 6.0).exp();
                    let tone = (TAU * hz * t).sin() + 0.22 * (TAU * hz * 2.0 * t).sin();
                    tone * envelope
                })
                .sum();
            // Fundido final para no acabar con un chasquido.
            let tail = ((total - i) as f32 / (RATE as f32 * 0.03)).min(1.0);
            (sum * tail * volume * 0.32 * 32_767.0).clamp(-32_767.0, 32_767.0) as i16
        })
        .collect()
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let bytes = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend(b"RIFF");
    out.extend((36 + bytes).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(1u16.to_le_bytes());
    out.extend(RATE.to_le_bytes());
    out.extend((RATE * 2).to_le_bytes());
    out.extend(2u16.to_le_bytes());
    out.extend(16u16.to_le_bytes());
    out.extend(b"data");
    out.extend(bytes.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suena_sin_saturar_y_acaba_en_silencio() {
        let loud = chime(1.0);
        let peak = loud.iter().map(|s| s.unsigned_abs()).max().unwrap();
        assert!((6_000..26_000).contains(&peak), "{peak}");
        assert!(loud.last().unwrap().abs() < 40);
        assert!(chime(0.0).iter().all(|s| *s == 0));
        assert_eq!(wav(&loud).len(), 44 + loud.len() * 2);
    }
}
