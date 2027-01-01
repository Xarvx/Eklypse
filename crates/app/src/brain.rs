//! Las decisiones de Eklypse, sin una sola llamada al sistema.
//!
//! Entran hechos ([`Input`]) y salen encargos ([`Effect`]). La capa de cada
//! sistema operativo se limita a traducir, y todo lo que importa se puede probar
//! sin abrir una ventana.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use eklypse_core::clip;
use eklypse_core::color::Rgb;
use eklypse_core::game::{Game, Origin};
use eklypse_core::hotkey::Hotkey;
use eklypse_core::i18n::{Lang, T};
use eklypse_core::palette::CoverColors;
use eklypse_core::paths::Paths;
use eklypse_core::profile::{Alerts, Hotkeys, Motion, Profile};
use eklypse_core::protocol::{
    BufferStatus, Event, Job, Notice, Order, Phase, Problem, Report, Request, SavedClip, Shot,
    ShotReply, Snapshot, Status, VideoInfo,
};
use eklypse_core::settings::Settings;
use eklypse_core::store::Store;
use eklypse_games::{Library, Sighting};
use serde::{Deserialize, Serialize};

/// Por debajo de esto es una pantalla de carga o un lanzador, no el juego.
const MIN_SIZE: (u32, u32) = (480, 320);
const LOOK_AGAIN: Duration = Duration::from_millis(1500);
/// Tras tantas miradas a una ventana pequeña, es que el juego es así.
const PATIENCE: u32 = 8;
/// Reintentos si el grabador se cae solo.
const MAX_CRASHES: u32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Save,
    Pause,
    Record,
    Open,
    Shot,
}

#[derive(Debug)]
pub enum Input {
    /// Ha cambiado la ventana en primer plano.
    Focus(Option<Sighting>),
    /// Se ha cerrado un proceso vigilado.
    GameClosed(u32),
    Do(Action),
    FromRecorder(Report),
    /// El grabador ha terminado, a propósito o no.
    RecorderGone,
    FromWindow(Request),
    /// La ventana de Eklypse se ha abierto o cerrado.
    Window(bool),
    Library(LibraryReply),
    /// Atajos que Windows no ha dejado registrar.
    HotkeysTaken(Vec<Hotkey>),
    /// Ha terminado una captura de pantalla.
    Shot(ShotReply),
    /// La versión nueva no ha podido ocupar su sitio.
    UpdateFailed,
    Quit,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Arranca el grabador si no está en marcha y le pasa la orden.
    Recorder(Order),
    ToWindow(Event),
    OpenWindow,
    Alert(Alert),
    Hotkeys(Option<Hotkeys>),
    Autostart(bool),
    Library(Box<LibraryTask>),
    /// Hacer una captura de pantalla.
    Shot(Box<Shot>),
    /// Cambiarse por la versión descargada y volver a abrir.
    Update,
    /// Se viene de otra versión: poner al día lo que dejó el instalador.
    Upgraded,
    /// Avisar cuando termine este proceso.
    WatchProcess(u32),
    /// Volver a mirar la ventana en primer plano dentro de un rato.
    LookAgain(Duration),
    /// Ha cambiado algo de lo que enseña la bandeja.
    Tray,
    Quit,
}

/// Aviso flotante sobre el juego.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub title: String,
    pub detail: String,
    pub tone: Tone,
    pub accent: Rgb,
    pub settings: Alerts,
    pub motion: Motion,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Un clip a salvo: con su sonido.
    Saved,
    Info,
    Problem,
}

/// Trabajo para el proceso auxiliar que busca juegos y carátulas. Existe para
/// que el residente no cargue nunca con imágenes ni con la red.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct LibraryTask {
    /// Volver a buscar en las tiendas.
    pub scan: bool,
    pub manual: Vec<Game>,
    /// Los que ya se conocían, con sus colores.
    pub games: Vec<Game>,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum LibraryReply {
    /// Lista completa tras una búsqueda.
    Found(Vec<Game>),
    /// Un juego que ya tiene carátula y colores.
    Ready(Box<Game>),
}

struct Session {
    game: Game,
    window: u64,
    pid: u32,
    phase: Phase,
    front: bool,
    paused: bool,
    video: Option<VideoInfo>,
    buffer: BufferStatus,
    recording: bool,
    problem: Option<Problem>,
    crashes: u32,
    /// El primer «Capturando» ya se ha enseñado.
    greeted: bool,
}

impl Session {
    fn new(game: Game, window: u64, pid: u32) -> Self {
        Self {
            game,
            window,
            pid,
            phase: Phase::Starting,
            front: true,
            paused: false,
            video: None,
            buffer: BufferStatus::default(),
            recording: false,
            problem: None,
            crashes: 0,
            greeted: false,
        }
    }
}

pub struct Brain {
    pub paths: Paths,
    store: Store,
    settings: Settings,
    profiles: Vec<Profile>,
    library: Library,
    /// Idioma del sistema.
    locale: String,
    /// Programas ya mirados que no son juegos.
    dismissed: HashSet<PathBuf>,
    /// Ventana pequeña que se está esperando y cuántas veces se ha mirado.
    small: (u64, u32),
    session: Option<Session>,
    /// Se graba todo el escritorio y no el juego. No se guarda: al volver a abrir Eklypse
    /// manda la opción de los ajustes.
    desktop: bool,
    window_open: bool,
    /// El grabador tiene un trabajo entre manos.
    recorder_busy: bool,
    effects: Vec<Effect>,
}

fn library_file(paths: &Paths) -> PathBuf {
    paths.cache.join("juegos.json")
}

/// Eklypse no se ha abierto nunca en este equipo. La 0.2 no guardaba los ajustes hasta que
/// se tocaban, pero sí los juegos.
pub fn never_opened(paths: &Paths) -> bool {
    Store::new(&paths.config).is_empty() && !library_file(paths).exists()
}

