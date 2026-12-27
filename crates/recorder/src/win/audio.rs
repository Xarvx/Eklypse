//! El sonido: de todo lo que se quiere oír a las pistas del archivo.
//!
//! Se mezcla y comprime por tandas de 80 ms en lugar de cada 10 ms, que es lo
//! normal en directo: para un búfer de repetición la latencia da igual. La
//! excepción es leer el sonido de un proceso, que no puede esperar. Por eso abrir
//! flujos y buscar programas, que a veces tarda, lo hace otro hilo.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use anyhow::Result;
use eklypse_core::profile::{Audio, GameAudio, Voice};
use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
use windows::core::w;

use super::aac::{Aac, PRIMING};
use super::session::{Shared, Sleeper};
use super::stream::{Input, Stream, denied, samples, time_of};
use super::{Runtime, apps, now};
use crate::SECOND;
use crate::mix::{CHANNELS, Layout, Limiter, Loudness, Queue, Stereo, add};
use crate::save::AUDIO_FRAME;

const TICK: Duration = Duration::from_millis(80);
/// Windows solo guarda 30 ms del sonido de un proceso, se pida lo que se pida, y
/// lo que no se recoja a tiempo se pierde.
const PROCESS_TICK: i64 = SECOND * 15 / 1000;
/// Lo que se espera a que lleguen los datos de un instante antes de mezclarlo.
const SETTLE: i64 = SECOND * 12 / 100;
/// Cada cuánto se mira si los programas elegidos se han abierto o cerrado.
const LOOK: Duration = Duration::from_secs(5);
const STACK: usize = 256 * 1024;

/// El hilo de sonido; se detiene al soltarlo.
pub struct Listener {
    stop: Arc<AtomicBool>,
    changes: Sender<Audio>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    /// `None` si no hay nada que oír.
    pub fn start(audio: &Audio, layout: &Layout, game: u32, shared: Arc<Shared>) -> Option<Self> {
        if layout.tracks == 0 {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (changes, inbox) = channel();
        let (audio, layout, flag) = (audio.clone(), layout.clone(), stop.clone());
        let work = move || {
            if let Err(e) = listen(audio, layout, game, &shared, &flag, &inbox) {
                log::error!("el sonido se ha detenido: {e:#}");
            }
        };
        let thread =
            thread::Builder::new().name("sonido".into()).stack_size(STACK).spawn(work).ok()?;
        Some(Self { stop, changes, thread: Some(thread) })
    }

    /// Cambia lo que se oye sin cortar lo que ya sonaba. Tiene que caber en el
    /// reparto con el que se empezó.
    pub fn tune(&self, audio: &Audio) {
        let _ = self.changes.send(audio.clone());
        self.wake();
    }

    /// Avisa de que la captura se ha pausado o reanudado.
    pub fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(
    audio: Audio,
    layout: Layout,
    game: u32,
    shared: &Arc<Shared>,
    stop: &AtomicBool,
    changes: &Receiver<Audio>,
) -> Result<()> {
    let _runtime = Runtime::start()?;
    let mut mixer = Mixer::new(audio, layout, game, shared.clone())?;
    // Prioridad de audio: con el juego a tope, un retraso de 15 ms es un corte.
    let mut task = 0;
    // SAFETY: afecta solo a este hilo y termina con él.
    let urgent = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) };
    if let Err(e) = urgent {
        log::debug!("sin prioridad de audio: {e}");
    }
    let sleeper = Sleeper::new();
    let (mut quiet, mut next_mix) = (0, 0);
    while !stop.load(Ordering::Relaxed) {
        if let Some(audio) = changes.try_iter().last() {
            mixer.tune(audio);
        }
        mixer.collect();
        mixer.request();
        let due = now() >= next_mix;
        let hurry = mixer.poll(due);
        if due {
            next_mix = now() + TICK.as_micros() as i64 * 10;
            quiet = if shared.timeline.is_paused() { quiet + 1 } else { 0 };
            mixer.step(samples((shared.timeline.current() - SETTLE).max(0)))?;
        }
        // Al pausar se recoge lo que quedaba en camino y luego se duerme del
        // todo, sin mantener despierto el motor de audio de Windows.
        if quiet > 2 {
            mixer.rest();
            while shared.timeline.is_paused() && !stop.load(Ordering::Relaxed) {
                thread::park();
                mixer.rest();
            }
            mixer.wake();
            quiet = 0;
        } else if hurry {
            sleeper.until(now() + PROCESS_TICK);
        } else {
            thread::park_timeout(TICK);
        }
    }
    Ok(())
}

