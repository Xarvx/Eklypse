//! El hilo que abre flujos y busca los programas elegidos. Las dos cosas tardan a
//! veces, y quien mezcla el sonido no puede esperar.
//!
//! También comprueba que de cada programa llega lo que según Windows está sonando.
//! Las llamadas no llegan, y hay que sacarlas de otra manera: ver `split`.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::thread::{self, Thread};
use std::time::{Duration, Instant};

use anyhow::Result;
use eklypse_core::profile;

use super::Runtime;
use super::apps::{Processes, Sound};
use super::call::Call;
use super::outputs::{self, FAINT, Outputs, Session};
use super::stream::{Input, Peak, Stream};

/// Cada cuánto se mira si los programas elegidos se han abierto o cerrado.
const LOOK: Duration = Duration::from_secs(5);
/// Cada cuánto se comprueba que llega lo que suena.
const CHECK: Duration = Duration::from_millis(250);
/// Y cuando todo está en calma.
const CALM: Duration = Duration::from_secs(1);
/// Lo que tiene que llevar callada una llamada para darla por terminada.
const OVER: Duration = Duration::from_secs(3);
/// Lo que tarda, como mucho, quien mezcla en soltar un flujo que ya no hace falta.
const RELEASE: Duration = Duration::from_millis(60);

/// Los programas que hay que tener localizados.
#[derive(Default)]
pub struct Wanted {
    pub apps: Vec<String>,
    /// También todos los demás que suenen, menos los de `off`.
    pub others: bool,
    pub off: Vec<String>,
    /// El juego se escucha por su lado.
    pub game: bool,
    /// Ya se oye entero lo que sale por los altavoces predeterminados. Falta lo que
    /// salga por otros, como una llamada por unos cascos aparte.
    pub whole: bool,
}

impl Wanted {
    fn is_empty(&self) -> bool {
        self.apps.is_empty() && !self.others && !self.whole
    }

    fn has(&self, voice: &profile::Voice) -> bool {
        match voice {
            profile::Voice::App(exe) => self.apps.contains(exe),
            profile::Voice::Others => self.others,
            _ => false,
        }
    }
}

/// Encargos.
pub enum Ask {
    /// Abrir un flujo y entregarlo con este número.
    Open(u32, Input),
    /// Buscar estos programas a partir de ahora.
    Apps(Wanted),
    /// Alguien más ha abierto el sonido.
    News,
    /// Se han cerrado todos los flujos. No buscar más hasta que se vuelvan a pedir.
    Rest,
    /// El flujo de este proceso se ha roto.
    Lost(u32),
    /// El de estos altavoces.
    LostOutput(String),
    /// Se ha roto el de la llamada.
    Cut,
}

pub enum Find {
    Opened(u32, Result<Stream>),
    /// Un programa que se tiene que oír, con su proceso.
    App(profile::Voice, u32, Stream),
    /// Ese proceso ya no hay que escucharlo.
    Gone(u32),
    /// Por estos otros altavoces también suena algo.
    Output(String, Stream),
    /// Y por estos ya no.
    Quiet(String),
    /// Ese programa está en una llamada. Por los mismos altavoces suenan también esos
    /// procesos, que se escuchan aparte.
    Call(profile::Voice, Vec<u32>, Box<Call>),
    /// Ahora los elegidos que suenan por ellos son estos.
    Around(Vec<u32>),
    /// Y también este otro, que nadie ha elegido.
    Stranger(u32, Stream),
    Left(u32),
    /// La llamada ha terminado.
    Hung,
}

/// Un programa que se escucha.
struct App {
    voice: profile::Voice,
    pid: u32,
    /// Lo que va llegando de él, y lo que había llegado en la vuelta anterior.
    peak: Arc<Peak>,
    before: f32,
}

/// Alguien que suena.
struct Voice {
    session: Session,
    /// El proceso elegido al que pertenece.
    owner: Option<u32>,
    /// No pertenece a ninguno, y se lo puede escuchar sin traer a nadie más.
    stranger: bool,
    /// Lo que marcaba el medidor de Windows en la vuelta anterior.
    level: f32,
    /// Veces seguidas que marcaba y no ha llegado nada.
    missing: u32,
}

/// La llamada que se está escuchando.
struct Talk {
    voice: profile::Voice,
    pid: u32,
    output: Arc<str>,
    /// Quién más suena por esos altavoces: los elegidos y los demás.
    around: Vec<u32>,
    strangers: Vec<u32>,
    /// La última vez que sonaba.
    heard: Instant,
}