impl Brain {
    pub fn new(paths: Paths, locale: String) -> Self {
        let store = Store::new(&paths.config);
        let mut settings = store.load_settings();
        settings.language.apply(&locale);
        let before = settings.clone();
        let upgraded = settings.move_to(eklypse_core::news::VERSION, never_opened(&paths));
        if let Some(version) = &upgraded {
            log::info!("se viene de la versión {version}");
            if let Err(e) = store.snapshot(version) {
                log::error!("no se pudo hacer la copia de seguridad: {e}");
            }
        }
        if settings != before
            && let Err(e) = store.save_settings(&settings)
        {
            log::error!("no se pudo guardar la configuración: {e}");
        }
        let profiles = store.load_profiles();
        let known: Vec<Game> = std::fs::read(library_file(&paths))
            .ok()
            .and_then(|data| serde_json::from_slice(&data).ok())
            .unwrap_or_default();
        let library = Library::new(known, &settings.manual);
        let mut brain = Self {
            paths,
            store,
            settings,
            profiles,
            library,
            locale,
            dismissed: HashSet::new(),
            small: (0, 0),
            session: None,
            desktop: false,
            window_open: false,
            recorder_busy: false,
            effects: Vec::new(),
        };
        brain.effects.extend(upgraded.map(|_| Effect::Upgraded));
        brain.push_hotkeys();
        brain.effects.push(Effect::Tray);
        if brain.settings.autostart {
            // Por si ahora se abre desde otra carpeta: Windows seguiría arrancando la vieja.
            brain.effects.push(Effect::Autostart(true));
        }
        brain.scan(true);
        if brain.settings.desktop {
            let now = brain.profile().capture.automatic;
            brain.start_desktop(now);
        }
        brain
    }

    /// Encargos pendientes desde la última vez.
    pub fn take(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// ¿Ya se sabe que este ejecutable no es un juego? Evita leer el disco en
    /// cada Alt+Tab entre programas corrientes.
    pub fn dismissed(&self, exe: &Path) -> bool {
        self.dismissed.contains(exe)
    }

    pub fn handle(&mut self, input: Input) {
        match input {
            Input::Focus(seen) => self.focus(seen),
            Input::GameClosed(pid) => {
                if self.session.as_ref().is_some_and(|s| s.pid == pid) {
                    self.end_session();
                }
            }
            Input::Do(action) => self.act(action),
            Input::FromRecorder(report) => self.report(report),
            Input::RecorderGone => self.recorder_gone(),
            Input::FromWindow(request) => self.request(request),
            Input::Window(open) => self.window(open),
            Input::Library(reply) => self.library_reply(reply),
            Input::HotkeysTaken(keys) => {
                let names = keys.iter().map(ToString::to_string).collect();
                self.tell_window(Event::Notice(Notice::HotkeysTaken(names)));
            }
            Input::Shot(ShotReply::Saved(shot)) => self.saved(*shot),
            Input::Shot(ShotReply::Failed(problem)) => self.trouble(problem),
            Input::UpdateFailed => {
                self.trouble(Problem::NoUpdate);
                // Se había dejado todo para hacer el cambio.
                match self.settings.desktop {
                    true => self.set_desktop(true),
                    false => self.effects.push(Effect::LookAgain(Duration::ZERO)),
                }
            }
            Input::Quit => {
                self.end_session();
                self.effects.push(Effect::Quit);
            }
        }
    }

    // --- Consultas para la bandeja -----------------------------------------

    pub fn phase(&self) -> Phase {
        self.session.as_ref().map_or(Phase::Idle, |s| s.phase)
    }

    /// Quedan encargos sin recoger.
    pub fn has_work(&self) -> bool {
        !self.effects.is_empty()
    }

    pub fn game_window(&self) -> u64 {
        self.session.as_ref().map_or(0, |s| s.window)
    }

    pub fn game(&self) -> Option<&Game> {
        self.session.as_ref().map(|s| &s.game)
    }

    /// Se está grabando todo el escritorio.
    pub fn desktop(&self) -> bool {
        self.desktop
    }

    pub fn recording(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.recording)
    }

    pub fn hotkeys(&self) -> &Hotkeys {
        &self.profile().hotkeys
    }

    /// Color de lo que se pinta fuera de la ventana.
    pub fn colors(&self) -> CoverColors {
        let game = self.session.as_ref().and_then(|s| s.game.colors);
        self.profile().look.colors(game, self.settings.last_colors, None)
    }

    /// Recuerda los colores de la última carátula, por si luego no hay ninguna.
    fn seen(&mut self, colors: CoverColors) {
        if self.settings.last_colors != Some(colors) {
            self.settings.last_colors = Some(colors);
            self.written(self.store.save_settings(&self.settings));
            self.push_snapshot();
        }
    }

    /// Los atajos que valen ahora. El de las capturas de pantalla, salvo que se pida otra
    /// cosa, solo se le quita a los demás programas mientras hay un juego.
    fn push_hotkeys(&mut self) {
        let mut hotkeys = self.profile().hotkeys.clone();
        if !self.can_shoot() {
            hotkeys.shot = None;
        }
        self.effects.push(Effect::Hotkeys(Some(hotkeys)));
    }

    fn can_shoot(&self) -> bool {
        self.profile().shots.anywhere || self.session.is_some()
    }

    // --- Perfiles -----------------------------------------------------------

    /// El perfil en uso: el que pide el juego o el elegido.
    fn profile(&self) -> &Profile {
        let wanted = self
            .session
            .as_ref()
            .and_then(|s| self.settings.prefs(&s.game.id).profile)
            .unwrap_or_else(|| self.settings.active_profile.clone());
        // `load_profiles` garantiza que siempre hay al menos uno.
        self.profiles.iter().find(|p| p.id == wanted).unwrap_or(&self.profiles[0])
    }

    fn seconds(&self) -> u32 {
        let chosen = self.session.as_ref().and_then(|s| self.settings.prefs(&s.game.id).seconds);
        chosen.unwrap_or(self.profile().capture.seconds)
    }

    // --- Juego en primer plano ----------------------------------------------

    fn focus(&mut self, seen: Option<Sighting>) {
        if self.desktop {
            // El juego que haya delante no cambia lo que se graba, pero se cuenta: solo
            // entonces se enseñan las teclas.
            let game = seen.filter(big_enough).and_then(|seen| self.recognize(&seen));
            if let Some(game) = &game {
                self.remember(game);
            }
            return self.set_front(game.is_some());
        }
        let Some(seen) = seen else { return self.set_front(false) };
        if let Some(session) = &self.session
            && session.pid == seen.pid
        {
            let same = session.window == seen.window;
            if !same && big_enough(&seen) {
                // El juego ha pasado de su ventana de carga a la definitiva.
                self.set_window(seen.window);
            }
            return self.set_front(true);
        }
        let Some(game) = self.recognize(&seen) else { return self.set_front(false) };
        if !big_enough(&seen) {
            let looks = if self.small.0 == seen.window { self.small.1 + 1 } else { 1 };
            self.small = (seen.window, looks);
            if looks < PATIENCE || seen.size.0 < 160 || seen.size.1 < 120 {
                if looks < PATIENCE {
                    self.effects.push(Effect::LookAgain(LOOK_AGAIN));
                }
                return self.set_front(false);
            }
        }
        self.remember(&game);
        self.start_session(game, &seen);
    }