/// Algo que se oye, con lo que ha llegado y falta por mezclar.
struct Source {
    voice: Voice,
    input: Input,
    volume: f32,
    stream: Option<Stream>,
    /// Flujo que se ha pedido abrir y todavía no ha llegado.
    asked: Option<u32>,
    /// Cuándo volver a pedirlo y cuántas veces seguidas ha fallado.
    retry: Instant,
    failures: u32,
    queue: Queue,
    /// Ya no se escucha: se va en cuanto se mezcle lo que le queda.
    leaving: bool,
}

impl Source {
    fn new(voice: Voice, input: Input, volume: f32) -> Self {
        Self {
            voice,
            input,
            volume,
            stream: None,
            asked: None,
            retry: Instant::now(),
            failures: 0,
            queue: Queue::default(),
            leaving: false,
        }
    }

    /// Escucha un proceso y no un dispositivo.
    fn is_process(&self) -> bool {
        matches!(self.input, Input::Process(_))
    }

    fn close(&mut self) {
        self.stream = None;
        self.asked = None;
        self.retry = Instant::now();
    }

    fn leave(&mut self) {
        self.close();
        self.leaving = true;
    }
}

/// Una pista del archivo.
struct Track {
    encoder: Aac,
    limiter: Limiter,
    block: Vec<Stereo>,
    /// Muestra con la que empieza el próximo paquete comprimido.
    packet: i64,
}

struct Mixer {
    shared: Arc<Shared>,
    /// Proceso del juego.
    game: u32,
    audio: Audio,
    layout: Layout,
    /// El juego, si se oye, va el primero.
    sources: Vec<Source>,
    tracks: Vec<Track>,
    asks: Sender<Ask>,
    finds: Receiver<Find>,
    ticket: u32,
    /// Siguiente muestra que falta por mezclar.
    next: Option<i64>,
    loudness: Loudness,
    scratch: Vec<Stereo>,
    /// Este Windows es anterior a la versión 2004 y no sabe escuchar un solo
    /// proceso: se graba todo lo que suena.
    whole: bool,
}

impl Mixer {
    fn new(audio: Audio, layout: Layout, game: u32, shared: Arc<Shared>) -> Result<Self> {
        let silence = vec![[0.0; CHANNELS]; AUDIO_FRAME as usize];
        let mut tracks = Vec::new();
        for _ in 0..layout.tracks {
            tracks.push(Track {
                encoder: Aac::new(layout.kbps)?,
                limiter: Limiter::default(),
                block: silence.clone(),
                packet: 0,
            });
        }
        let (asks, inbox) = channel();
        let (outbox, finds) = channel();
        let reader = thread::current();
        // Se queda suelto: termina solo cuando nadie le pide nada más.
        thread::Builder::new()
            .name("programas".into())
            .stack_size(STACK)
            .spawn(move || scout(&inbox, &outbox, &reader, game))?;
        let mut mixer = Self {
            shared,
            game,
            audio: Audio::default(),
            layout,
            sources: Vec::new(),
            tracks,
            asks,
            finds,
            ticket: 0,
            next: None,
            loudness: Loudness::default(),
            scratch: silence,
            whole: false,
        };
        mixer.tune(audio);
        Ok(mixer)
    }

