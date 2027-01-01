//! Ventana oculta del proceso central: recibe atajos, cambios de foco y clics en
//! la bandeja, y ejecuta lo que decide [`Brain`].
//!
//! No hay ni un temporizador en marcha mientras no pasa nada: el proceso duerme
//! hasta que Windows lo despierta.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::mpsc::{Receiver, Sender, channel};

use eklypse_core::hotkey::Hotkey;
use eklypse_core::profile::Hotkeys;
use eklypse_core::protocol::{Order, Report, Request, Shot, ShotReply};
use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, PCWSTR, w};
use windows_registry::CURRENT_USER;

use super::sound::Player;
use super::tray::{Pick, Tray, View, menu};
use super::{install, instance, locale, overlay};
use crate::brain::{Action, Brain, Effect, Input, LibraryReply, LibraryTask, Tone};
use crate::worker::Worker;

/// Mensajes propios de la ventana.
const INBOX: u32 = WM_APP + 1;
const FOCUS: u32 = WM_APP + 2;
const TRAY: u32 = WM_APP + 3;
/// Otra copia pide que se abra la ventana.
pub const OPEN: u32 = WM_APP + 4;
const GAME_CLOSED: u32 = WM_APP + 5;

/// Clic en el icono de la bandeja; el crate `windows` no trae la constante.
const NIN_SELECT: u32 = WM_USER;

const LOOK: usize = 1;
const GUARD: usize = 2;

const ACTIONS: [Action; 5] =
    [Action::Save, Action::Pause, Action::Record, Action::Open, Action::Shot];

/// Correo de los hilos que escuchan a los procesos hijos. El número distingue a
/// un grabador del siguiente.
enum Mail {
    Recorder(u32, Option<Report>),
    Window(Option<Request>),
    Library(Option<LibraryReply>),
    Shot(Option<ShotReply>),
}

struct Shell {
    window: HWND,
    brain: Brain,
    tray: Tray,
    player: Player,
    outbox: Sender<Mail>,
    inbox: Receiver<Mail>,
    recorder: Option<(u32, Worker)>,
    generation: u32,
    ui: Option<Worker>,
    library: Option<Worker>,
    tasks: VecDeque<LibraryTask>,
    /// Vigilancia del proceso del juego: pid, espera registrada y handle.
    watch: Option<(u32, HANDLE, HANDLE)>,
    explorer_restarted: u32,
    /// Ya hay una versión nueva en su sitio: al acabar hay que abrirla.
    restart: bool,
}

thread_local! {
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

/// Ejecuta algo con el estado, si nadie lo está usando ya.
fn with<T>(f: impl FnOnce(&mut Shell) -> T) -> Option<T> {
    SHELL.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Devuelve si hay que volver a abrir Eklypse, ya en otra versión.
pub fn run(brain: impl FnOnce(String) -> Brain, open: bool) -> anyhow::Result<bool> {
    // SAFETY: preparación estándar de una ventana y su bucle de mensajes, todo
    // en este hilo.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        save_energy();
        let brain = brain(locale());
        let name = HSTRING::from(instance(&brain.paths.config));
        let module = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: module.into(),
            lpszClassName: PCWSTR(name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&class);
        // Normal pero invisible: una «solo de mensajes» no se entera de que el
        // Explorador se ha reiniciado.
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            PCWSTR(name.as_ptr()),
            w!("Eklypse"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )?;
        let (outbox, inbox) = channel();
        let shell = Shell {
            window,
            brain,
            tray: Tray::new(window, TRAY),
            player: Player::default(),
            outbox,
            inbox,
            recorder: None,
            generation: 0,
            ui: None,
            library: None,
            tasks: VecDeque::new(),
            watch: None,
            explorer_restarted: RegisterWindowMessageW(w!("TaskbarCreated")),
            restart: false,
        };
        SHELL.with(|s| *s.borrow_mut() = Some(shell));
        HOOKED.set(window.0 as isize);
        for event in [EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_MINIMIZEEND] {
            SetWinEventHook(event, event, None, Some(on_focus), 0, 0, WINEVENT_OUTOFCONTEXT);
        }
        with(|s| {
            s.perform();
            if open {
                s.feed(Input::Do(Action::Open));
            }
            s.look();
        });

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        overlay::hide();
        // Fuera del `RefCell` antes de soltarlo: cerrar ventanas envía mensajes.
        let shell = SHELL.with(|s| s.borrow_mut().take());
        let restart = shell.as_ref().is_some_and(|s| s.restart);
        if let Some(shell) = shell {
            shell.finish();
        }
        // Sin esto, la copia que se abra a continuación creería que sigue en marcha.
        let _ = DestroyWindow(window);
        Ok(restart)
    }
}

/// Pide a Windows que trate este proceso como trabajo de fondo: núcleos
/// eficientes y frecuencia baja. El grabador es otro proceso y no se ve afectado.
fn save_energy() {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
    };
    // SAFETY: la estructura vive durante la llamada. En Windows antiguos falla y
    // no pasa nada.
    unsafe {
        let _ = SetProcessInformation(
            GetCurrentProcess(),
            ProcessPowerThrottling,
            (&raw const state).cast(),
            size_of_val(&state) as u32,
        );
    }
}