    /// ¿Qué juego es? Si no es ninguno, se apunta para no volver a mirarlo.
    fn recognize(&mut self, seen: &Sighting) -> Option<Game> {
        let Some(mut game) = self.library.identify(seen) else {
            // Java puede ser cualquier cosa: depende del título de cada ventana.
            if !seen.exe.file_stem().is_some_and(|s| s.eq_ignore_ascii_case("javaw")) {
                self.dismissed.insert(seen.exe.clone());
            }
            return None;
        };
        self.settings.apply(&mut game);
        Some(game)
    }

    fn set_window(&mut self, window: u64) {
        if let Some(session) = &mut self.session {
            session.window = window;
        }
        if self.recorder_busy {
            self.send_job();
        }
    }

    fn set_front(&mut self, front: bool) {
        let Some(session) = &mut self.session else { return };
        if !front && !self.desktop {
            // Si alguna vez Windows no avisara de la vuelta al juego, la captura se
            // quedaría parada sin que nadie lo notase. Mirarlo no cuesta nada.
            self.effects.push(Effect::LookAgain(LOOK_AGAIN));
        }
        if std::mem::replace(&mut session.front, front) == front {
            return;
        }
        if self.recorder_busy {
            self.effects.push(Effect::Recorder(Order::Foreground(front)));
        }
        self.refresh_phase();
    }

    fn start_session(&mut self, game: Game, seen: &Sighting) {
        self.end_session();
        let prefs = self.settings.prefs(&game.id);
        if game.colors.is_none() || game.cover.is_none() {
            self.illustrate(vec![game.clone()]);
        }
        self.effects.push(Effect::WatchProcess(seen.pid));
        let colors = game.colors;
        self.session = Some(Session::new(game, seen.window, seen.pid));
        if let Some(colors) = colors {
            self.seen(colors);
        }
        // El perfil puede cambiar con el juego, y sus atajos con él.
        if prefs.profile.is_some() {
            self.profile_changed();
        } else {
            self.push_hotkeys();
        }
        self.begin(prefs.capture.unwrap_or(self.profile().capture.automatic));
    }

    /// Empieza a capturar, o se queda en pausa hasta que se pida.
    fn begin(&mut self, now: bool) {
        if now {
            self.send_job();
        } else if let Some(session) = &mut self.session {
            session.paused = true;
        }
        self.refresh_phase();
    }

    /// Cambia entre grabar el juego y grabar todo el escritorio.
    fn set_desktop(&mut self, on: bool) {
        if self.desktop == on {
            return;
        }
        self.end_session();
        if on {
            return self.start_desktop(true);
        }
        self.desktop = false;
        // Puede haber un juego delante ahora mismo.
        self.effects.push(Effect::LookAgain(Duration::ZERO));
        self.changed();
    }

    fn start_desktop(&mut self, now: bool) {
        self.desktop = true;
        let game = Game::desktop();
        // El fondo de pantalla hace de carátula, y puede no ser el de la última vez.
        self.illustrate(vec![game.clone()]);
        self.session = Some(Session { front: false, ..Session::new(game, 0, 0) });
        self.push_hotkeys();
        self.begin(now);
    }

    fn end_session(&mut self) {
        if self.session.is_none() {
            return;
        }
        let own_profile = self.game().is_some_and(|g| self.settings.prefs(&g.id).profile.is_some());
        self.session = None;
        if std::mem::take(&mut self.recorder_busy) {
            self.effects.push(Effect::Recorder(Order::Stop));
        }
        if own_profile {
            self.profile_changed();
        } else {
            self.push_hotkeys();
        }
        self.changed();
    }

    fn send_job(&mut self) {
        let Some(session) = &self.session else { return };
        let profile = self.profile();
        let root = profile.storage.folder.clone().unwrap_or_else(Paths::default_clips);
        let mut capture = profile.capture.clone();
        capture.seconds = self.seconds();
        let audio = profile.audio.now(self.desktop);
        let job = Job {
            window: session.window,
            pid: session.pid,
            game_id: session.game.id.clone(),
            game: session.game.name.clone(),
            profile: profile.name.clone(),
            lang: Lang::current(),
            capture,
            audio,
            controls: profile.controls.clone(),
            accent: self.colors().accent,
            folder: clip::folder_for(&root, profile.storage.by_game, &session.game.name),
            template: profile.storage.template.clone(),
            cache: self.paths.cache.clone(),
        };
        let (front, paused, watched) = (session.front, session.paused, self.window_open);
        let mut orders = vec![Order::Start(Box::new(job))];
        // Solo hay que contar lo que se aparta de lo normal.
        orders.extend((!front).then_some(Order::Foreground(false)));
        orders.extend(paused.then_some(Order::Paused(true)));
        orders.extend(watched.then_some(Order::Watch(true)));
        self.effects.extend(orders.into_iter().map(Effect::Recorder));
        self.recorder_busy = true;
    }

    // --- Acciones -------------------------------------------------------------

    fn act(&mut self, action: Action) {
        match action {
            Action::Open => {
                if self.window_open {
                    self.tell_window(Event::Focus);
                } else {
                    self.effects.push(Effect::OpenWindow);
                }
            }
            Action::Save => {
                if self.recorder_busy {
                    self.effects.push(Effect::Recorder(Order::Save));
                } else {
                    self.trouble(Problem::NothingToSave);
                }
            }
            Action::Pause => {
                if let Some(paused) = self.session.as_ref().map(|s| s.paused) {
                    self.set_paused(!paused);
                    let title = if paused { T::AlertResumed } else { T::AlertPaused };
                    self.alert(title.s().into(), self.game_name(), Tone::Info);
                }
            }
            Action::Record => self.set_recording(!self.recording()),
            Action::Shot => self.shoot(),
        }
    }

    /// Una captura de pantalla: del juego si está delante, o de la pantalla entera si se
    /// graba el escritorio o se ha pedido que valga para todo.
    fn shoot(&mut self) {
        let profile = self.profile();
        let front = self.session.as_ref().filter(|s| s.front && !self.desktop);
        let (window, game) = match front {
            Some(session) => (session.window, session.game.clone()),
            None if self.desktop || profile.shots.anywhere => (0, Game::desktop()),
            None => return self.trouble(Problem::NoShot),
        };
        let root = profile.storage.folder.clone().unwrap_or_else(Paths::default_clips);
        let shot = Shot {
            window,
            folder: clip::folder_for(&root, profile.storage.by_game, &game.name),
            game_id: game.id,
            game: game.name,
            profile: profile.name.clone(),
            template: profile.storage.template.clone(),
        };
        self.effects.push(Effect::Shot(Box::new(shot)));
    }