struct Scout {
    finds: Sender<Find>,
    /// Hilo que recoge lo que se encuentra.
    reader: Thread,
    game: u32,
    wanted: Wanted,
    apps: Vec<App>,
    /// Los otros altavoces que se escuchan.
    beside: Vec<Arc<str>>,
    /// Se han cerrado los flujos durante una pausa.
    resting: bool,
    outputs: Option<Outputs>,
    /// El timbre de los altavoces, que atiende quien mezcla.
    bell: Arc<AtomicBool>,
    voices: Vec<Voice>,
    talk: Option<Talk>,
    look: Instant,
    check: Instant,
}

/// Atiende encargos hasta que no quede nadie que los haga. Mientras no haya que
/// buscar ningún programa, duerme.
pub fn run(
    asks: &Receiver<Ask>,
    finds: Sender<Find>,
    reader: Thread,
    game: u32,
    bell: Arc<AtomicBool>,
) {
    let _runtime = match Runtime::start() {
        Ok(runtime) => runtime,
        Err(e) => return log::error!("no se puede abrir el sonido: {e}"),
    };
    let mut scout = Scout {
        finds,
        reader,
        game,
        wanted: Wanted::default(),
        apps: Vec::new(),
        beside: Vec::new(),
        resting: false,
        outputs: None,
        bell,
        voices: Vec::new(),
        talk: None,
        look: Instant::now(),
        check: Instant::now(),
    };
    loop {
        let ask = if scout.wanted.is_empty() {
            asks.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            // Con todo entero no hay nada que comprobar.
            let whole = scout.wanted.whole;
            let next = if whole { scout.look } else { scout.look.min(scout.check) };
            asks.recv_timeout(next.saturating_duration_since(Instant::now()))
        };
        match ask {
            Ok(ask) => scout.attend(ask),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => scout.watch(),
        }
    }
}

impl Scout {
    fn tell(&self, find: Find) {
        let _ = self.finds.send(find);
        self.reader.unpark();
    }

    fn attend(&mut self, ask: Ask) {
        match ask {
            Ask::Open(ticket, input) => {
                if let Input::Process(pid) = input {
                    self.free(pid);
                }
                self.tell(Find::Opened(ticket, Stream::open(&input)));
            }
            // Si no hay que buscar a nadie, tampoco importa quién haya llegado.
            Ask::News if self.wanted.is_empty() => {}
            Ask::News => {
                if let Err(e) = self.search(true) {
                    log::debug!("no se pudieron buscar los programas: {e:#}");
                }
            }
            Ask::Lost(pid) => self.apps.retain(|app| app.pid != pid),
            Ask::LostOutput(id) => self.beside.retain(|other| **other != *id),
            Ask::Cut => {
                self.forget();
                self.look = Instant::now();
            }
            Ask::Rest => {
                self.wanted = Wanted::default();
                self.resting = true;
            }
            Ask::Apps(wanted) => {
                self.apps.retain(|app| wanted.has(&app.voice));
                self.talk = self.talk.take().filter(|talk| wanted.has(&talk.voice));
                if !wanted.whole {
                    self.beside.clear();
                }
                self.wanted = wanted;
                self.look = Instant::now();
                // Lo normal es que sigan siendo los mismos: buscarlos antes de abrirlos
                // dejaría un hueco el doble de largo.
                if std::mem::take(&mut self.resting) {
                    for app in std::mem::take(&mut self.apps) {
                        self.open(app.voice, app.pid);
                    }
                    self.call();
                }
            }
        }
    }

    /// La llamada ha fallado, y puede que los altavoces ya no estén: hay que mirarlo
    /// todo otra vez.
    fn forget(&mut self) {
        self.talk = None;
        self.voices.clear();
        self.outputs = None;
    }

    /// Si ese proceso se escuchaba solo para quitarlo de la llamada, deja de hacerlo:
    /// Windows no permite escuchar al mismo dos veces.
    fn free(&mut self, pid: u32) {
        let Some(talk) = &mut self.talk else { return };
        if let Some(place) = talk.strangers.iter().position(|other| *other == pid) {
            talk.strangers.swap_remove(place);
            self.tell(Find::Left(pid));
            thread::sleep(RELEASE);
        }
    }

    /// Empieza a escuchar un programa. Dice si se ha podido.
    fn open(&mut self, voice: profile::Voice, pid: u32) -> bool {
        self.free(pid);
        match Stream::open(&Input::Process(pid)) {
            Ok(stream) => {
                let peak = stream.peak.clone();
                self.tell(Find::App(voice.clone(), pid, stream));
                self.apps.push(App { voice, pid, peak, before: 0.0 });
                true
            }
            Err(e) => {
                log::debug!("el proceso {pid} no se deja escuchar ({voice:?}): {e:#}");
                false
            }
        }
    }

    fn watch(&mut self) {
        let now = Instant::now();
        if now >= self.look
            && let Err(e) = self.search(false)
        {
            log::debug!("no se pudieron buscar los programas: {e:#}");
        }
        if now >= self.check && !self.wanted.whole {
            self.check = now + if self.listen() { CHECK } else { CALM };
        }
    }

