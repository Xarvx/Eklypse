//! El sonido: de todo lo que se quiere oír a las pistas del archivo.
//!
//! Se mezcla y comprime por tandas de 80 ms en lugar de cada 10 ms, que es lo
//! normal en directo: para un búfer de repetición la latencia da igual. La
//! excepción es leer el sonido de un proceso, que no puede esperar. Por eso abrir
//! flujos y buscar programas, que a veces tarda, lo hace otro hilo: ver `scout`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Result;
use eklypse_core::profile::{Audio, Voice};
use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
use windows::core::w;

use super::aac::{Aac, PRIMING};
use super::call::Call;
use super::scout::{self, Ask, Find, Wanted};
use super::session::{Shared, Sleeper};
use super::stream::{Input, Stream, denied, samples, time_of};
use super::{Runtime, now};
use crate::SECOND;
use crate::mix::{CHANNELS, Layout, Limiter, Loudness, Queue, Stereo, add, fade};
use crate::save::AUDIO_FRAME;
use crate::split::PATIENCE;

const TICK: Duration = Duration::from_millis(80);
/// Windows solo guarda 30 ms del sonido de un proceso, se pida lo que se pida, y
/// lo que no se recoja a tiempo se pierde.
const PROCESS_TICK: i64 = SECOND * 15 / 1000;
/// Lo que se espera a que lleguen los datos de un instante antes de mezclarlo.
const SETTLE: i64 = SECOND * 12 / 100;
/// Bloques que se mezclan de una vez, como mucho. Al ponerse al día tras esperar a
/// una llamada puede haber muchos, y no se puede desatender lo demás.
const RUSH: usize = 8;
/// Lo que se sigue leyendo tras una pausa, por lo que viniera de camino.
const LINGER: i64 = SECOND / 5;
const STACK: usize = 256 * 1024;