    /// Ajusta las fuentes a lo que se quiere oír ahora.
    fn tune(&mut self, audio: Audio) {
        let game = match audio.game {
            GameAudio::Off => None,
            GameAudio::Game if self.game != 0 && !self.whole => Some(Input::Process(self.game)),
            _ => Some(Input::System),
        };
        let mic = audio.mic.then(|| Input::Microphone(audio.mic_device.clone()));
        self.set(&Voice::Game, game, audio.game_volume);
        self.set(&Voice::Mic, mic, audio.mic_volume);
        for source in &mut self.sources {
            if let Voice::App(exe) = &source.voice {
                match audio.apps_on().find(|app| app.exe == *exe) {
                    Some(app) => source.volume = app.volume,
                    None => source.leave(),
                }
            }
        }
        self.audio = audio;
        self.search();
    }

    fn set(&mut self, voice: &Voice, input: Option<Input>, volume: f32) {
        let current = self.sources.iter_mut().find(|s| s.voice == *voice && !s.leaving);
        if let Some(source) = current {
            if input.as_ref() == Some(&source.input) {
                source.volume = volume;
                return;
            }
            source.leave();
        }
        if let Some(input) = input {
            let place = if *voice == Voice::Game { 0 } else { self.sources.len() };
            self.sources.insert(place, Source::new(voice.clone(), input, volume));
        }
    }

    /// Encarga buscar los programas elegidos.
    fn search(&self) {
        let apps = self.audio.apps_on().filter(|_| !self.whole);
        let _ = self.asks.send(Ask::Apps(apps.map(|app| app.exe.clone()).collect()));
    }

    /// Recoge lo que ha encontrado y abierto el otro hilo.
    fn collect(&mut self) {
        while let Ok(find) = self.finds.try_recv() {
            match find {
                Find::Opened(ticket, result) => self.opened(ticket, result),
                Find::App(exe, pid, stream) => {
                    // Puede que ya no se quiera oír.
                    let app = self.audio.apps_on().find(|app| app.exe == exe);
                    let Some(volume) = app.map(|app| app.volume) else { continue };
                    let (voice, input) = (Voice::App(exe), Input::Process(pid));
                    let known = |s: &Source| s.voice == voice && s.input == input;
                    let place = self.sources.iter().position(known).unwrap_or_else(|| {
                        self.sources.push(Source::new(voice, input, volume));
                        self.sources.len() - 1
                    });
                    let source = &mut self.sources[place];
                    source.stream = Some(stream);
                    source.volume = volume;
                    source.leaving = false;
                }
                Find::Gone(pid) => {
                    let gone = |s: &&mut Source| {
                        matches!(s.voice, Voice::App(_)) && s.input == Input::Process(pid)
                    };
                    self.sources.iter_mut().filter(gone).for_each(Source::leave);
                }
            }
        }
    }

    /// Le pide lo que falte.
    fn request(&mut self) {
        for source in &mut self.sources {
            let missing = source.stream.is_none() && source.asked.is_none() && !source.leaving;
            // Los programas los busca y los abre el otro hilo por su cuenta.
            if missing && !matches!(source.voice, Voice::App(_)) && Instant::now() >= source.retry {
                self.ticket += 1;
                source.asked = Some(self.ticket);
                let _ = self.asks.send(Ask::Open(self.ticket, source.input.clone()));
            }
        }
    }