    fn set_paused(&mut self, paused: bool) {
        let Some(session) = &mut self.session else { return };
        session.paused = paused;
        session.problem = None;
        if self.recorder_busy {
            self.effects.push(Effect::Recorder(Order::Paused(paused)));
        } else if !paused {
            self.send_job();
        }
        self.refresh_phase();
    }

    fn set_recording(&mut self, on: bool) {
        if self.session.is_none() {
            return self.trouble(Problem::NothingToSave);
        }
        if on && self.session.as_ref().is_some_and(|s| s.paused) {
            self.set_paused(false);
        }
        if self.recorder_busy {
            self.effects.push(Effect::Recorder(Order::Record(on)));
        }
    }

    // --- Grabador ---------------------------------------------------------------

    fn report(&mut self, report: Report) {
        match report {
            Report::Live(video) => {
                let Some(session) = &mut self.session else { return };
                session.video = Some(video);
                session.problem = None;
                session.crashes = 0;
                if !std::mem::replace(&mut session.greeted, true) {
                    let detail = match self.hotkeys().save {
                        Some(key) => {
                            T::AlertReadyHint.with(&[&key, &clip::duration(self.seconds() as f32)])
                        }
                        None => self.game_name(),
                    };
                    self.alert(T::AlertReady.s().into(), detail, Tone::Info);
                }
                self.refresh_phase();
            }
            Report::Buffer(buffer) => {
                let Some(session) = &mut self.session else { return };
                session.buffer = buffer;
                self.push_status();
            }
            Report::Recording(on) => {
                let Some(session) = &mut self.session else { return };
                session.recording = on;
                if !on {
                    session.buffer.recording = None;
                }
                if on {
                    self.alert(T::AlertRecording.s().into(), self.game_name(), Tone::Info);
                }
                self.changed();
            }
            Report::Saved(clip) => self.saved(*clip),
            Report::Trouble(problem) => self.trouble(problem),
            Report::Failed(problem) => {
                if let Some(session) = &mut self.session {
                    session.problem = Some(problem);
                    session.phase = Phase::Failed;
                }
                if std::mem::take(&mut self.recorder_busy) {
                    self.effects.push(Effect::Recorder(Order::Stop));
                }
                self.trouble(problem);
                self.changed();
            }
        }
    }

    fn saved(&mut self, clip: SavedClip) {
        let title = if clip.recording { T::AlertRecorded } else { T::AlertSaved };
        let detail = if clip.copy.is_some() { T::AlertClipTwice } else { T::AlertClipOf };
        if clip.shot {
            self.alert(T::ShotSaved.s().into(), clip.game.clone(), Tone::Saved);
        } else {
            let detail = detail.with(&[&clip::duration(clip.seconds), &clip.game]);
            self.alert(title.s().into(), detail, Tone::Saved);
        }
        self.tell_window(Event::Saved(Box::new(clip)));
    }

    fn trouble(&mut self, problem: Problem) {
        let (what, fix) = problem.explain();
        self.alert(what.into(), fix.into(), Tone::Problem);
        self.tell_window(Event::Notice(Notice::Problem(problem)));
    }

    fn recorder_gone(&mut self) {
        // Si se le había mandado parar, es lo esperado.
        if !std::mem::take(&mut self.recorder_busy) {
            return;
        }
        let Some(session) = &mut self.session else { return };
        session.crashes += 1;
        session.recording = false;
        session.video = None;
        session.buffer = BufferStatus::default();
        if session.crashes < MAX_CRASHES {
            log::warn!("el grabador se ha cerrado solo; intento {}", session.crashes + 1);
            self.send_job();
            self.refresh_phase();
        } else {
            session.phase = Phase::Failed;
            session.problem = Some(Problem::Unexpected);
            self.trouble(Problem::Unexpected);
            self.changed();
        }
    }

    // --- Ventana ------------------------------------------------------------------

    fn window(&mut self, open: bool) {
        self.window_open = open;
        if open {
            self.push_snapshot();
        } else {
            // Se ha podido cerrar mientras elegía un atajo.
            self.push_hotkeys();
        }
        if self.recorder_busy {
            self.effects.push(Effect::Recorder(Order::Watch(open)));
        }
    }

    fn request(&mut self, request: Request) {
        match request {
            Request::SaveClip => self.act(Action::Save),
            Request::TakeShot => self.act(Action::Shot),
            Request::Seen(colors) => self.seen(colors),
            Request::Update => {
                self.end_session();
                self.effects.push(Effect::Update);
            }
            Request::SetPaused(paused) => self.set_paused(paused),
            Request::SetRecording(on) => self.set_recording(on),
            Request::SetDesktop(on) => self.set_desktop(on),
            Request::PutProfile(mut profile) => {
                profile.sanitize();
                if profile.id.is_empty() {
                    profile.id = Store::free_id(&profile.name, &self.profiles);
                }
                self.written(self.store.save_profile(&profile));
                match self.profiles.iter_mut().find(|p| p.id == profile.id) {
                    Some(old) => *old = *profile,
                    None => self.profiles.push(*profile),
                }
                self.profile_changed();
                self.push_snapshot();
            }
            Request::DeleteProfile(id) => {
                // Siempre queda uno.
                if self.profiles.len() > 1 && self.profiles.iter().any(|p| p.id == id) {
                    self.written(self.store.delete_profile(&id));
                    self.profiles.retain(|p| p.id != id);
                    if self.settings.active_profile == id {
                        self.settings.active_profile = self.profiles[0].id.clone();
                        self.written(self.store.save_settings(&self.settings));
                    }
                    self.profile_changed();
                }
                self.push_snapshot();
            }
            Request::ActivateProfile(id) => {
                if let Some(profile) = self.profiles.iter().find(|p| p.id == id) {
                    let name = profile.name.clone();
                    self.settings.active_profile = id;
                    self.written(self.store.save_settings(&self.settings));
                    self.profile_changed();
                    self.push_snapshot();
                    self.tell_window(Event::Notice(Notice::ProfileActivated(name)));
                }
            }
            Request::PutSettings(settings) => self.put_settings(*settings),
            Request::Rescan => self.scan(true),
            Request::PreviewAlert => {
                let (title, detail) = (T::AlertPreview.s().into(), T::AlertPreviewHint.s().into());
                self.alert(title, detail, Tone::Saved);
            }
            Request::SuspendHotkeys(off) => {
                if off {
                    self.effects.push(Effect::Hotkeys(None));
                } else {
                    self.push_hotkeys();
                }
            }
            Request::Quit => self.handle(Input::Quit),
        }
    }