    /// Busca los programas elegidos y quién suena. `news` si hay alguien nuevo.
    fn search(&mut self, news: bool) -> Result<()> {
        self.look = Instant::now() + LOOK;
        let mut outputs = match self.outputs.take() {
            Some(outputs) => outputs,
            None => Outputs::new(self.bell.clone())?,
        };
        if outputs.look()? || news {
            let voice = |session| {
                let (owner, stranger) = (None, false);
                Voice { session, owner, stranger, level: 0.0, missing: 0 }
            };
            self.voices = outputs.sessions().into_iter().map(voice).collect();
        }
        let main = outputs.main();
        self.outputs = Some(outputs);
        if self.wanted.whole {
            return self.look_beside(main.as_deref().unwrap_or_default());
        }
        let table = Processes::now()?;
        let found = self.targets(&table);
        let same = |app: &App, (voice, pid): &(profile::Voice, u32)| {
            app.pid == *pid && app.voice == *voice
        };
        let mut gone = false;
        for app in std::mem::take(&mut self.apps) {
            if found.iter().any(|target| same(&app, target)) {
                self.apps.push(app);
            } else {
                self.tell(Find::Gone(app.pid));
                gone = true;
            }
        }
        let new = found.into_iter().filter(|t| !self.apps.iter().any(|app| same(app, t)));
        let new: Vec<_> = new.collect();
        if gone && !new.is_empty() {
            // Puede ser el mismo proceso, y Windows no permite escucharlo dos veces.
            thread::sleep(RELEASE);
        }
        for (voice, pid) in new {
            if self.open(voice.clone(), pid) {
                log::info!("también se oye el proceso {pid} ({voice:?})");
            }
        }
        let game = self.wanted.game.then_some(self.game);
        let ours: Vec<u32> = self.apps.iter().map(|app| app.pid).chain(game).collect();
        let sounding = self.voices.iter().map(|v| v.session.pid);
        let all: Vec<u32> = sounding.chain(ours.iter().copied()).collect();
        for voice in &mut self.voices {
            let pid = voice.session.pid;
            voice.owner = ours.iter().copied().find(|top| table.under(pid, *top));
            // Quien ha abierto a otro que también suena los traería a los dos.
            let alone = !all.iter().any(|other| *other != pid && table.under(*other, pid));
            voice.stranger = voice.owner.is_none() && alone;
        }
        self.look_around();
        Ok(())
    }

    /// Busca quién suena por otros altavoces que no sean los predeterminados.
    fn look_beside(&mut self, main: &str) -> Result<()> {
        let apart = |v: &&Voice| *v.session.output != *main && v.session.sound() > Sound::Never;
        let apart: Vec<&Session> = self.voices.iter().filter(apart).map(|v| &v.session).collect();
        let mut found = Vec::new();
        // Lo normal es que no haya nadie, y mirar todos los procesos cuesta más.
        if !apart.is_empty() {
            let table = Processes::now()?;
            let me = table.program(std::process::id());
            let named = apart.iter().filter_map(|s| {
                let exe = table.program(s.pid).filter(|exe| Some(exe) != me.as_ref())?;
                Some((s.output.clone(), exe))
            });
            found = outputs::beside(main, &named.collect::<Vec<_>>());
        }
        let (stay, gone) =
            std::mem::take(&mut self.beside).into_iter().partition(|id| found.contains(id));
        self.beside = stay;
        let gone: Vec<Arc<str>> = gone;
        gone.iter().for_each(|id| self.tell(Find::Quiet(id.to_string())));
        for id in found {
            if self.beside.contains(&id) {
                continue;
            }
            match Stream::open(&Input::Output(id.to_string())) {
                Ok(stream) => {
                    log::info!("también se oyen otros altavoces");
                    self.tell(Find::Output(id.to_string(), stream));
                    self.beside.push(id);
                }
                Err(e) => log::debug!("esos altavoces no se dejan escuchar: {e:#}"),
            }
        }
        Ok(())
    }

    /// Qué procesos hay que escuchar, y de parte de quién.
    fn targets(&self, table: &Processes) -> Vec<(profile::Voice, u32)> {
        let sounding = || -> Vec<u32> { self.voices.iter().map(|v| v.session.pid).collect() };
        let chosen = table.targets(&self.wanted.apps, self.game, sounding);
        let mut out: Vec<_> =
            chosen.into_iter().map(|(exe, pid)| (profile::Voice::App(exe), pid)).collect();
        if self.wanted.others {
            // El juego nunca es uno más: o ya se oye por su lado, o está apagado.
            let apart = out.iter().map(|(_, pid)| *pid);
            let apart: Vec<u32> = apart.chain((self.game != 0).then_some(self.game)).collect();
            let me = table.program(std::process::id());
            let off: Vec<String> = self.wanted.off.iter().cloned().chain(me).collect();
            let on = self.voices.iter().filter(|v| v.session.sound() > Sound::Never);
            let on: Vec<u32> = on.map(|v| v.session.pid).collect();
            let rest = table.rest(&on, &apart, &off);
            out.extend(rest.into_iter().map(|pid| (profile::Voice::Others, pid)));
        }
        out
    }