    fn opened(&mut self, ticket: u32, result: Result<Stream>) {
        let asked = |s: &&mut Source| s.asked == Some(ticket);
        let Some(source) = self.sources.iter_mut().find(asked) else { return };
        source.asked = None;
        let error = match result {
            Ok(stream) => {
                source.stream = Some(stream);
                source.failures = 0;
                return;
            }
            Err(e) => e,
        };
        if source.failures == 0 {
            log::warn!("no se puede abrir el sonido ({:?}): {error:#}", source.voice);
            if source.voice == Voice::Mic && denied(&error) {
                self.shared.mic_denied.store(true, Ordering::Relaxed);
            }
        }
        // Un micrófono que no está puede enchufarse en cualquier momento.
        source.failures += 1;
        source.retry = Instant::now() + Duration::from_secs(source.failures.min(10).into());
        if source.is_process() && source.failures == 3 {
            log::warn!("no se deja escuchar solo el juego: se graba todo lo que suene");
            self.whole = true;
            self.tune(self.audio.clone());
        }
    }

    /// Lee lo que haya llegado: los procesos siempre y lo demás si `all`. Dice si
    /// hay algún proceso, que no admite retrasos.
    fn poll(&mut self, all: bool) -> bool {
        let shared = self.shared.clone();
        self.each(|stream, queue, process| {
            if !process && !all {
                return Ok(());
            }
            stream.read(|at, sound| {
                if let Some(time) = shared.timeline.at(at) {
                    queue.put(samples(time), sound);
                }
            })
        });
        self.sources.iter().any(|s| s.is_process() && s.stream.is_some())
    }

    /// Hace algo con cada flujo abierto y suelta los que ya no funcionen, por
    /// ejemplo porque se ha desenchufado el dispositivo. `request` pedirá otro.
    fn each(
        &mut self,
        mut work: impl FnMut(&mut Stream, &mut Queue, bool) -> windows::core::Result<()>,
    ) {
        for source in &mut self.sources {
            let process = source.is_process();
            let Some(stream) = &mut source.stream else { continue };
            let Err(e) = work(stream, &mut source.queue, process) else { continue };
            log::info!("el sonido se vuelve a abrir ({:?}): {e}", source.voice);
            source.close();
            // Los programas los vuelve a buscar el otro hilo.
            if let (Voice::App(_), Input::Process(pid)) = (&source.voice, &source.input) {
                let _ = self.asks.send(Ask::Lost(*pid));
                source.leaving = true;
            }
        }
    }

    /// Mezcla y comprime todo lo anterior a la muestra `horizon`.
    fn step(&mut self, horizon: i64) -> Result<()> {
        let frame = i64::from(AUDIO_FRAME);
        let mut next = self.next.unwrap_or_else(|| {
            // Alineado a bloques desde el origen de la línea de tiempo.
            let first = horizon.max(0) / frame * frame;
            self.tracks.iter_mut().for_each(|t| t.packet = first - PRIMING);
            first
        });
        while next + frame <= horizon {
            self.block(next)?;
            next += frame;
        }
        self.next = Some(next);
        self.sources.retain(|s| !s.leaving || !s.queue.is_empty());
        Ok(())
    }

    fn block(&mut self, at: i64) -> Result<()> {
        for track in &mut self.tracks {
            track.block.fill([0.0; CHANNELS]);
        }
        let games = self.sources.iter().take_while(|s| s.voice == Voice::Game).count();
        for i in 0..=self.sources.len() {
            // La corona enseña el sonido del juego, no el de quien habla. Sin
            // juego, el de todo.
            let heard = if games > 0 { games } else { self.sources.len() };
            if i == heard
                && let Some((start, level)) = self.loudness.add(at, &self.tracks[0].block)
            {
                self.shared.push_level(time_of(start), level);
            }
            let Some(source) = self.sources.get_mut(i) else { break };
            if !source.queue.take(at, &mut self.scratch) {
                continue;
            }
            add(&mut self.tracks[0].block, &self.scratch, source.volume);
            if let Some(own) = self.layout.track_of(&source.voice) {
                add(&mut self.tracks[own].block, &self.scratch, source.volume);
            }
        }
        for (i, track) in self.tracks.iter_mut().enumerate() {
            track.limiter.run(&mut track.block);
            let packet = &mut track.packet;
            track.encoder.encode(&track.block, time_of(at), |data| {
                self.shared.push(i as u8 + 1, time_of(*packet), data);
                *packet += i64::from(AUDIO_FRAME);
            })?;
        }
        Ok(())
    }