thread_local! {
    static HOOKED: std::cell::Cell<isize> = const { std::cell::Cell::new(0) };
}

unsafe extern "system" fn on_focus(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    object: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    if object == OBJID_WINDOW.0 {
        // SAFETY: ventana propia de este mismo hilo.
        unsafe {
            let window = HWND(HOOKED.get() as *mut c_void);
            let _ = PostMessageW(Some(window), FOCUS, WPARAM(0), LPARAM(0));
        }
    }
}

/// Se ejecuta en un hilo de Windows cuando el juego termina.
unsafe extern "system" fn on_exit(context: *mut c_void, _: u8) {
    // SAFETY: `context` es el identificador de nuestra ventana, no memoria.
    unsafe {
        let _ = PostMessageW(Some(HWND(context)), GAME_CLOSED, WPARAM(0), LPARAM(0));
    }
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match message {
        INBOX => {
            with(Shell::read_mail);
        }
        FOCUS => {
            with(Shell::look);
        }
        OPEN => {
            with(|s| s.feed(Input::Do(Action::Open)));
        }
        GAME_CLOSED => {
            with(|s| {
                if let Some((pid, ..)) = s.watch {
                    s.feed(Input::GameClosed(pid));
                }
            });
        }
        WM_HOTKEY => {
            if let Some(action) = ACTIONS.get(w.0.wrapping_sub(1)) {
                with(|s| s.feed(Input::Do(*action)));
            }
        }
        WM_TIMER => {
            // SAFETY: temporizadores propios.
            unsafe {
                if w.0 == LOOK {
                    let _ = KillTimer(Some(window), LOOK);
                    with(Shell::look);
                } else if w.0 == GUARD {
                    with(Shell::guard);
                }
            }
        }
        TRAY => match (l.0 as u32) & 0xFFFF {
            NIN_SELECT | WM_LBUTTONDBLCLK => {
                with(|s| s.feed(Input::Do(Action::Open)));
            }
            WM_CONTEXTMENU => {
                // El menú tiene su propio bucle de mensajes: hay que abrirlo sin
                // nada prestado.
                if let Some(view) = with(|s| s.view())
                    && let Some(pick) = menu(window, &view)
                {
                    with(|s| s.feed(s.picked(pick)));
                }
            }
            _ => {}
        },
        WM_QUERYENDSESSION => return LRESULT(1),
        WM_ENDSESSION if w.0 != 0 => {
            // Windows se apaga: hay unos segundos para cerrar bien los archivos.
            if let Some(shell) = SHELL.with(|s| s.try_borrow_mut().ok()?.take()) {
                shell.finish();
            }
        }
        _ => {
            if with(|s| message == s.explorer_restarted).unwrap_or(false) {
                with(|s| s.tray.restore());
            }
            // SAFETY: tratamiento por defecto.
            return unsafe { DefWindowProcW(window, message, w, l) };
        }
    }
    LRESULT(0)
}

impl Shell {
    fn view(&self) -> View {
        View {
            phase: self.brain.phase(),
            game: self.brain.game().map(|g| g.name.clone()),
            desktop: self.brain.desktop(),
            recording: self.brain.recording(),
            colors: self.brain.colors(),
        }
    }

    fn picked(&self, pick: Pick) -> Input {
        match pick {
            Pick::Open => Input::Do(Action::Open),
            Pick::Save => Input::Do(Action::Save),
            Pick::Record => Input::Do(Action::Record),
            Pick::Pause => Input::Do(Action::Pause),
            Pick::Desktop => Input::FromWindow(Request::SetDesktop(!self.brain.desktop())),
            Pick::Quit => Input::Quit,
        }
    }

    fn feed(&mut self, input: Input) {
        self.brain.handle(input);
        self.perform();
    }

    fn look(&mut self) {
        let brain = &self.brain;
        let seen = eklypse_games::foreground(|exe| brain.dismissed(exe));
        self.feed(Input::Focus(seen));
    }