    fn put_settings(&mut self, settings: Settings) {
        let old = std::mem::replace(&mut self.settings, settings);
        self.written(self.store.save_settings(&self.settings));
        if old.autostart != self.settings.autostart {
            self.effects.push(Effect::Autostart(self.settings.autostart));
        }
        if old.language != self.settings.language {
            self.settings.language.apply(&self.locale);
            self.effects.push(Effect::Tray);
        }
        if old.manual != self.settings.manual {
            let found = self.stored_games();
            self.library = Library::new(found, &self.settings.manual);
            self.dismissed.clear();
            self.illustrate(self.settings.manual.clone());
        }
        if !old.online_covers && self.settings.online_covers {
            self.scan(false);
        }
        if let Some(session) = &mut self.session {
            // Desde el original: puede haberse quitado un nombre propio.
            let id = &session.game.id;
            if let Some(base) = self.library.games().iter().find(|g| g.id == *id) {
                session.game = base.clone();
            }
            self.settings.apply(&mut session.game);
        }
        if old.games != self.settings.games {
            self.profile_changed();
        }
        // Lo que se elige para siempre vale desde ya.
        if self.settings.desktop != old.desktop {
            self.set_desktop(self.settings.desktop);
        }
        self.push_snapshot();
    }

    /// Reenvía al grabador lo que dependa del perfil. Él decide si puede seguir
    /// como está o tiene que volver a empezar.
    fn profile_changed(&mut self) {
        self.push_hotkeys();
        if self.recorder_busy {
            self.send_job();
        }
        self.changed();
    }

    // --- Biblioteca -----------------------------------------------------------------

    fn stored_games(&self) -> Vec<Game> {
        let manual = |g: &&Game| g.origin != Origin::Manual;
        self.library.games().iter().filter(manual).cloned().collect()
    }

    fn scan(&mut self, scan: bool) {
        self.effects.push(Effect::Library(Box::new(LibraryTask {
            scan,
            manual: self.settings.manual.clone(),
            games: self.library.games().to_vec(),
            online: self.settings.online_covers,
        })));
    }

    fn illustrate(&mut self, games: Vec<Game>) {
        self.effects.push(Effect::Library(Box::new(LibraryTask {
            scan: false,
            manual: Vec::new(),
            games,
            online: self.settings.online_covers,
        })));
    }

    /// Un juego que ninguna tienda conoce se queda en la biblioteca.
    fn remember(&mut self, game: &Game) {
        if self.library.games().iter().any(|g| g.id == game.id) {
            return;
        }
        let mut games = self.stored_games();
        games.push(game.clone());
        self.set_library(games);
    }

    fn set_library(&mut self, games: Vec<Game>) {
        self.library = Library::new(games, &self.settings.manual);
        self.dismissed.clear();
        let data = serde_json::to_vec(&self.stored_games()).unwrap_or_default();
        self.written(eklypse_core::store::write_atomic(&library_file(&self.paths), &data));
        self.push_snapshot();
    }

    fn library_reply(&mut self, reply: LibraryReply) {
        let accent = self.colors().accent;
        match reply {
            LibraryReply::Found(games) => self.set_library(games),
            // No es un juego: ni va en la lista ni hace falta recordarlo.
            LibraryReply::Ready(game) if game.is_desktop() => {
                if let Some(session) = self.session.as_mut().filter(|s| s.game.is_desktop()) {
                    session.game = *game;
                    self.changed();
                }
            }
            LibraryReply::Ready(game) => {
                if let Some(manual) = self.settings.manual.iter_mut().find(|g| g.id == game.id) {
                    *manual = (*game).clone();
                    self.written(self.store.save_settings(&self.settings));
                }
                let mut games = self.stored_games();
                match games.iter_mut().find(|g| g.id == game.id) {
                    Some(old) => *old = (*game).clone(),
                    None if game.origin != Origin::Manual => games.push((*game).clone()),
                    None => {}
                }
                let mut colors = None;
                if let Some(session) = &mut self.session
                    && session.game.id == game.id
                {
                    session.game = *game;
                    self.settings.apply(&mut session.game);
                    colors = session.game.colors;
                    self.effects.push(Effect::Tray);
                }
                if let Some(colors) = colors {
                    self.seen(colors);
                }
                self.set_library(games);
            }
        }
        // Las teclas del clip se encienden con el color de la carátula, que puede llegar
        // con la captura ya en marcha.
        if self.recorder_busy && self.profile().controls.any() && self.colors().accent != accent {
            self.send_job();
        }
    }

    // --- Salidas ------------------------------------------------------------------------

    fn game_name(&self) -> String {
        self.game().map(|g| g.name.clone()).unwrap_or_default()
    }

    fn alert(&mut self, title: String, detail: String, tone: Tone) {
        let settings = self.profile().alerts.clone();
        let accent = self.colors().accent;
        let motion = self.profile().motion.clone();
        self.effects.push(Effect::Alert(Alert { title, detail, tone, accent, settings, motion }));
    }

    fn written(&self, result: std::io::Result<()>) {
        if let Err(e) = result {
            log::error!("no se pudo guardar la configuración: {e}");
        }
    }

    fn tell_window(&mut self, event: Event) {
        if self.window_open {
            self.effects.push(Effect::ToWindow(event));
        }
    }

    fn refresh_phase(&mut self) {
        let busy = self.recorder_busy;
        if let Some(session) = &mut self.session {
            session.phase = match () {
                () if session.problem.is_some() && !busy => Phase::Failed,
                () if session.paused => Phase::Paused,
                () if !session.front && !self.desktop => Phase::Away,
                () if session.video.is_some() => Phase::Capturing,
                () => Phase::Starting,
            };
        }
        self.changed();
    }

    fn changed(&mut self) {
        self.effects.push(Effect::Tray);
        self.push_status();
    }

