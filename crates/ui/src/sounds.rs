//! Qué micrófonos y programas hay, y la prueba del micrófono.
//!
//! Preguntárselo a Windows tarda, así que se hace en un hilo aparte, y solo
//! mientras alguna página lo enseña.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use egui::Context;
use eklypse_core::clip::Levels;
use eklypse_core::profile::Audio;
use eklypse_mp4::Track;

use crate::skin::wake;

/// Cómo se consulta el sonido del equipo.
#[derive(Clone, Copy)]
pub struct Sound {
    pub microphones: fn() -> Vec<Microphone>,
    /// Programas abiertos, menos el juego, que se reconoce por su proceso.
    pub programs: fn(u32) -> Vec<Program>,
    /// Escucha un micrófono sin grabar nada.
    pub ear: fn(&str) -> Ear,
    /// Lo que tiene pista propia en un clip que hizo ese programa. `None` si no se le
    /// puede cambiar el volumen.
    pub voices: fn(&[Track], &str) -> Option<Vec<String>>,
    /// Guarda un tramo de un clip, en segundos, con otro volumen. Devuelve dónde empieza
    /// de verdad.
    pub remix: fn(&Path, &Path, f64, f64, &Levels) -> io::Result<f64>,
    /// Prepara un clip para oírlo con otros volúmenes.
    pub listen: fn(PathBuf, Levels) -> Option<Box<dyn Mixer>>,
}

/// El sonido de un clip, a la par de su imagen. Al soltarlo se calla.
pub trait Mixer {
    /// Cómo se oye, y a qué volumen en esta ventana.
    fn set(&self, levels: &Levels, volume: f32);
    /// Por dónde va la imagen, en segundos, o `None` si está parada.
    fn follow(&self, time: Option<f64>);
}

/// Cada llamada dice lo más fuerte que ha sonado desde la anterior, de 0 a 1, o
/// `None` si ya no se escucha. Al soltarlo se cierra el micrófono.
pub type Ear = Box<dyn FnMut() -> Option<f32>>;

/// Un micrófono conectado; el primero es el predeterminado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Microphone {
    pub id: String,
    pub name: String,
    /// El de unos auriculares Bluetooth.
    pub wireless: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub exe: String,
    pub name: String,
    pub activity: Activity,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Activity {
    /// Abierto, pero no ha sonado nunca.
    Open,
    Quiet,
    Playing,
}

#[derive(Default)]
struct Found {
    microphones: Vec<Microphone>,
    programs: Vec<Program>,
}

pub struct Sounds {
    source: Sound,
    found: Found,
    coming: Option<Receiver<Found>>,
    /// Cuándo volver a mirar.
    next: f64,
    pub test: Option<Test>,
    failed: bool,
}

impl Sounds {
    const EVERY: f64 = 3.0;

    pub fn new(source: Sound) -> Self {
        let found = Found::default();
        Self { source, found, coming: None, next: 0.0, test: None, failed: false }
    }

    pub fn source(&self) -> Sound {
        self.source
    }

    /// Mantiene las listas al día. Se llama en cada fotograma que las enseña.
    pub fn watch(&mut self, ctx: &Context, game: u32) {
        if let Some(found) = self.coming.as_ref().and_then(|inbox| inbox.try_recv().ok()) {
            self.found = found;
            self.found
                .programs
                .sort_by_key(|p| (p.activity < Activity::Quiet, p.name.to_lowercase()));
            self.coming = None;
        }
        let (now, focused) = ctx.input(|i| (i.time, i.focused));
        // Con la ventana detrás del juego no hace falta saberlo al momento.
        if self.next > 0.0 && !focused {
            return;
        }
        if now >= self.next && self.coming.is_none() {
            self.next = now + Self::EVERY;
            let (outbox, inbox) = channel();
            let (source, ctx) = (self.source, ctx.clone());
            self.coming = Some(inbox);
            thread::spawn(move || {
                let microphones = (source.microphones)();
                let programs = (source.programs)(game);
                if outbox.send(Found { microphones, programs }).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
        wake(ctx, (self.next - now) as f32);
    }

    pub fn microphones(&self) -> &[Microphone] {
        &self.found.microphones
    }

    /// Primero los que suenan o han sonado.
    pub fn programs(&self) -> &[Program] {
        &self.found.programs
    }

    pub fn start_test(&mut self, ctx: &Context, device: &str) {
        let now = ctx.input(|i| i.time);
        self.test = Some(Test {
            ear: (self.source.ear)(device),
            device: device.to_owned(),
            since: now,
            last: now,
            level: Test::FLOOR,
            best: (Test::FLOOR, now),
            silent: true,
        });
    }

    /// Escucha un poco más, si se está probando un micrófono.
    pub fn listen(&mut self, ctx: &Context, audio: &Audio) -> Option<Verdict> {
        let test = self.test.as_mut()?;
        let verdict = test.listen(ctx, audio);
        if verdict.is_none() {
            // Cuando va bien aguanta medio minuto.
            let early = test.last - test.since < 5.0;
            self.failed = early && test.device == audio.mic_device;
            self.test = None;
        }
        verdict
    }

    /// La última prueba no ha podido ni empezar. Solo lo dice una vez.
    pub fn failed(&mut self) -> bool {
        std::mem::take(&mut self.failed)
    }
}

/// La prueba del micrófono en marcha.
pub struct Test {
    ear: Ear,
    device: String,
    since: f64,
    last: f64,
    /// Lo que enseña la barra, en decibelios. Sube de golpe y baja despacio.
    pub level: f32,
    /// Lo más fuerte de los últimos segundos y cuándo fue.
    best: (f32, f64),
    /// Todavía no ha llegado absolutamente nada, ni ruido de fondo.
    silent: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Waiting,
    /// Ni siquiera hay ruido de fondo: está silenciado o no es el que se usa.
    Nothing,
    Low,
    Good,
}

impl Test {
    pub const FLOOR: f32 = -60.0;
    /// Desde aquí una voz se entiende por encima del juego.
    pub const GOOD: f32 = -24.0;
    const FAINT: f32 = -45.0;

    /// `None` cuando se ha terminado.
    fn listen(&mut self, ctx: &Context, audio: &Audio) -> Option<Verdict> {
        if self.device != audio.mic_device {
            return None;
        }
        let peak = (self.ear)()?;
        let now = ctx.input(|i| i.time);
        let loud = (20.0 * (peak * audio.mic_volume).max(1e-6).log10()).clamp(Self::FLOOR, 0.0);
        let fall = 40.0 * (now - self.last) as f32;
        self.last = now;
        self.silent &= peak == 0.0;
        self.level = loud.max(self.level - fall);
        if loud >= self.best.0 || now - self.best.1 > 2.5 {
            self.best = (loud, now);
        }
        wake(ctx, 0.03);
        Some(match self.best.0 {
            _ if self.silent && now - self.since > 1.5 => Verdict::Nothing,
            best if best >= Self::GOOD => Verdict::Good,
            best if best >= Self::FAINT => Verdict::Low,
            _ => Verdict::Waiting,
        })
    }
}