    fn read_mail(&mut self) {
        while let Ok(mail) = self.inbox.try_recv() {
            match mail {
                Mail::Recorder(n, Some(report)) => {
                    // Uno que ya se despidió aún puede avisar de su último clip.
                    let current = self.recorder.as_ref().is_some_and(|(g, _)| *g == n);
                    if current || matches!(report, Report::Saved(_)) {
                        self.feed(Input::FromRecorder(report));
                    }
                }
                Mail::Recorder(n, None) => {
                    if self.recorder.as_ref().is_some_and(|(g, _)| *g == n) {
                        self.recorder = None;
                        self.feed(Input::RecorderGone);
                    }
                }
                Mail::Window(Some(request)) => self.feed(Input::FromWindow(request)),
                Mail::Window(None) => {
                    self.ui = None;
                    self.feed(Input::Window(false));
                }
                Mail::Shot(Some(reply)) => self.feed(Input::Shot(reply)),
                Mail::Shot(None) => {}
                Mail::Library(Some(reply)) => self.feed(Input::Library(reply)),
                Mail::Library(None) => {
                    self.library = None;
                    self.next_task();
                }
            }
        }
    }

    /// Buzón para el hilo que escucha a un proceso hijo.
    fn mailbox<T, F>(&self, wrap: F) -> impl Fn(Option<T>) + Send + use<T, F>
    where
        F: Fn(Option<T>) -> Mail + Send,
    {
        let (outbox, window) = (self.outbox.clone(), self.window.0 as isize);
        move |message| {
            if outbox.send(wrap(message)).is_ok() {
                // SAFETY: si la ventana ya no existe, la llamada falla sin más.
                unsafe {
                    let window = HWND(window as *mut c_void);
                    let _ = PostMessageW(Some(window), INBOX, WPARAM(0), LPARAM(0));
                }
            }
        }
    }

    fn perform(&mut self) {
        for effect in self.brain.take() {
            match effect {
                Effect::Recorder(order) => self.order(&order),
                Effect::ToWindow(event) => {
                    if let Some(ui) = &mut self.ui {
                        ui.send(&event);
                    }
                }
                Effect::OpenWindow => self.open_window(),
                Effect::Alert(alert) => {
                    if alert.tone == Tone::Saved && alert.settings.sound {
                        self.player.saved(alert.settings.volume);
                    }
                    if alert.settings.overlay {
                        // SAFETY: consulta sin parámetros.
                        overlay::show(&alert, unsafe { GetForegroundWindow() });
                    }
                }
                Effect::Hotkeys(hotkeys) => self.set_hotkeys(hotkeys.as_ref()),
                Effect::Autostart(on) => {
                    if let Err(e) = autostart(on) {
                        log::error!("no se pudo cambiar el arranque automático: {e}");
                    }
                }
                Effect::Library(task) => {
                    self.tasks.push_back(*task);
                    self.next_task();
                }
                Effect::Shot(shot) => self.shoot(&shot),
                Effect::Update => match install::update(&self.brain.paths) {
                    Ok(()) => {
                        self.restart = true;
                        // SAFETY: termina el bucle de mensajes de este hilo.
                        unsafe { PostQuitMessage(0) };
                    }
                    Err(e) => {
                        log::error!("no se pudo cambiar de versión: {e}");
                        self.brain.handle(Input::UpdateFailed);
                    }
                },
                Effect::Upgraded => {
                    if let Err(e) = install::upgraded() {
                        log::warn!("Windows no sabe que hay otra versión: {e}");
                    }
                }
                Effect::WatchProcess(pid) => self.watch(pid),
                Effect::LookAgain(wait) => {
                    // SAFETY: temporizador de un solo uso de esta ventana.
                    unsafe {
                        SetTimer(Some(self.window), LOOK, wait.as_millis() as u32, None);
                    }
                }
                Effect::Tray => self.tray.show(self.view()),
                // SAFETY: termina el bucle de mensajes de este hilo.
                Effect::Quit => unsafe { PostQuitMessage(0) },
            }
        }
        // La ventana puede haberse abierto mientras se atendía la lista.
        if self.brain.has_work() {
            self.perform();
        }
    }

    fn order(&mut self, order: &Order) {
        if *order == Order::Stop {
            if let Some((_, mut recorder)) = self.recorder.take() {
                recorder.send(order);
                // Puede tardar en cerrar un archivo grande: se espera aparte.
                std::thread::spawn(move || recorder.finish());
            }
            return;
        }
        if self.recorder.is_none() {
            // Solo un trabajo nuevo justifica arrancarlo.
            if !matches!(order, Order::Start(_)) {
                return;
            }
            self.generation += 1;
            let n = self.generation;
            match Worker::start("--recorder", self.mailbox(move |r| Mail::Recorder(n, r))) {
                Ok(worker) => self.recorder = Some((n, worker)),
                Err(e) => {
                    log::error!("no se pudo arrancar el grabador: {e}");
                    return;
                }
            }
        }
        if let Some((_, recorder)) = &mut self.recorder {
            recorder.send(order);
        }
    }