    /// Quién suena por unos altavoces: los elegidos y los demás.
    fn who(&self, output: &str) -> (Vec<u32>, Vec<u32>) {
        let here = || self.voices.iter().filter(|v| *v.session.output == *output);
        let tidy = |mut list: Vec<u32>| {
            list.sort_unstable();
            list.dedup();
            list
        };
        let on = |v: &&Voice| v.stranger && v.session.sound() > Sound::Never;
        let strangers = here().filter(on).map(|v| v.session.pid).collect();
        (tidy(here().filter_map(|v| v.owner).collect()), tidy(strangers))
    }

    /// Cuenta quién más suena por los altavoces de la llamada, si ha cambiado.
    fn look_around(&mut self) {
        let Some(talk) = &self.talk else { return };
        let (around, strangers) = self.who(&talk.output);
        if around != talk.around {
            self.tell(Find::Around(around.clone()));
        }
        for pid in talk.strangers.iter().filter(|pid| !strangers.contains(pid)) {
            self.tell(Find::Left(*pid));
        }
        for pid in strangers.iter().filter(|pid| !talk.strangers.contains(pid)) {
            match Stream::open(&Input::Process(*pid)) {
                Ok(stream) => self.tell(Find::Stranger(*pid, stream)),
                Err(e) => log::debug!("no se podrá quitar de la llamada el programa {pid}: {e:#}"),
            }
        }
        if let Some(talk) = &mut self.talk {
            (talk.around, talk.strangers) = (around, strangers);
        }
    }

    /// Comprueba que de los programas elegidos llega lo que está sonando, o sigue la
    /// llamada si ya se sabe que hay una. Dice si conviene volver pronto.
    fn listen(&mut self) -> bool {
        if self.talk.is_some() {
            self.keep_up();
            return true;
        }
        let mut playing = false;
        let mut found = None;
        for app in &mut self.apps {
            // Lo que marca el medidor puede llegar una vuelta más tarde.
            let now = app.peak.take();
            let heard = now.max(std::mem::replace(&mut app.before, now));
            for voice in self.voices.iter_mut().filter(|v| v.owner == Some(app.pid)) {
                let on = voice.session.sound() == Sound::Playing;
                playing |= on;
                let level = if on { voice.session.level() } else { 0.0 };
                let level = std::mem::replace(&mut voice.level, level);
                if level > FAINT {
                    voice.missing = if level > heard * 4.0 { voice.missing + 1 } else { 0 };
                }
                if voice.missing > 1 {
                    voice.missing = 0;
                    found = Some((app.voice.clone(), app.pid, voice.session.output.clone()));
                }
            }
        }
        if let Some((voice, pid, output)) = found {
            log::info!("el proceso {pid} está en una llamada ({voice:?})");
            let (around, strangers, heard) = (Vec::new(), Vec::new(), Instant::now());
            self.talk = Some(Talk { voice, pid, output, around, strangers, heard });
            self.call();
        }
        playing
    }

    /// Sigue la llamada en curso.
    fn keep_up(&mut self) {
        let Some(talk) = &mut self.talk else { return };
        let theirs = |v: &&Voice| v.owner == Some(talk.pid) && v.session.sound() == Sound::Playing;
        let mut outputs = self.voices.iter().filter(theirs).map(|v| &v.session.output).peekable();
        // Al cambiar de auriculares, el programa se pasa a los nuevos.
        let moved = outputs.peek().is_some();
        let on = outputs.any(|output| *output == talk.output);
        if on {
            talk.heard = Instant::now();
        }
        if talk.heard.elapsed() > OVER || moved && !on {
            log::info!("la llamada del proceso {} ha terminado", talk.pid);
            self.talk = None;
            self.tell(Find::Hung);
        } else {
            self.look_around();
        }
    }

    /// Abre lo que hace falta para oír la llamada.
    fn call(&mut self) {
        let Some((voice, output)) = self.talk.as_ref().map(|t| (t.voice.clone(), t.output.clone()))
        else {
            return;
        };
        let (around, strangers) = self.who(&output);
        match Call::open(&output, &around, &strangers) {
            Ok(call) => {
                self.tell(Find::Call(voice, around.clone(), Box::new(call)));
                if let Some(talk) = &mut self.talk {
                    (talk.around, talk.strangers) = (around, strangers);
                }
            }
            Err(e) => {
                log::warn!("la llamada no se deja escuchar: {e:#}");
                self.forget();
            }
        }
    }
}