    fn status(&self) -> Status {
        let Some(s) = &self.session else {
            let (capacity, desktop) = (self.seconds(), self.desktop);
            return Status { capacity, desktop, ..Status::default() };
        };
        Status {
            phase: s.phase,
            game: Some(s.game.clone()),
            desktop: self.desktop,
            pid: s.pid,
            capacity: self.seconds(),
            buffer: s.buffer.clone(),
            video: s.video.clone(),
            problem: s.problem,
        }
    }

    fn push_status(&mut self) {
        self.tell_window(Event::Status(Box::new(self.status())));
    }

    fn push_snapshot(&mut self) {
        let mut games = self.library.games().to_vec();
        games.iter_mut().for_each(|g| self.settings.apply(g));
        self.tell_window(Event::Snapshot(Box::new(Snapshot {
            settings: self.settings.clone(),
            profiles: self.profiles.clone(),
            games,
            status: self.status(),
        })));
    }
}

fn big_enough(seen: &Sighting) -> bool {
    seen.size.0 >= MIN_SIZE.0 && seen.size.1 >= MIN_SIZE.1
}

#[cfg(test)]
mod tests {
    use eklypse_core::profile::Codec;
    use eklypse_core::settings::GamePrefs;

    use super::*;

    struct Bench {
        brain: Brain,
        root: std::path::PathBuf,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    impl Bench {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("ek-cerebro-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let mut brain = Brain::new(Paths::under(&root), "es-ES".into());
            let hades = Game {
                dir: Some(r"D:\Juegos\Hades II".into()),
                cover: Some("x.jpg".into()),
                colors: Some(CoverColors::TOTALITY),
                ..Game::new(Origin::Steam, "1145350", "Hades II")
            };
            brain.handle(Input::Library(LibraryReply::Found(vec![hades])));
            brain.take();
            Self { brain, root }
        }

        fn send(&mut self, input: Input) -> Vec<Effect> {
            self.brain.handle(input);
            self.brain.take()
        }

        fn orders(&mut self, input: Input) -> Vec<Order> {
            let only = |e| if let Effect::Recorder(o) = e { Some(o) } else { None };
            self.send(input).into_iter().filter_map(only).collect()
        }
    }

    fn hades(size: (u32, u32)) -> Input {
        Input::Focus(Some(Sighting {
            window: 7,
            pid: 70,
            exe: r"D:\Juegos\Hades II\Ship\Hades2.exe".into(),
            size,
            ..Sighting::default()
        }))
    }

    fn notepad() -> Input {
        Input::Focus(Some(Sighting {
            window: 9,
            pid: 90,
            exe: r"C:\Windows\notepad.exe".into(),
            size: (800, 600),
            ..Sighting::default()
        }))
    }

    fn live() -> Input {
        Input::FromRecorder(Report::Live(VideoInfo {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: Codec::H264,
            encoder: "Prueba".into(),
            on_disk: false,
        }))
    }

    #[test]
    fn de_abrir_el_juego_a_cerrarlo() {
        let mut b = Bench::new("ciclo");
        assert!(b.orders(notepad()).is_empty());
        assert_eq!(b.brain.phase(), Phase::Idle);
        assert!(b.brain.dismissed(Path::new(r"C:\Windows\notepad.exe")));

        // Primero una pantalla de carga: se espera a la de verdad.
        let effects = b.send(hades((300, 200)));
        assert!(effects.contains(&Effect::LookAgain(LOOK_AGAIN)));
        let effects = b.send(hades((1920, 1080)));
        assert!(effects.contains(&Effect::WatchProcess(70)));
        let job = effects.iter().find_map(|e| match e {
            Effect::Recorder(Order::Start(job)) => Some(job),
            _ => None,
        });
        assert_eq!(job.unwrap().game, "Hades II");
        assert!(job.unwrap().folder.ends_with("Hades II"));
        assert_eq!(b.brain.phase(), Phase::Starting);

        let alerts = |e: &[Effect]| e.iter().filter(|e| matches!(e, Effect::Alert(_))).count();
        assert_eq!(alerts(&b.send(live())), 1);
        assert_eq!(alerts(&b.send(live())), 0, "solo saluda una vez");
        assert_eq!(b.brain.phase(), Phase::Capturing);

        assert_eq!(b.orders(notepad()), [Order::Foreground(false)]);
        assert_eq!(b.brain.phase(), Phase::Away);
        assert!(b.orders(notepad()).is_empty(), "no se repite");
        // Mientras no esté delante se sigue mirando, aunque Windows no avise.
        assert_eq!(b.send(notepad()), [Effect::LookAgain(LOOK_AGAIN)]);
        assert_eq!(b.orders(hades((1920, 1080))), [Order::Foreground(true)]);

        assert_eq!(b.orders(Input::GameClosed(70)), [Order::Stop]);
        assert_eq!(b.brain.phase(), Phase::Idle);
        assert!(b.send(Input::RecorderGone).is_empty());
    }

    #[test]
    fn capturas_de_pantalla() {
        let mut b = Bench::new("capturas");
        let keys = |effects: &[Effect]| {
            let last = effects.iter().rev().find_map(|e| match e {
                Effect::Hotkeys(Some(keys)) => Some(keys.shot.is_some()),
                _ => None,
            });
            last.expect("los atajos no han cambiado")
        };
        let shot = |effects: Vec<Effect>| {
            let only = |e| if let Effect::Shot(shot) = e { Some(*shot) } else { None };
            effects.into_iter().find_map(only)
        };
        let close = |b: &mut Bench| b.send(Input::GameClosed(70));
        assert_eq!(shot(b.send(Input::Do(Action::Shot))), None, "sin juego, nada");
        assert!(keys(&b.send(hades((1920, 1080)))));
        let taken = shot(b.send(Input::Do(Action::Shot))).unwrap();
        assert_eq!((taken.window, &*taken.game), (7, "Hades II"));
        b.send(notepad());
        assert_eq!(shot(b.send(Input::Do(Action::Shot))), None, "saldría lo que hay delante");
        assert!(!keys(&close(&mut b)), "sin juego, las teclas son de quien las quiera");

        let mut profile = b.brain.profiles[0].clone();
        profile.shots.anywhere = true;
        assert!(keys(&b.send(Input::FromWindow(Request::PutProfile(Box::new(profile))))));
        let taken = shot(b.send(Input::Do(Action::Shot))).unwrap();
        assert_eq!((taken.window, &*taken.game), (0, T::Desktop.s()));
        b.send(hades((1920, 1080)));
        assert!(keys(&close(&mut b)));
    }

