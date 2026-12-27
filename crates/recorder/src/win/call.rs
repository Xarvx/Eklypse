//! Una llamada en marcha: lo que sale por los altavoces y lo que hay que quitarle.

use std::time::{Duration, Instant};

use anyhow::Result;

use super::stream::{Input, Stream};
use crate::mix::Stereo;
use crate::split::Split;

/// Cada cuánto se mira si se ha tocado el volumen de los altavoces.
const LOOK: Duration = Duration::from_millis(500);

pub struct Call {
    whole: Stream,
    /// Programas que nadie ha elegido y suenan por los mismos altavoces.
    strangers: Vec<(u32, Stream)>,
    split: Split,
    volume: f32,
    look: Instant,
}

impl Call {
    /// Escucha la llamada que suena por los altavoces `output`, donde también pueden
    /// sonar programas elegidos y otros que no.
    pub fn open(output: &str, chosen: &[u32], strangers: &[u32]) -> Result<Self> {
        let mut split = Split::new();
        split.chosen(chosen);
        // Primero lo que hay que quitar, para que no falte al principio.
        let mut streams = Vec::new();
        for pid in strangers {
            match Stream::open(&Input::Process(*pid)) {
                Ok(stream) => {
                    split.stranger(*pid);
                    streams.push((*pid, stream));
                }
                Err(e) => log::debug!("no se podrá quitar de la llamada el programa {pid}: {e:#}"),
            }
        }
        let whole = Stream::open(&Input::Output(output.into()))?;
        Ok(Self { whole, strangers: streams, split, volume: 1.0, look: Instant::now() })
    }

    /// Los programas elegidos que suenan por los mismos altavoces.
    pub fn chosen(&mut self, list: &[u32]) {
        self.split.chosen(list);
    }

    /// Lo que suena un programa elegido, que ya se escucha aparte.
    pub fn put(&mut self, pid: u32, at: i64, sound: &[Stereo]) {
        self.split.put(pid, at, sound);
    }

    /// El flujo de ese programa se ha vuelto a abrir.
    pub fn reopened(&mut self, pid: u32) {
        self.split.reopened(pid);
    }

    /// Alguien más, que nadie ha elegido, suena por los mismos altavoces.
    pub fn meet(&mut self, pid: u32, stream: Stream) {
        self.leave(pid);
        self.split.stranger(pid);
        self.strangers.push((pid, stream));
    }

    /// Ese ya no.
    pub fn leave(&mut self, pid: u32) {
        self.split.leave(pid);
        self.strangers.retain(|(other, _)| *other != pid);
    }

    /// Entrega lo que haya llegado, con el instante real en que sonó y si es solo la
    /// llamada.
    pub fn read(&mut self, sink: impl FnMut(i64, &[Stereo], bool)) -> windows::core::Result<()> {
        if Instant::now() >= self.look {
            self.look = Instant::now() + LOOK;
            self.volume = self.whole.volume();
        }
        let (split, volume) = (&mut self.split, self.volume);
        self.whole.read(|at, sound| split.put_whole(at, sound, volume))?;
        self.strangers.retain(|(pid, stream)| {
            let works = stream.read(|at, sound| split.put(*pid, at, sound)).is_ok();
            if !works {
                split.leave(*pid);
            }
            works
        });
        split.run(sink);
        Ok(())
    }

    /// Hora de lo primero que todavía no se ha podido entregar.
    pub fn pending(&self) -> Option<i64> {
        self.split.pending()
    }
}