const FRAME: i64 = AUDIO_FRAME as i64;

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
        shared.mixed.store(0, Ordering::Relaxed);
        let work = move || {
            if let Err(e) = listen(audio, layout, game, &shared, &flag, &inbox) {
                log::error!("el sonido se ha detenido: {e:#}");
            }
            // Que nadie siga esperándolo.
            shared.mixed.store(i64::MAX, Ordering::Relaxed);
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
    let mut next_mix = 0;
    let mut paused = None;
    while !stop.load(Ordering::Relaxed) {
        if let Some(audio) = changes.try_iter().last() {
            mixer.tune(audio);
        }
        mixer.collect();
        mixer.request();
        mixer.answer();
        let due = now() >= next_mix;
        let hurry = mixer.poll(due);
        if due {
            let more = mixer.step(mixer.horizon(), RUSH)?;
            next_mix = if more { 0 } else { now() + TICK.as_micros() as i64 * 10 };
        }
        if !shared.timeline.is_paused() {
            paused = None;
        }
        // Al pausar se recoge lo que quedaba en camino y luego se duerme del
        // todo, sin mantener despierto el motor de audio de Windows.
        if shared.timeline.is_paused() && now() - *paused.get_or_insert_with(now) > LINGER {
            // Ya no va a llegar nada más de antes de la pausa.
            mixer.step(samples(shared.timeline.current()), usize::MAX)?;
            mixer.rest();
            while shared.timeline.is_paused() && !stop.load(Ordering::Relaxed) {
                thread::park();
                mixer.rest();
            }
            mixer.wake();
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

    /// Es un programa de los que busca y abre el otro hilo por su cuenta.
    fn roams(&self) -> bool {
        matches!(self.voice, Voice::App(_) | Voice::Others)
    }

    /// El proceso que escucha, si no es un dispositivo.
    fn process(&self) -> Option<u32> {
        if let Input::Process(pid) = self.input { Some(pid) } else { None }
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

/// La llamada de un programa elegido. Windows no la entrega con el resto de su
/// sonido, así que va aparte.
struct Talk {
    voice: Voice,
    volume: f32,
    /// `None` si ha terminado y solo falta mezclar lo último.
    call: Option<Box<Call>>,
    /// La llamada sola.
    clean: Queue,
    /// Todo lo que salía por los altavoces, cuando no se ha podido separar.
    whole: Queue,
    /// Procesos que se escuchan aparte y suenan por ahí: `whole` ya los trae.
    around: Vec<u32>,
    /// Peso de `whole` al acabar el último bloque.
    weight: f32,
}

impl Talk {
    /// Peso de `whole` al empezar y al acabar un bloque. Entra y sale poco a poco,
    /// porque a la vez se va o vuelve lo que ya trae dentro.
    fn weigh(&mut self, at: i64) -> (f32, f32) {
        let to = if self.whole.covers(at, 2 * FRAME) { 1.0 } else { 0.0 };
        (std::mem::replace(&mut self.weight, to), to)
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
    sources: Vec<Source>,
    talk: Option<Talk>,
    tracks: Vec<Track>,
    asks: Sender<Ask>,
    finds: Receiver<Find>,
    /// Suena cuando alguien más abre el sonido.
    bell: Arc<AtomicBool>,
    ticket: u32,
    /// Siguiente muestra que falta por mezclar.
    next: Option<i64>,
    loudness: Loudness,
    /// El juego solo.
    main: Vec<Stereo>,
    scratch: Vec<Stereo>,
    /// Este Windows es anterior a la versión 2004 y no sabe escuchar un solo
    /// proceso: se graba todo lo que suena.
    old: bool,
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
        let bell = Arc::<AtomicBool>::default();
        let (reader, ring) = (thread::current(), bell.clone());
        // Se queda suelto: termina solo cuando nadie le pide nada más.
        thread::Builder::new()
            .name("programas".into())
            .stack_size(STACK)
            .spawn(move || scout::run(&inbox, outbox, reader, game, ring))?;
        let mut mixer = Self {
            shared,
            game,
            audio: Audio::default(),
            layout,
            sources: Vec::new(),
            talk: None,
            tracks,
            asks,
            finds,
            bell,
            ticket: 0,
            next: None,
            loudness: Loudness::default(),
            main: silence.clone(),
            scratch: silence,
            old: false,
        };
        mixer.tune(audio);
        Ok(mixer)
    }

    /// Ajusta las fuentes a lo que se quiere oír ahora.
    fn tune(&mut self, audio: Audio) {
        self.audio = audio;
        let playing = self.audio.game && self.game != 0;
        let main = match self.speakers() {
            true => Some(Input::System),
            false => playing.then_some(Input::Process(self.game)),
        };
        let volume = if playing { self.audio.game_volume } else { self.audio.others_volume };
        let mic = self.audio.mic.then(|| Input::Microphone(self.audio.mic_device.clone()));
        self.set(&Voice::Game, main, volume);
        self.set(&Voice::Mic, mic, self.audio.mic_volume);
        for mut source in std::mem::take(&mut self.sources) {
            if source.roams() {
                match self.volume_for(&source) {
                    Some(volume) => source.volume = volume,
                    None => source.leave(),
                }
            }
            self.sources.push(source);
        }
        if let Some(mut talk) = self.talk.take() {
            match self.volume_of(&talk.voice) {
                Some(volume) => talk.volume = volume,
                None => talk.call = None,
            }
            self.talk = Some(talk);
        }
        self.search();
    }

    /// Si se escucha lo que sale por los altavoces en lugar de cada cosa por su lado.
    fn speakers(&self) -> bool {
        let any = || self.audio.voices().iter().any(|voice| *voice != Voice::Mic);
        self.audio.is_whole(self.game != 0) || self.old && any()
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
            self.sources.push(Source::new(voice.clone(), input, volume));
        }
    }

    /// Encarga buscar los programas que hay que oír.
    fn search(&self) {
        let whole = self.speakers() && self.audio.others;
        let mut wanted = Wanted { whole, ..Wanted::default() };
        if !self.speakers() {
            wanted = Wanted {
                apps: self.audio.apps_on().map(|app| app.exe.clone()).collect(),
                others: self.audio.others,
                off: self.audio.apps_off().map(|app| app.exe.clone()).collect(),
                game: self.audio.game && self.game != 0,
                whole: false,
            };
        }
        let _ = self.asks.send(Ask::Apps(wanted));
    }

    /// Si alguien más ha abierto el sonido, que lo busquen antes de que suene.
    fn answer(&self) {
        if self.bell.swap(false, Ordering::Relaxed) {
            let _ = self.asks.send(Ask::News);
        }
    }

    /// Recoge lo que ha encontrado y abierto el otro hilo.
    fn collect(&mut self) {
        while let Ok(find) = self.finds.try_recv() {
            match find {
                Find::Opened(ticket, result) => self.opened(ticket, result),
                Find::App(voice, pid, stream) => {
                    let Some(volume) = self.volume_of(&voice) else { continue };
                    let input = Input::Process(pid);
                    let known = |s: &Source| s.voice == voice && s.input == input;
                    let place = self.sources.iter().position(known).unwrap_or_else(|| {
                        self.sources.push(Source::new(voice, input, volume));
                        self.sources.len() - 1
                    });
                    let source = &mut self.sources[place];
                    source.stream = Some(stream);
                    source.volume = volume;
                    source.leaving = false;
                    if let Some(call) = self.call() {
                        call.reopened(pid);
                    }
                }
                Find::Gone(pid) => {
                    let gone = |s: &&mut Source| s.roams() && s.input == Input::Process(pid);
                    self.sources.iter_mut().filter(gone).for_each(Source::leave);
                }
                Find::Output(id, stream) => {
                    if !self.speakers() {
                        continue;
                    }
                    let input = Input::Output(id);
                    self.sources.retain(|s| s.input != input);
                    let mut source = Source::new(Voice::Others, input, self.audio.others_volume);
                    source.stream = Some(stream);
                    self.sources.push(source);
                }
                Find::Quiet(id) => {
                    let gone = |s: &&mut Source| s.input == Input::Output(id.clone());
                    self.sources.iter_mut().filter(gone).for_each(Source::leave);
                }
                Find::Call(voice, around, call) => {
                    let Some(volume) = self.volume_of(&voice) else { continue };
                    // Lo que quedara de la anterior va antes que lo de esta.
                    let old = self.talk.take().map(|t| (t.clean, t.whole, t.weight));
                    let (clean, whole, weight) = old.unwrap_or_default();
                    let call = Some(call);
                    self.talk = Some(Talk { voice, volume, call, clean, whole, around, weight });
                }
                Find::Around(list) => {
                    if let Some(call) = self.call() {
                        call.chosen(&list);
                    }
                    self.talk.iter_mut().for_each(|talk| talk.around.clone_from(&list));
                }
                Find::Stranger(pid, stream) => {
                    if let Some(call) = self.call() {
                        call.meet(pid, stream);
                    }
                }
                Find::Left(pid) => {
                    if let Some(call) = self.call() {
                        call.leave(pid);
                    }
                }
                Find::Hung => self.talk.iter_mut().for_each(|talk| talk.call = None),
            }
        }
    }

    /// La llamada en curso.
    fn call(&mut self) -> Option<&mut Call> {
        self.talk.as_mut()?.call.as_deref_mut()
    }

    /// Volumen de un programa. `None` si no hay que escucharlo aparte.
    fn volume_of(&self, voice: &Voice) -> Option<f32> {
        let audio = &self.audio;
        match voice {
            _ if self.speakers() => None,
            Voice::App(exe) => audio.apps_on().find(|app| app.exe == *exe).map(|app| app.volume),
            Voice::Others => audio.others.then_some(audio.others_volume),
            _ => None,
        }
    }

    /// Lo mismo para algo que ya se escucha. Los otros altavoces solo hacen falta
    /// mientras se oigan enteros los predeterminados.
    fn volume_for(&self, source: &Source) -> Option<f32> {
        match source.input {
            Input::Output(_) => self.speakers().then_some(self.audio.others_volume),
            _ => self.volume_of(&source.voice),
        }
    }

    /// Le pide lo que falte.
    fn request(&mut self) {
        for source in &mut self.sources {
            let missing = source.stream.is_none() && source.asked.is_none() && !source.leaving;
            if missing && !source.roams() && Instant::now() >= source.retry {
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
                if let (Some(pid), Some(call)) = (source.process(), self.call()) {
                    call.reopened(pid);
                }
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
        if source.process().is_some() && source.failures == 3 {
            log::warn!("no se deja escuchar solo el juego: se graba todo lo que suene");
            self.old = true;
            self.tune(self.audio.clone());
        }
    }

    /// Lee lo que haya llegado: los procesos siempre y lo demás si `all`. Dice si
    /// hay algún proceso, que no admite retrasos.
    fn poll(&mut self, all: bool) -> bool {
        let shared = &self.shared;
        let mut call = self.talk.as_mut().and_then(|talk| talk.call.as_deref_mut());
        each(&mut self.sources, &self.asks, |stream, queue, process| {
            if process.is_none() && !all {
                return Ok(());
            }
            stream.read(|at, sound| {
                if let Some(time) = shared.timeline.at(at) {
                    queue.put(samples(time), sound);
                }
                if let (Some(pid), Some(call)) = (process, &mut call) {
                    call.put(pid, at, sound);
                }
            })
        });
        if let Some(talk) = &mut self.talk
            && let Some(call) = &mut talk.call
        {
            let done = call.read(|at, sound, alone| {
                if let Some(time) = shared.timeline.at(at) {
                    let queue = if alone { &mut talk.clean } else { &mut talk.whole };
                    queue.put(samples(time), sound);
                }
            });
            if let Err(e) = done {
                log::info!("la llamada se vuelve a buscar: {e}");
                talk.call = None;
                let _ = self.asks.send(Ask::Cut);
            }
        }
        let call = self.talk.as_ref().is_some_and(|talk| talk.call.is_some());
        call || self.sources.iter().any(|s| s.process().is_some() && s.stream.is_some())
    }

    /// Muestra hasta la que ya ha llegado todo lo que hay que mezclar.
    fn horizon(&self) -> i64 {
        let ready = self.shared.timeline.current() - SETTLE;
        let call = self.talk.as_ref().and_then(|talk| talk.call.as_ref());
        let held = call.and_then(|call| self.shared.timeline.at(call.pending()?));
        // Dos bloques menos: `weigh` necesita ver también el siguiente.
        let held = held.map_or(ready, |time| time - time_of(2 * FRAME));
        samples(held.clamp(ready - PATIENCE, ready))
    }

    /// Mezcla y comprime lo anterior a la muestra `horizon`, `most` bloques como mucho.
    /// Dice si queda más.
    fn step(&mut self, horizon: i64, most: usize) -> Result<bool> {
        let mut next = self.next.unwrap_or_else(|| {
            // Alineado a bloques desde el origen de la línea de tiempo.
            let first = horizon.max(0) / FRAME * FRAME;
            self.tracks.iter_mut().for_each(|t| t.packet = first - PRIMING);
            first
        });
        for _ in 0..most {
            if next + FRAME > horizon {
                break;
            }
            self.block(next)?;
            next += FRAME;
            // Comprimir varias pistas lleva lo suyo, y lo que no se lee a tiempo se
            // pierde.
            self.poll(false);
        }
        self.next = Some(next);
        self.shared.mixed.store(time_of(next), Ordering::Relaxed);
        self.sources.retain(|s| !s.leaving || !s.queue.is_empty());
        let over = |t: &mut Talk| t.call.is_none() && t.clean.is_empty() && t.whole.is_empty();
        self.talk.take_if(over);
        Ok(next + FRAME <= horizon)
    }

    fn block(&mut self, at: i64) -> Result<()> {
        for track in &mut self.tracks {
            track.block.fill([0.0; CHANNELS]);
        }
        self.main.fill([0.0; CHANNELS]);
        let (from, to) = self.talk.as_mut().map_or((0.0, 0.0), |talk| talk.weigh(at));
        for source in &mut self.sources {
            if !source.queue.take(at, &mut self.scratch) {
                continue;
            }
            let talk = self.talk.as_ref();
            let inside = talk.is_some_and(|talk| {
                talk.around.iter().any(|pid| source.input == Input::Process(*pid))
            });
            let (from, to) = if inside { (1.0 - from, 1.0 - to) } else { (1.0, 1.0) };
            let volume = source.volume;
            fade(&mut self.tracks[0].block, &self.scratch, volume * from, volume * to);
            if let Some(own) = self.layout.track_of(&source.voice) {
                add(&mut self.tracks[own].block, &self.scratch, volume);
            }
            if source.voice == Voice::Game {
                add(&mut self.main, &self.scratch, volume);
            }
        }
        if let Some(talk) = &mut self.talk {
            let (own, volume) = (self.layout.track_of(&talk.voice), talk.volume);
            for (queue, from, to) in [(&mut talk.clean, 1.0, 1.0), (&mut talk.whole, from, to)] {
                if queue.take(at, &mut self.scratch) {
                    for track in std::iter::once(0).chain(own) {
                        let block = &mut self.tracks[track].block;
                        fade(block, &self.scratch, volume * from, volume * to);
                    }
                }
            }
        }
        // La corona enseña el sonido del juego, no el de quien habla. Sin juego, el de
        // todo.
        let game = self.sources.iter().any(|s| s.voice == Voice::Game);
        let heard = if game { &self.main } else { &self.tracks[0].block };
        if let Some((start, level)) = self.loudness.add(at, heard) {
            self.shared.push_level(time_of(start), level);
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
        for source in self.sources.iter_mut().filter(|s| s.process().is_some()) {
            source.stream = None;
        }
        self.talk = None;
        each(&mut self.sources, &self.asks, |stream, _, _| stream.stop());
        let _ = self.asks.send(Ask::Rest);
    }

    fn wake(&mut self) {
        each(&mut self.sources, &self.asks, |stream, _, _| stream.resume());
        // El juego primero: abrir los demás lo haría esperar.
        self.request();
        self.search();
    }
}

/// Hace algo con cada flujo abierto y suelta los que ya no funcionen, por ejemplo
/// porque se ha desenchufado el dispositivo. `Mixer::request` pedirá otro.
fn each(
    sources: &mut [Source],
    asks: &Sender<Ask>,
    mut work: impl FnMut(&mut Stream, &mut Queue, Option<u32>) -> windows::core::Result<()>,
) {
    for source in sources {
        let process = source.process();
        let Some(stream) = &mut source.stream else { continue };
        let Err(e) = work(stream, &mut source.queue, process) else { continue };
        log::info!("el sonido se vuelve a abrir ({:?}): {e}", source.voice);
        source.close();
        // Los programas los vuelve a buscar el otro hilo.
        if source.roams() {
            let _ = asks.send(match &source.input {
                Input::Output(id) => Ask::LostOutput(id.clone()),
                _ => Ask::Lost(process.unwrap_or_default()),
            });
            source.leaving = true;
        }
    }
}