    #[test]
    fn los_ultimos_colores_se_recuerdan() {
        let mut b = Bench::new("colores");
        let blue = CoverColors::from_single(Rgb(10, 60, 200));
        b.send(Input::FromWindow(Request::Seen(blue)));
        let again = Brain::new(b.brain.paths.clone(), "es-ES".into());
        assert_eq!(again.settings.last_colors, Some(blue));
        b.send(hades((1920, 1080)));
        assert_eq!(b.brain.settings.last_colors, Some(CoverColors::TOTALITY));
    }

    #[test]
    fn al_actualizar_se_guarda_una_copia_y_hay_novedades() {
        let root = std::env::temp_dir().join(format!("ek-cerebro-sube-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = root.join("profiles").join("principal");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(root.join("settings.toml"), "autostart = false\n").unwrap();
        let old = "name = \"Mío\"\n[audio]\nothers = false\n[storage]\nfolder = \"D:/Clips\"\n";
        std::fs::write(profile.join("profile.toml"), old).unwrap();
        let mut b = Bench { brain: Brain::new(Paths::under(&root), "es-ES".into()), root };
        assert!(b.brain.take().contains(&Effect::Upgraded));
        assert!(b.brain.settings.news && b.brain.settings.came_from == "0.2.0");
        let mine = b.brain.profile();
        assert_eq!(mine.storage.folder.as_deref(), Some(Path::new("D:/Clips")));
        assert!(mine.audio.others);
        let kept = b.root.join("backups/0.2.0/profiles/principal/profile.toml");
        assert_eq!(std::fs::read_to_string(kept).unwrap(), old);
        assert!(
            !Brain::new(b.brain.paths.clone(), "es-ES".into()).take().contains(&Effect::Upgraded)
        );
    }

    #[test]
    fn guardar_pausar_y_grabar() {
        let mut b = Bench::new("acciones");
        let effects = b.send(Input::Do(Action::Save));
        assert!(matches!(&effects[..], [Effect::Alert(a)] if a.tone == Tone::Problem));

        b.send(hades((1920, 1080)));
        b.send(live());
        assert_eq!(b.orders(Input::Do(Action::Save)), [Order::Save]);
        assert_eq!(b.orders(Input::Do(Action::Pause)), [Order::Paused(true)]);
        assert_eq!(b.brain.phase(), Phase::Paused);
        // Grabar saca de la pausa.
        let orders = b.orders(Input::Do(Action::Record));
        assert_eq!(orders, [Order::Paused(false), Order::Record(true)]);
        b.send(Input::FromRecorder(Report::Recording(true)));
        assert_eq!(b.orders(Input::Do(Action::Record)), [Order::Record(false)]);
    }

    #[test]
    fn si_el_grabador_se_cae_se_reintenta_con_limite() {
        let mut b = Bench::new("caidas");
        b.send(hades((1920, 1080)));
        for _ in 1..MAX_CRASHES {
            let orders = b.orders(Input::RecorderGone);
            assert!(matches!(orders[..], [Order::Start(_)]));
        }
        assert!(b.orders(Input::RecorderGone).is_empty());
        assert_eq!(b.brain.phase(), Phase::Failed);
        // La persona puede volver a intentarlo.
        assert!(matches!(
            b.orders(Input::FromWindow(Request::SetPaused(false)))[..],
            [Order::Start(_)]
        ));
        assert_eq!(b.brain.phase(), Phase::Starting);
    }

    #[test]
    fn ajustes_por_juego() {
        let mut b = Bench::new("por-juego");
        let mut other =
            Profile { name: "Competitivo".into(), id: String::new(), ..Profile::default() };
        other.capture.seconds = 15;
        b.send(Input::FromWindow(Request::PutProfile(Box::new(other))));
        assert!(b.brain.profiles.iter().any(|p| p.id == "competitivo"));

        let mut settings = b.brain.settings.clone();
        let prefs = GamePrefs { profile: Some("competitivo".into()), ..GamePrefs::default() };
        settings.set_prefs("steam-1145350", prefs);
        b.send(Input::FromWindow(Request::PutSettings(Box::new(settings.clone()))));
        let orders = b.orders(hades((1920, 1080)));
        let Some(Order::Start(job)) = orders.last() else { panic!("{orders:?}") };
        assert_eq!((job.profile.as_str(), job.capture.seconds), ("Competitivo", 15));
        b.send(Input::GameClosed(70));

        let prefs = GamePrefs { capture: Some(false), ..GamePrefs::default() };
        settings.set_prefs("steam-1145350", prefs);
        b.send(Input::FromWindow(Request::PutSettings(Box::new(settings))));
        assert!(b.orders(hades((1920, 1080))).is_empty(), "este juego no se captura");
        assert_eq!(b.brain.phase(), Phase::Paused);
        assert!(matches!(b.orders(Input::Do(Action::Pause))[..], [Order::Start(_)]));
    }

    #[test]
    fn los_controles_toman_el_color_de_la_caratula() {
        let mut b = Bench::new("controles");
        let red = CoverColors { accent: Rgb(200, 30, 40), ..CoverColors::TOTALITY };
        let mut game = b.brain.library.games()[0].clone();
        game.colors = Some(red);
        let cover = |game: &Game| Input::Library(LibraryReply::Ready(Box::new(game.clone())));

        b.send(hades((1920, 1080)));
        b.send(live());
        assert!(b.orders(cover(&game)).is_empty(), "sin controles da igual");

        let mut profile = b.brain.profiles[0].clone();
        profile.controls.show = true;
        let orders = b.orders(Input::FromWindow(Request::PutProfile(Box::new(profile))));
        let [Order::Start(job)] = &orders[..] else { panic!("{orders:?}") };
        assert!(job.controls.any() && !job.controls.twice());
        assert_eq!(job.accent, red.accent);

        game.colors = Some(CoverColors::TOTALITY);
        let orders = b.orders(cover(&game));
        let [Order::Start(job)] = &orders[..] else { panic!("{orders:?}") };
        assert_eq!(job.accent, CoverColors::TOTALITY.accent);
        assert!(b.orders(cover(&game)).is_empty(), "el mismo color no molesta al grabador");
    }

    #[test]
    fn dos_clips_un_solo_aviso() {
        let mut b = Bench::new("dos-clips");
        let clip = SavedClip {
            path: "a.mp4".into(),
            game: "Hades II".into(),
            seconds: 30.0,
            bytes: 1,
            recording: false,
            shot: false,
            copy: Some("a (con controles).mp4".into()),
        };
        let effects = b.send(Input::FromRecorder(Report::Saved(Box::new(clip))));
        let [Effect::Alert(alert)] = &effects[..] else { panic!("{effects:?}") };
        assert!(alert.detail.contains("con y sin controles"), "{}", alert.detail);
    }

    #[test]
    fn todo_el_escritorio_hasta_que_se_cierre() {
        let mut b = Bench::new("escritorio");
        b.send(hades((1920, 1080)));
        let desktop = |on| Input::FromWindow(Request::SetDesktop(on));
        let orders = b.orders(desktop(true));
        let [Order::Stop, Order::Start(job), Order::Foreground(false)] = &orders[..] else {
            panic!("{orders:?}")
        };
        assert!(job.is_desktop() && job.game == T::Desktop.s());
        assert!(!job.audio.game && job.audio.others, "se oye el equipo, no un juego");
        b.send(live());
        assert_eq!(b.brain.phase(), Phase::Capturing);

        // Los juegos van y vienen sin que cambie lo que se graba.
        assert_eq!(b.orders(hades((1920, 1080))), [Order::Foreground(true)]);
        assert!(b.orders(Input::GameClosed(70)).is_empty());
        assert_eq!(b.send(notepad()), [Effect::Recorder(Order::Foreground(false)), Effect::Tray]);
        assert_eq!(b.brain.phase(), Phase::Capturing, "nunca está en segundo plano");
        assert!(b.orders(desktop(true)).is_empty(), "ya estaba");

        // El fondo de pantalla llega como una carátula, pero no es un juego más.
        let picture = Game { cover: Some("fondo.jpg".into()), ..Game::desktop() };
        b.send(Input::Library(LibraryReply::Ready(Box::new(picture))));
        assert!(b.brain.game().unwrap().cover.is_some());
        assert_eq!(b.brain.library.games().len(), 1);

        let effects = b.send(desktop(false));
        assert!(effects.contains(&Effect::Recorder(Order::Stop)));
        assert!(effects.contains(&Effect::LookAgain(Duration::ZERO)));
        assert_eq!(b.brain.phase(), Phase::Idle);
        assert!(matches!(b.orders(hades((1920, 1080)))[..], [Order::Start(_)]));

        b.send(desktop(true));
        let again = Brain::new(b.brain.paths.clone(), "es-ES".into());
        assert!(!again.desktop(), "al volver a abrirlo, otra vez los juegos");
    }

    #[test]
    fn el_arranque_con_windows_sigue_al_programa() {
        let mut b = Bench::new("arranque");
        let opens = |b: &Bench| Brain::new(b.brain.paths.clone(), "es-ES".into()).take();
        let is = |e: &Effect| matches!(e, Effect::Autostart(_));
        assert!(!opens(&b).iter().any(is), "si no se ha pedido, no se toca");

        let settings = Settings { autostart: true, ..b.brain.settings.clone() };
        let put = Input::FromWindow(Request::PutSettings(Box::new(settings)));
        assert!(b.send(put).contains(&Effect::Autostart(true)));
        assert!(opens(&b).contains(&Effect::Autostart(true)));
    }

    #[test]
    fn todo_el_escritorio_siempre() {
        let mut b = Bench::new("escritorio-fijo");
        let settings = Settings { desktop: true, ..b.brain.settings.clone() };
        let put = |s: &Settings| Input::FromWindow(Request::PutSettings(Box::new(s.clone())));
        assert!(
            matches!(&b.orders(put(&settings))[..], [Order::Start(job), ..] if job.is_desktop())
        );
        let starts = |brain: &mut Brain| {
            let is = |e: &Effect| matches!(e, Effect::Recorder(Order::Start(_)));
            brain.take().iter().any(is)
        };
        let mut again = Brain::new(b.brain.paths.clone(), "es-ES".into());
        assert!(again.desktop() && starts(&mut again));

        // Quitarlo también vale desde ya.
        assert_eq!(b.orders(put(&Settings { desktop: false, ..settings })), [Order::Stop]);
        assert!(!b.brain.desktop());
        let again = Brain::new(b.brain.paths.clone(), "es-ES".into());
        assert!(!again.desktop());
    }

    #[test]
    fn la_ventana_recibe_todo_y_solo_si_esta_abierta() {
        let mut b = Bench::new("ventana");
        b.send(hades((1920, 1080)));
        let quiet = b.send(Input::FromRecorder(Report::Buffer(BufferStatus::default())));
        assert!(quiet.is_empty());
        let effects = b.send(Input::Window(true));
        assert!(matches!(&effects[0], Effect::ToWindow(Event::Snapshot(s)) if s.games.len() == 1));
        assert!(effects.contains(&Effect::Recorder(Order::Watch(true))));
        assert_eq!(b.send(Input::Do(Action::Open)), [Effect::ToWindow(Event::Focus)]);
        b.send(Input::Window(false));
        assert_eq!(b.send(Input::Do(Action::Open)), [Effect::OpenWindow]);
    }

    #[test]
    fn el_ultimo_perfil_no_se_borra() {
        let mut b = Bench::new("borrar");
        let id = b.brain.profiles[0].id.clone();
        b.send(Input::FromWindow(Request::DeleteProfile(id.clone())));
        assert_eq!(b.brain.profiles.len(), 1);
        let extra = Profile { name: "Otro".into(), id: String::new(), ..Profile::default() };
        b.send(Input::FromWindow(Request::PutProfile(Box::new(extra))));
        b.send(Input::FromWindow(Request::DeleteProfile(id)));
        assert_eq!(b.brain.settings.active_profile, "otro");
    }

    #[test]
    fn los_juegos_vistos_se_recuerdan() {
        let mut b = Bench::new("memoria");
        let exe = r"C:\Raros\RobloxPlayerBeta.exe";
        let seen = Sighting {
            window: 1,
            pid: 2,
            exe: exe.into(),
            size: (1280, 720),
            ..Sighting::default()
        };
        let effects = b.send(Input::Focus(Some(seen)));
        assert!(
            effects
                .iter()
                .any(|e| matches!(e, Effect::Library(t) if !t.scan && t.games.len() == 1))
        );
        let again = Brain::new(b.brain.paths.clone(), "es-ES".into());
        assert!(again.library.games().iter().any(|g| g.name == "Roblox"));
    }

    #[test]
    fn un_juego_en_ventana_diminuta_acaba_entrando() {
        let mut b = Bench::new("diminuto");
        for _ in 1..PATIENCE {
            assert!(b.orders(hades((320, 200))).is_empty());
        }
        assert!(matches!(b.orders(hades((320, 200)))[..], [Order::Start(_)]));
    }
}