    /// En un proceso aparte: el residente no carga con la gráfica ni con imágenes.
    fn shoot(&mut self, shot: &Shot) {
        match Worker::start("--shot", self.mailbox(Mail::Shot)) {
            Ok(mut worker) => worker.send(shot),
            Err(e) => log::error!("no se pudo hacer la captura de pantalla: {e}"),
        }
    }

    fn open_window(&mut self) {
        match Worker::start("--ui", self.mailbox(Mail::Window)) {
            Ok(worker) => {
                // SAFETY: cede el primer plano al proceso recién creado.
                unsafe {
                    let _ = AllowSetForegroundWindow(worker.id());
                }
                self.ui = Some(worker);
                self.brain.handle(Input::Window(true));
            }
            Err(e) => log::error!("no se pudo abrir la ventana: {e}"),
        }
    }

    fn next_task(&mut self) {
        if self.library.is_some() {
            return;
        }
        let Some(task) = self.tasks.pop_front() else { return };
        match Worker::start("--library", self.mailbox(Mail::Library)) {
            Ok(mut worker) => {
                worker.send(&task);
                self.library = Some(worker);
            }
            Err(e) => log::error!("no se pudo buscar juegos: {e}"),
        }
    }

    fn set_hotkeys(&mut self, hotkeys: Option<&Hotkeys>) {
        let mut taken: Vec<Hotkey> = Vec::new();
        // SAFETY: atajos asociados a nuestra ventana.
        unsafe {
            for id in 1..=ACTIONS.len() as i32 {
                let _ = UnregisterHotKey(Some(self.window), id);
            }
            let Some(hotkeys) = hotkeys else { return };
            for (id, key) in (1..).zip(hotkeys.all()) {
                let Some(key) = key else { continue };
                // Sin repetición: mantenerlo pulsado guarda un solo clip.
                let mut modifiers = MOD_NOREPEAT;
                for (on, flag) in [
                    (key.ctrl, MOD_CONTROL),
                    (key.alt, MOD_ALT),
                    (key.shift, MOD_SHIFT),
                    (key.win, MOD_WIN),
                ] {
                    if on {
                        modifiers |= flag;
                    }
                }
                let vk = u32::from(key.key.vk());
                if RegisterHotKey(Some(self.window), id, modifiers, vk).is_err() {
                    taken.push(key);
                }
            }
        }
        if !taken.is_empty() {
            log::warn!("atajos ocupados por otro programa: {}", taken.len());
            self.brain.handle(Input::HotkeysTaken(taken));
        }
    }

    fn watch(&mut self, pid: u32) {
        self.unwatch();
        // SAFETY: se pide solo permiso para esperar; los handles se sueltan en
        // `unwatch`.
        unsafe {
            let mut wait = HANDLE::default();
            let process = OpenProcess(PROCESS_SYNCHRONIZE, false, pid).unwrap_or_default();
            let registered = !process.is_invalid()
                && RegisterWaitForSingleObject(
                    &mut wait,
                    process,
                    Some(on_exit),
                    Some(self.window.0),
                    INFINITE,
                    WT_EXECUTEONLYONCE,
                )
                .is_ok();
            self.watch = Some((pid, wait, process));
            if !registered {
                // Algún antitrampas no deja ni esperar: se mira de vez en cuando.
                SetTimer(Some(self.window), GUARD, 3000, None);
            }
        }
    }

    fn unwatch(&mut self) {
        if let Some((_, wait, process)) = self.watch.take() {
            // SAFETY: handles propios, soltados una vez.
            unsafe {
                let _ = KillTimer(Some(self.window), GUARD);
                if !wait.is_invalid() {
                    let _ = UnregisterWaitEx(wait, None);
                }
                if !process.is_invalid() {
                    let _ = CloseHandle(process);
                }
            }
        }
    }

    fn guard(&mut self) {
        let Some((pid, ..)) = self.watch else { return };
        // SAFETY: consulta sobre una ventana que puede no existir ya.
        let alive = unsafe { IsWindow(Some(HWND(self.brain.game_window() as usize as *mut _))) };
        if !alive.as_bool() {
            self.unwatch();
            self.feed(Input::GameClosed(pid));
        }
    }

    /// Cierra todo esperando a que el grabador termine sus archivos.
    fn finish(mut self) {
        self.unwatch();
        self.ui = None;
        if let Some((_, mut recorder)) = self.recorder.take() {
            recorder.send(&Order::Stop);
            recorder.finish();
        }
    }
}

fn autostart(on: bool) -> windows_registry::Result<()> {
    let key = CURRENT_USER.create(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    let now = key.get_string("Eklypse").ok();
    let exe = std::env::current_exe().unwrap_or_default();
    let wanted = on.then(|| format!("\"{}\" --background", exe.display()));
    match wanted {
        _ if now == wanted => Ok(()),
        Some(line) => key.set_string("Eklypse", line),
        None => key.remove_value("Eklypse"),
    }
}