    /// Deja de escuchar, también lo que se haya terminado de abrir ahora.
    fn rest(&mut self) {
        self.collect();
        // Al reanudar el sonido de un proceso, Windows entrega primero lo viejo que
        // tenía en cola y todo lo demás llega ya 25 ms tarde. Abrirlo de nuevo
        // cuesta un milisegundo y no arrastra nada.
        for source in self.sources.iter_mut().filter(|s| s.is_process()) {
            source.stream = None;
        }
        self.each(|stream, _, _| stream.stop());
        let _ = self.asks.send(Ask::Rest);
    }

    fn wake(&mut self) {
        self.each(|stream, _, _| stream.resume());
        self.search();
    }
}

/// Encargos para el hilo que abre flujos.
enum Ask {
    /// Abrir uno y entregarlo con este número.
    Open(u32, Input),
    /// Programas que hay que tener localizados a partir de ahora.
    Apps(Vec<String>),
    /// Se han cerrado todos. No buscar más hasta que se vuelvan a pedir.
    Rest,
    /// El flujo de este proceso se ha roto.
    Lost(u32),
}

enum Find {
    Opened(u32, Result<Stream>),
    /// Un programa elegido, con su proceso.
    App(String, u32, Stream),
    /// Ese proceso ya no hay que escucharlo.
    Gone(u32),
}

/// Abre flujos y busca los programas elegidos. Mientras no haya ninguno, duerme.
fn scout(asks: &Receiver<Ask>, finds: &Sender<Find>, reader: &Thread, game: u32) {
    let _runtime = match Runtime::start() {
        Ok(runtime) => runtime,
        Err(e) => return log::error!("no se puede abrir el sonido: {e}"),
    };
    let tell = |find| {
        let _ = finds.send(find);
        reader.unpark();
    };
    // Dice si se ha podido.
    let start = |(exe, pid): &(String, u32)| match Stream::open(&Input::Process(*pid)) {
        Ok(stream) => {
            tell(Find::App(exe.clone(), *pid, stream));
            true
        }
        Err(e) => {
            log::debug!("{exe} no se deja escuchar: {e:#}");
            false
        }
    };
    let mut wanted: Vec<String> = Vec::new();
    let mut open: Vec<(String, u32)> = Vec::new();
    let mut resting = false;
    let mut look = Instant::now();
    loop {
        let ask = if wanted.is_empty() {
            asks.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            asks.recv_timeout(look.saturating_duration_since(Instant::now()))
        };
        match ask {
            Ok(Ask::Open(ticket, input)) => tell(Find::Opened(ticket, Stream::open(&input))),
            Ok(Ask::Lost(pid)) => open.retain(|o| o.1 != pid),
            Ok(Ask::Rest) => {
                wanted.clear();
                resting = true;
            }
            Ok(Ask::Apps(list)) => {
                open.retain(|o| list.contains(&o.0));
                // Lo normal es que sigan siendo los mismos: buscarlos antes de
                // abrirlos dejaría un hueco el doble de largo.
                if std::mem::take(&mut resting) {
                    open.retain(start);
                }
                wanted = list;
                look = Instant::now();
            }
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                look = Instant::now() + LOOK;
                let found = match apps::targets(&wanted, game) {
                    Ok(found) => found,
                    Err(e) => {
                        log::debug!("no se pudieron buscar los programas: {e:#}");
                        continue;
                    }
                };
                open.retain(|o| {
                    let stays = found.contains(o);
                    if !stays {
                        tell(Find::Gone(o.1));
                    }
                    stays
                });
                for target in found {
                    if !open.contains(&target) && start(&target) {
                        log::info!("también se oye {}", target.0);
                        open.push(target);
                    }
                }
            }
        }
    }
}
