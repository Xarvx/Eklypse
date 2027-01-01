//! El bucle de captura.
//!
//! Un solo hilo captura, convierte, alimenta al codificador y recoge lo que
//! sale. Cuándo despierta y qué hace con cada imagen lo decide [`Cadence`].

use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context as _, Result};
use chrono::Local;
use eklypse_core::profile::{Audio, Method, Timing};
use eklypse_core::protocol::{BufferStatus, Job, Order, Problem, Report, SavedClip, VideoInfo};
use windows::Win32::Foundation::{HWND, POINT, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    MONITORINFO, MonitorFromPoint, MonitorFromWindow,
};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_ABOVE_NORMAL, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClientRect, GetForegroundWindow, GetWindowThreadProcessId, IsIconic, IsWindow,
};
use windows::core::PCWSTR;

use super::audio::Listener;
use super::encoder::{Encoder, Settings, Still};
use super::gpu::{Converter, Gpu};
use super::layer::{Layer, Overlay};
use super::screen::{Grab, Screen};
use super::window::{Window, borderless};
use super::{Owned, now};
use crate::cadence::{Cadence, Sight};
use crate::mix::Layout;
use crate::ring::{Ring, Spool, TWIN};
use crate::save::{self, Format, Recording};
use crate::split::PATIENCE;
use crate::{SECOND, nal};

type Reporter = Arc<dyn Fn(Report) + Send + Sync>;

/// Línea de tiempo del vídeo: el reloj real sin contar las pausas. Por eso un
/// clip que cruza un Alt+Tab no tiene un hueco en medio.
pub struct Timeline {
    /// Lo que hay que restar al reloj real.
    offset: AtomicI64,
    /// Instante de la última reanudación.
    resumed: AtomicI64,
    /// Instante de la pausa en curso; 0 si está en marcha.
    paused: AtomicI64,
}

impl Timeline {
    fn new() -> Self {
        let start = now();
        Self {
            offset: AtomicI64::new(start),
            resumed: AtomicI64::new(start),
            paused: AtomicI64::new(0),
        }
    }

    /// Posición de un instante real, o `None` si cae en una pausa.
    pub fn at(&self, real: i64) -> Option<i64> {
        let paused = self.paused.load(Ordering::Acquire);
        let before = paused == 0 || real < paused;
        (before && real >= self.resumed.load(Ordering::Acquire))
            .then(|| real - self.offset.load(Ordering::Acquire))
    }

    /// Instante real de una posición.
    fn real(&self, time: i64) -> i64 {
        time + self.offset.load(Ordering::Acquire)
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Acquire) != 0
    }

    pub fn current(&self) -> i64 {
        let paused = self.paused.load(Ordering::Acquire);
        let real = if paused == 0 { now() } else { paused };
        real - self.offset.load(Ordering::Acquire)
    }

    fn set_paused(&self, pause: bool) {
        let since = self.paused.load(Ordering::Acquire);
        if pause && since == 0 {
            self.paused.store(now(), Ordering::Release);
        } else if !pause && since != 0 {
            let real = now();
            self.offset.fetch_add(real - since, Ordering::AcqRel);
            self.resumed.store(real, Ordering::Release);
            self.paused.store(0, Ordering::Release);
        }
    }
}

/// Lo que comparten los hilos de vídeo y audio.
pub struct Shared {
    pub timeline: Timeline,
    ring: Mutex<Ring>,
    /// La grabación larga: un archivo por cada vídeo. Vacío si no se está grabando.
    recording: Mutex<Vec<Recording>>,
    disk_failed: AtomicBool,
    /// Hasta dónde está ya mezclado el sonido.
    pub mixed: AtomicI64,
    /// Windows no deja abrir el micrófono.
    pub mic_denied: AtomicBool,
}

impl Shared {
    fn ring(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn recording(&self) -> MutexGuard<'_, Vec<Recording>> {
        self.recording.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Paquete de audio ya comprimido.
    pub fn push(&self, track: u8, time: i64, data: &[u8]) {
        self.store(track, time, data.len(), |out| {
            out.extend_from_slice(data);
            true
        });
    }

    pub fn push_level(&self, time: i64, level: u8) {
        self.ring().push_level(time, level);
    }

    fn store(&self, track: u8, time: i64, hint: usize, fill: impl FnOnce(&mut Vec<u8>) -> bool) {
        let mut ring = self.ring();
        match ring.push(track, time, hint, fill) {
            Ok(packet) => {
                for recording in &*self.recording() {
                    recording.push(track, time, packet.key, ring.last_bytes(&packet));
                }
            }
            Err(e) => {
                if !self.disk_failed.swap(true, Ordering::Relaxed) {
                    log::error!("el búfer en disco ha fallado: {e}");
                }
            }
        }
    }
}

enum Source {
    Screen(Option<Screen>),
    Window(Window),
}

/// Qué trozo de qué monitor hay que grabar.
#[derive(Clone, Copy, PartialEq)]
pub struct Region {
    pub monitor: HMONITOR,
    /// En coordenadas del escritorio.
    pub rect: RECT,
}

impl Region {
    fn size(&self) -> (i32, i32) {
        (self.rect.right - self.rect.left, self.rect.bottom - self.rect.top)
    }
}

/// `None` si la ventana está minimizada o ya no existe. Con el identificador a
/// cero se graba el monitor principal entero.
pub fn region(window: HWND) -> Option<Region> {
    // SAFETY: consultas que admiten ventanas ya cerradas.
    unsafe {
        if window.is_invalid() {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info =
                MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let found = GetMonitorInfoW(monitor, &mut info).as_bool();
            return found.then_some(Region { monitor, rect: info.rcMonitor });
        }
        if !IsWindow(Some(window)).as_bool() || IsIconic(window).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetClientRect(window, &mut rect).ok()?;
        let mut corner = POINT::default();
        let _ = ClientToScreen(window, &mut corner);
        if rect.right < 64 || rect.bottom < 64 {
            return None;
        }
        Some(Region {
            monitor: MonitorFromWindow(window, MONITOR_DEFAULTTONEAREST),
            rect: RECT {
                left: corner.x,
                top: corner.y,
                right: corner.x + rect.right,
                bottom: corner.y + rect.bottom,
            },
        })
    }
}

/// Proceso de la ventana que está delante. `None` a mitad de un cambio, cuando no
/// hay ninguna.
fn front() -> Option<u32> {
    let mut pid = 0;
    // SAFETY: consultas que admiten ventanas ya cerradas.
    let thread = unsafe { GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut pid)) };
    (thread != 0).then_some(pid)
}

/// Lo último que se ha visto delante.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Front {
    /// El juego, todavía ni una vez: no se puede decir que algo se haya puesto
    /// delante. Es el caso de la ventana oculta del banco de pruebas.
    #[default]
    Unknown,
    Game,
    Other,
}

impl Front {
    /// Sin ninguna ventana delante, como a mitad de un cambio o con el equipo
    /// bloqueado, sigue valiendo lo de antes.
    fn saw(&mut self, front: Option<u32>, game: u32) {
        *self = match front {
            Some(pid) if pid == game => Self::Game,
            Some(_) if *self != Self::Unknown => Self::Other,
            _ => *self,
        };
    }
}

/// Espera precisa sin subir la frecuencia del reloj de todo el sistema, que es
/// lo que hace `timeBeginPeriod` y gasta batería en todos los programas.
pub struct Sleeper(Option<Owned>);

impl Sleeper {
    pub fn new() -> Self {
        // SAFETY: temporizador sin nombre ni atributos.
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        };
        Self(timer.ok().map(Owned))
    }

    pub fn until(&self, due: i64) {
        let left = due - now();
        if left <= 0 {
            return;
        }
        if let Some(timer) = &self.0 {
            // SAFETY: handle propio; un valor negativo es un plazo relativo.
            let waited = unsafe {
                SetWaitableTimer(timer.0, &-left, 0, None, None, false).is_ok()
                    && WaitForSingleObject(timer.0, 1000) == WAIT_OBJECT_0
            };
            if waited {
                return;
            }
        }
        thread::sleep(Duration::from_micros(left as u64 / 10));
    }
}

/// Cada cuánto se atiende al codificador si tiene imágenes en cola.
const SERVE: i64 = SECOND * 3 / 1000;
/// Lo que tarda Windows, con sus animaciones, en retirar la ventana de la que se
/// vuelve.
const RETURN: i64 = SECOND / 3;
/// Cada cuánto se anotan en el registro las imágenes perdidas.
const COUNT: i64 = 60 * SECOND;

/// Cuánto de lo último que se ha guardado es una imagen quieta, con el juego en segundo
/// plano. Si llenara el búfer, se perdería lo que se estaba jugando.
#[derive(Debug, Default)]
struct Behind {
    /// En la línea de tiempo del vídeo.
    spans: Vec<(i64, i64)>,
    since: Option<i64>,
}

impl Behind {
    /// Queda sitio para más en un clip de ese largo: como mucho, la mitad.
    fn fits(&self, now: i64, clip: i64) -> bool {
        let current = self.since.map(|since| (since, now));
        let held = self.spans.iter().copied().chain(current);
        let held: i64 = held.map(|(a, b)| (b - a.max(now - clip)).max(0)).sum();
        held < clip / 2
    }

    fn start(&mut self, now: i64) {
        self.since = Some(now);
    }

    fn end(&mut self, now: i64, clip: i64) {
        self.spans.retain(|(_, end)| *end > now - clip);
        self.spans.extend(self.since.take().map(|since| (since, now)));
    }
}

/// Una captura en marcha con un tamaño de imagen fijo.
struct Live {
    // El orden importa: primero se para el audio y al final se suelta la GPU.
    listener: Option<Listener>,
    layout: Layout,
    source: Source,
    converter: Converter,
    encoder: Encoder,
    /// El que hace el mismo vídeo sin los controles, si se guardan los dos.
    twin: Option<Encoder>,
    /// Los controles que se dibujan encima.
    overlay: Option<Overlay>,
    shared: Arc<Shared>,
    gpu: Gpu,
    cadence: Cadence,
    sleeper: Sleeper,
    region: Region,
    /// Se quiere ver el cursor en los clips.
    cursor: bool,
    front: Front,
    behind: Behind,
    /// Últimas imágenes del juego, a la espera de ponerles encima el aviso de que está
    /// en segundo plano.
    stills: Vec<Still>,
    /// Cambio de tamaño visto una vez, a la espera de confirmarse.
    resized: bool,
    crop: RECT,
    info: VideoInfo,
    announced: bool,
    /// Cuándo volver a mirar la pantalla.
    due: i64,
    next_check: i64,
    next_status: i64,
    /// Próximo recuento de imágenes perdidas y las que ya se han contado.
    next_count: i64,
    counted: u64,
    /// Imágenes que ha dibujado el juego.
    shown: u64,
    /// Clips pedidos: cuándo escribirlos y hasta qué instante llegan.
    saves: Vec<(i64, i64)>,
    /// Hay una grabación pedida que empezará en cuanto se pueda.
    record_soon: bool,
    lost_until: i64,
}

enum Step {
    Continue,
    /// El tamaño o el monitor han cambiado: hay que empezar de nuevo.
    Restart,
    /// La ventana está minimizada, cerrada o detrás de otra que saldría en el clip.
    Hidden,
}

pub fn window_of(job: &Job) -> HWND {
    HWND(job.window as usize as *mut _)
}

impl Live {
    /// Prepara una captura. Lo que no se pueda hacer, pero no la impida, se cuenta.
    fn new(job: &Job, report: &Reporter) -> Result<Self> {
        // Lo primero: arrancar lleva su tiempo, y podría ponerse algo delante.
        let mut seen = Front::default();
        seen.saw(front(), job.pid);
        let window = window_of(job);
        let region = region(window).context("la ventana no está visible")?;
        let gpu = Gpu::for_monitor(region.monitor)?;
        let capture = &job.capture;
        let use_window = match capture.method {
            Method::Auto => !window.is_invalid() && borderless(),
            Method::Screen => false,
            Method::Window => !window.is_invalid(),
        };
        // Windows no deja capturar cualquier ventana por separado; si se niega,
        // la pantalla siempre sirve.
        let isolated = use_window
            .then(|| Window::new(&gpu, window, capture.cursor))
            .transpose()
            .unwrap_or_else(|e| {
                log::warn!("esta ventana no se deja capturar sola: {e:#}");
                None
            });
        let drawn_by_system = isolated.is_some();
        let (source, crop, input) = if let Some(source) = isolated {
            let (w, h) = source.size();
            let crop = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            (Source::Window(source), crop, (w, h))
        } else {
            let crop = crop_of(&region, &gpu);
            let screen = Screen::new(&gpu, capture.cursor)?;
            let d = gpu.desktop;
            let input = ((d.right - d.left) as u32, (d.bottom - d.top) as u32);
            (Source::Screen(Some(screen)), crop, input)
        };
        let shown = ((crop.right - crop.left) as u32, (crop.bottom - crop.top) as u32);
        let size = capture.resolution.fit(shown.0, shown.1);
        let bitrate = capture.bitrate(size.0, size.1);
        let settings = Settings { codec: capture.codec, size, fps: capture.fps, bitrate };
        let encoder = Encoder::new(&gpu, &settings)?;
        let converter = Converter::new(&gpu, input, size, capture.fps)?;
        if capture.cursor && !drawn_by_system && !converter.can_layer() {
            log::info!("esta GPU no puede superponer el cursor");
        }
        if job.controls.any() && !converter.can_layer() {
            report(Report::Trouble(Problem::NoControls));
        }
        let mut twin = None;
        if job.controls.twice() && converter.can_layer() {
            match Encoder::new(&gpu, &settings) {
                Ok(encoder) => twin = Some(encoder),
                Err(e) => {
                    log::warn!("no se puede codificar otro vídeo a la vez: {e:#}");
                    report(Report::Trouble(Problem::NoTwin));
                }
            }
        }

        let videos = 1 + u32::from(twin.is_some());
        let estimate = capture.buffer_bytes(size.0, size.1, videos, job.audio.total_kbps());
        let spool = capture
            .uses_disk(estimate)
            .then(|| Spool::create(&job.cache))
            .transpose()
            .unwrap_or_else(|e| {
                log::warn!("sin búfer en disco, se usa la memoria: {e}");
                None
            });
        let info = VideoInfo {
            width: size.0,
            height: size.1,
            fps: capture.fps,
            codec: capture.codec,
            encoder: encoder.name.clone(),
            on_disk: spool.is_some(),
        };
        let shared = Arc::new(Shared {
            timeline: Timeline::new(),
            ring: Mutex::new(Ring::new(i64::from(capture.seconds) * SECOND, spool)),
            recording: Mutex::default(),
            disk_failed: AtomicBool::new(false),
            mixed: AtomicI64::new(i64::MAX),
            mic_denied: AtomicBool::new(false),
        });
        let layout = Layout::new(&job.audio);
        let listener = Listener::start(&job.audio, &layout, job.pid, shared.clone());
        let start = now();
        let mut live = Self {
            listener,
            layout,
            source,
            converter,
            encoder,
            twin,
            overlay: None,
            shared,
            gpu,
            cadence: Cadence::new(capture.fps, capture.timing == Timing::Constant),
            sleeper: Sleeper::new(),
            region,
            cursor: capture.cursor,
            front: seen,
            behind: Behind::default(),
            stills: Vec::new(),
            resized: false,
            crop,
            info,
            announced: false,
            due: start,
            next_check: start,
            next_status: start,
            next_count: start + COUNT,
            counted: 0,
            shown: 0,
            saves: Vec::new(),
            record_soon: false,
            lost_until: 0,
        };
        live.dress(job);
        Ok(live)
    }

    /// Prepara los controles que se dibujan encima. Se pueden cambiar en marcha sin perder
    /// lo grabado.
    fn dress(&mut self, job: &Job) {
        // Primero se suelta el de antes: Windows solo avisa a una ventana de cada programa.
        self.overlay = None;
        if job.controls.any() && self.converter.can_layer() {
            self.overlay = Overlay::new(job, (self.info.width, self.info.height))
                .inspect_err(|e| log::warn!("sin controles en el vídeo: {e:#}"))
                .ok();
        }
    }

    /// Un paso de la captura. `playing` dice si hay un juego delante: grabando el escritorio
    /// puede no haberlo, y entonces lo que se escriba no se enseña.
    fn step(&mut self, job: &Job, watch: bool, playing: bool, report: &Reporter) -> Result<Step> {
        self.rest()?;
        if let Some(overlay) = &mut self.overlay {
            if playing { overlay.gather() } else { overlay.rest() }
        }
        let grabbed = self.grab()?;
        // Después de coger la imagen, no antes. El aviso del proceso central tarda un
        // par de ellas en llegar.
        if self.covered(job) {
            drop(grabbed);
            self.release();
            return Ok(Step::Hidden);
        }
        let real = now();
        let timeline = &self.shared.timeline;
        let sight = match &grabbed {
            // Lo que ya estaba en pantalla al reanudar cuenta desde ese momento.
            Grab::Frame(_, shown, count) => {
                self.shown += u64::from(*count);
                Sight::Image(timeline.at(*shown).unwrap_or_else(|| timeline.current()))
            }
            Grab::Pointer(_) => Sight::Pointer,
            Grab::Same => Sight::Nothing,
        };
        let turn = self.cadence.turn(sight, timeline.current());
        self.due = timeline.real(turn.wake);
        self.repeat(turn.repeats)?;
        if let (Some(time), Grab::Frame(texture, ..) | Grab::Pointer(texture)) =
            (turn.draw, &grabbed)
        {
            self.draw(texture, time, playing)?;
        }
        drop(grabbed);
        self.release();
        let ready = |encoder: &Encoder| encoder.params.complete(job.capture.codec);
        if !self.announced && ready(&self.encoder) && self.twin.as_ref().is_none_or(ready) {
            self.announced = true;
            report(Report::Live(self.info.clone()));
        }
        if self.record_soon && self.announced {
            self.record_soon = false;
            self.start_recording(job, report);
        }
        self.housekeeping(job, watch, report, real)
    }

    /// La imagen se ha quedado quieta porque el juego está en segundo plano.
    fn is_still(&self) -> bool {
        self.behind.since.is_some()
    }

    /// Se puede seguir con la última imagen del juego en lugar de parar.
    fn can_hold(&self, job: &Job) -> bool {
        // SAFETY: consulta que admite ventanas ya cerradas.
        let open = unsafe { IsWindow(Some(window_of(job))).as_bool() };
        let clip = i64::from(job.capture.seconds) * SECOND;
        job.capture.behind
            && !job.is_desktop()
            && open
            && self.announced
            && (!self.shared.recording().is_empty()
                || self.behind.fits(self.shared.timeline.current(), clip))
    }

    /// Deja la imagen quieta o la suelta.
    fn hold_still(&mut self, job: &Job, on: bool) {
        let now = self.shared.timeline.current();
        if on {
            let videos = [Some(&self.encoder), self.twin.as_ref()];
            self.stills = videos.into_iter().flatten().filter_map(Encoder::last).collect();
            self.behind.start(now);
        } else {
            self.stills.clear();
            self.behind.end(now, i64::from(job.capture.seconds) * SECOND);
        }
    }

    /// Un paso sin mirar la pantalla: el sonido sigue y la imagen se repite.
    fn still(&mut self, job: &Job, watch: bool, report: &Reporter) -> Result<()> {
        self.rest()?;
        let current = self.shared.timeline.current();
        let sight = if self.stills.is_empty() { Sight::Nothing } else { Sight::Image(current) };
        let turn = self.cadence.turn(sight, current);
        self.due = self.shared.timeline.real(turn.wake);
        self.repeat(turn.repeats)?;
        if let Some(time) = turn.draw {
            let size = (self.info.width, self.info.height);
            let drawn = self.cover(size, time);
            // Sin el aviso también vale: lo importante es no cortar.
            drawn.unwrap_or_else(|e| log::warn!("sin aviso de segundo plano: {e:#}"));
            self.stills.clear();
        }
        self.chores(job, watch, report, now());
        Ok(())
    }

    /// Pone el aviso encima de la última imagen del juego.
    fn cover(&mut self, size: (u32, u32), time: i64) -> Result<()> {
        // Se usa una vez cada mucho: no merece la pena tenerlo guardado.
        let mut converter = Converter::over(&self.gpu, size, self.info.fps)?;
        let notice = Layer::behind(&self.gpu, size)?;
        let whole = RECT { left: 0, top: 0, right: size.0 as i32, bottom: size.1 as i32 };
        let videos = [Some(&mut self.encoder), self.twin.as_mut()];
        for (encoder, still) in videos.into_iter().flatten().zip(&self.stills) {
            let Some((sample, target, slice)) = encoder.blank() else { continue };
            let source = (&still.texture, still.slice);
            converter.convert(source, whole, Some(&notice), None, &target, slice)?;
            encoder.feed(sample, time)?;
        }
        Ok(())
    }

    fn repeat(&mut self, slots: std::ops::Range<i64>) -> Result<()> {
        for slot in slots {
            let time = self.cadence.time_of(slot);
            self.encoder.repeat(time)?;
            if let Some(twin) = &mut self.twin {
                twin.repeat(time)?;
            }
        }
        Ok(())
    }

    /// Duerme hasta que pueda haber otra imagen. Si al codificador le quedan en
    /// cola, se le van dando por el camino: algunos solo admiten una cada vez.
    fn rest(&mut self) -> Result<()> {
        let behind =
            |live: &Self| live.encoder.behind() || live.twin.as_ref().is_some_and(Encoder::behind);
        while behind(self) && now() + SERVE < self.due {
            self.sleeper.until(now() + SERVE);
            self.collect()?;
        }
        self.sleeper.until(self.due);
        self.collect()
    }

    fn draw(&mut self, texture: &ID3D11Texture2D, time: i64, playing: bool) -> Result<()> {
        let cursor = match &self.source {
            Source::Screen(Some(s)) => s.cursor.as_ref().zip(s.cursor_at),
            _ => None,
        };
        let controls = match &mut self.overlay {
            Some(overlay) if playing => overlay.draw(&self.gpu)?,
            _ => None,
        };
        let videos = [(Some(&mut self.encoder), controls), (self.twin.as_mut(), None)];
        for (encoder, controls) in videos {
            let Some(encoder) = encoder else { continue };
            // Si uno no da abasto, el otro sigue.
            let Some((sample, target, slice)) = encoder.blank() else { continue };
            self.converter.convert((texture, 0), self.crop, controls, cursor, &target, slice)?;
            encoder.feed(sample, time)?;
        }
        Ok(())
    }

    fn grab(&mut self) -> Result<Grab> {
        let slot = match &mut self.source {
            Source::Window(window) => {
                let grab = window.next()?;
                // Una imagen de otro tamaño no cabe en este vídeo. O es pasajera o,
                // si dura, `confirm` empieza otro.
                let fits = window.size() == (self.crop.right as u32, self.crop.bottom as u32);
                return Ok(if fits { grab } else { Grab::Same });
            }
            Source::Screen(slot) => slot,
        };
        let Some(screen) = slot else {
            // Se perdió al cambiar de modo de vídeo o al salir el bloqueo.
            if now() >= self.lost_until {
                self.lost_until = now() + SECOND / 4;
                *slot = Screen::new(&self.gpu, self.cursor)
                    .inspect_err(|e| log::debug!("la pantalla aún no está lista: {e}"))
                    .ok();
            }
            return Ok(Grab::Same);
        };
        match screen.next(&self.gpu) {
            Ok(grab) => Ok(grab),
            Err(e) if [DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET].contains(&e.code()) => {
                Err(e.into())
            }
            Err(e) => {
                if e.code() != DXGI_ERROR_ACCESS_LOST {
                    log::warn!("captura interrumpida: {e}");
                }
                *slot = None;
                Ok(Grab::Same)
            }
        }
    }

    /// Devuelve la imagen a Windows, que la necesita para dar la siguiente.
    fn release(&mut self) {
        match &mut self.source {
            Source::Screen(Some(s)) => s.release(),
            Source::Window(w) => w.release(),
            Source::Screen(None) => {}
        }
    }

    /// Lleva al búfer lo que el codificador tenga listo.
    fn collect(&mut self) -> Result<()> {
        let (shared, codec) = (&self.shared, self.info.codec);
        for (track, encoder) in [(0, Some(&mut self.encoder)), (TWIN, self.twin.as_mut())] {
            let Some(encoder) = encoder else { continue };
            encoder.drain(|frame| {
                shared.store(track, frame.time, frame.data.len() + 64, |out| {
                    nal::append(codec, frame.data, out) || frame.key
                });
                Ok(())
            })?;
        }
        Ok(())
    }

    /// Imágenes nuevas que no se han podido codificar.
    fn lost(&self) -> u64 {
        self.encoder.tally.dropped + self.twin.as_ref().map_or(0, |twin| twin.tally.dropped)
    }

    /// Lo que hay que atender se vea o no el juego.
    fn chores(&mut self, job: &Job, watch: bool, report: &Reporter, real: i64) {
        self.run_saves(job, report, real);
        if watch && real >= self.next_status {
            self.next_status = real + SECOND;
            report(Report::Buffer(self.status()));
        }
        if self.shared.disk_failed.swap(false, Ordering::Relaxed) {
            report(Report::Trouble(Problem::DiskFull));
        }
        if self.shared.mic_denied.swap(false, Ordering::Relaxed) {
            report(Report::Trouble(Problem::MicDenied));
        }
        if real >= self.next_count {
            // Sin esto, un clip a tirones no tendría explicación.
            self.next_count = real + COUNT;
            let lost = self.lost() - self.counted;
            self.counted += lost;
            if lost > 0 {
                log::warn!("{lost} imágenes perdidas en un minuto: el codificador no da abasto");
            }
        }
        let failed = self.shared.recording().iter().any(Recording::failed);
        if failed {
            self.stop_recording(report);
        }
    }

    fn housekeeping(
        &mut self,
        job: &Job,
        watch: bool,
        report: &Reporter,
        real: i64,
    ) -> Result<Step> {
        self.chores(job, watch, report, real);
        if real < self.next_check {
            return Ok(Step::Continue);
        }
        self.next_check = real + SECOND / 2;
        let Some(region) = region(window_of(job)) else { return Ok(Step::Hidden) };
        if let Source::Window(window) = &self.source {
            let (w, h) = window.size();
            let (cw, ch) = (self.crop.right as u32, self.crop.bottom as u32);
            return Ok(self.confirm((w, h) != (cw, ch) || region.monitor != self.region.monitor));
        }
        if region == self.region {
            self.resized = false;
            return Ok(Step::Continue);
        }
        if region.monitor == self.region.monitor && region.size() == self.region.size() {
            // Solo se ha movido.
            self.region = region;
            self.crop = crop_of(&region, &self.gpu);
            return Ok(Step::Continue);
        }
        Ok(self.confirm(true))
    }

    /// Un cambio de tamaño cuenta si dura dos comprobaciones: al arrastrar el
    /// borde o al abrirse, un juego pasa por muchos tamaños intermedios.
    fn confirm(&mut self, changed: bool) -> Step {
        let steady = std::mem::replace(&mut self.resized, changed) && changed;
        if steady { Step::Restart } else { Step::Continue }
    }

    fn status(&self) -> BufferStatus {
        let recording = self.shared.recording().first().map(|r| r.started);
        let ring = self.shared.ring();
        BufferStatus {
            seconds: ring.seconds(),
            bytes: ring.bytes(),
            levels: ring.per_second(),
            dropped: self.lost() as u32,
            recording: recording
                .map(|s| (self.shared.timeline.current() - s) as f32 / SECOND as f32),
        }
    }

    /// Los vídeos que hay que guardar. Si son dos, primero el que no lleva nada encima.
    fn formats(&self, job: &Job) -> Vec<Format> {
        let main = Format {
            width: self.info.width,
            height: self.info.height,
            fps: self.info.fps,
            codec: self.info.codec,
            params: self.encoder.params.clone(),
            audio: self.layout.describe(&job.audio),
            track: 0,
            marked: self.twin.is_some(),
        };
        let clean = self.twin.as_ref().map(|twin| Format {
            params: twin.params.clone(),
            track: TWIN,
            marked: false,
            ..main.clone()
        });
        clean.into_iter().chain([main]).collect()
    }

    /// Se captura lo que se ve en la pantalla, sea del juego o no.
    fn sees_all(&self) -> bool {
        matches!(self.source, Source::Screen(_))
    }

    /// En el sitio del juego hay otra cosa, y saldría en el clip.
    fn covered(&mut self, job: &Job) -> bool {
        if !self.sees_all() {
            return false;
        }
        let front = front();
        self.front.saw(front, job.pid);
        // Al cerrarse el juego pasa un instante sin ninguna ventana delante.
        self.front == Front::Other || front.is_none() && region(window_of(job)).is_none()
    }

    /// Pasa a otra ventana del mismo juego sin perder lo grabado. Dice si se ha
    /// podido.
    fn follow(&mut self, job: &Job) -> bool {
        // La pantalla se ve igual sea cual sea la ventana.
        let Source::Window(source) = &mut self.source else { return true };
        match Window::new(&self.gpu, window_of(job), self.cursor) {
            Ok(window) => *source = window,
            Err(e) => {
                log::warn!("la ventana nueva no se deja capturar: {e:#}");
                return false;
            }
        }
        true
    }

    /// Cambia lo que se oye sin perder lo grabado. Dice si se ha podido.
    fn hear(&self, audio: &Audio) -> bool {
        let fits = self.layout.fits(audio);
        if fits && let Some(listener) = &self.listener {
            listener.tune(audio);
        }
        fits
    }

    fn request_save(&mut self) {
        let to = self.shared.timeline.current();
        // Dos pulsaciones seguidas son un solo clip.
        if self.saves.iter().any(|(_, t)| to - t < SECOND / 2) {
            return;
        }
        // Margen para que lleguen el sonido y los fotogramas en curso.
        self.saves.push((now() + SECOND * 35 / 100, to));
        self.hold();
    }

    /// Mientras se espera, lo que hace falta para los clips pedidos no se tira.
    fn hold(&self) {
        self.shared.ring().hold(self.saves.iter().map(|(_, to)| *to).min());
    }

    fn run_saves(&mut self, job: &Job, report: &Reporter, real: i64) -> Vec<JoinHandle<()>> {
        let mut writers = Vec::new();
        // Al empezar una llamada, el sonido puede tardar algo más.
        let mixed = self.shared.mixed.load(Ordering::Relaxed);
        let ready = |(due, to): &(i64, i64)| {
            *due <= real && (mixed >= to - SECOND / 20 || *due + PATIENCE <= real)
        };
        while let Some(i) = self.saves.iter().position(ready) {
            let (_, to) = self.saves.remove(i);
            let from = to - i64::from(job.capture.seconds) * SECOND;
            let shot = self.shared.ring().snapshot(from, to);
            let (formats, job, report) = (self.formats(job), job.clone(), report.clone());
            let write = move || match shot {
                Ok(shot) => {
                    let when = Local::now();
                    let save = |format| save::clip(&shot, format, &job, to, when);
                    finish(formats.iter().map(save), &report);
                }
                Err(e) => finish([Err(e)], &report),
            };
            match thread::Builder::new().name("guardar".into()).spawn(write) {
                Ok(writer) => writers.push(writer),
                Err(e) => log::error!("no se pudo lanzar el guardado: {e}"),
            }
            self.hold();
        }
        writers
    }

    fn start_recording(&mut self, job: &Job, report: &Reporter) {
        let mut slot = self.shared.recording();
        if !slot.is_empty() {
            return;
        }
        if !self.announced {
            self.record_soon = true;
            return;
        }
        let (start, when) = (self.shared.timeline.current(), Local::now());
        let files = self.formats(job).into_iter();
        let files = files.map(|format| Recording::start(format, job, start, when));
        match files.collect::<io::Result<Vec<_>>>() {
            Ok(files) => {
                *slot = files;
                self.encoder.force_key();
                if let Some(twin) = &self.twin {
                    twin.force_key();
                }
                report(Report::Recording(true));
            }
            Err(e) => report(Report::Trouble(save::problem(&e))),
        }
    }

    fn stop_recording(&mut self, report: &Reporter) {
        self.record_soon = false;
        let files = std::mem::take(&mut *self.shared.recording());
        if !files.is_empty() {
            report(Report::Recording(false));
            let report = report.clone();
            thread::spawn(move || finish(files.into_iter().map(Recording::finish), &report));
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // Antes que nada, el hilo de audio: usa el búfer y la línea de tiempo.
        self.listener = None;
        let t = self.encoder.tally;
        log::info!(
            "fin de la captura: {} imágenes de {} que dibujó el juego, {} repetidas y {} perdidas",
            t.fresh,
            self.shown,
            t.repeated,
            t.dropped
        );
    }
}

/// Cuenta cómo ha ido un guardado. Aunque sean dos vídeos de lo mismo, solo se avisa una vez.
fn finish(files: impl IntoIterator<Item = io::Result<SavedClip>>, report: &Reporter) {
    let (mut saved, mut problem) = (None::<SavedClip>, None);
    for file in files {
        match (file, &mut saved) {
            (Ok(clip), Some(first)) => first.copy = Some(clip.path),
            (Ok(clip), none) => *none = Some(clip),
            (Err(e), _) => {
                log::error!("no se pudo guardar: {e}");
                problem = problem.or(Some(save::problem(&e)));
            }
        }
    }
    if let Some(clip) = saved {
        report(Report::Saved(Box::new(clip)));
    }
    if let Some(problem) = problem {
        report(Report::Trouble(problem));
    }
}

/// Recorte dentro del monitor, siempre par y sin salirse.
fn crop_of(region: &Region, gpu: &Gpu) -> RECT {
    let d = gpu.desktop;
    let (w, h) = (d.right - d.left, d.bottom - d.top);
    let left = (region.rect.left - d.left).clamp(0, w - 2);
    let top = (region.rect.top - d.top).clamp(0, h - 2);
    let right = (region.rect.right - d.left).clamp(left + 2, w);
    let bottom = (region.rect.bottom - d.top).clamp(top + 2, h);
    RECT { left, top, right, bottom }
}

/// Estado del grabador entre capturas.
#[derive(Default)]
struct Server {
    job: Option<Box<Job>>,
    live: Option<Live>,
    /// No hay un juego delante, según el proceso central.
    away: bool,
    /// La ventana no se ve, según se mira desde aquí. El proceso central no siempre
    /// lo sabe, así que tampoco puede avisar de la vuelta.
    hidden: bool,
    /// Lo ha pedido el usuario.
    paused: bool,
    /// Desde cuándo se podría reanudar.
    back: Option<i64>,
    watch: bool,
    /// Próximo intento de arrancar y cuántos van.
    retry: i64,
    attempts: u32,
    /// La captura se ha reiniciado con una grabación en marcha.
    keep_recording: bool,
}

const MAX_ATTEMPTS: u32 = 12;

pub fn serve(orders: &Receiver<Order>, report: &Arc<impl Fn(Report) + Send + Sync + 'static>) {
    let report: Reporter = report.clone();
    // SAFETY: pseudohandle del hilo actual.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
    let mut server = Server::default();
    loop {
        // Primero, todo lo que haya llegado: hasta la última orden no se sabe si
        // toca estar parado.
        let mut next = orders.try_recv().map_err(|e| e == TryRecvError::Disconnected);
        if matches!(next, Err(false)) {
            server.settle();
            // Capturando, las órdenes se miran de paso. Parado, se duerme de verdad.
            if !server.running() {
                let wait = Duration::from_millis(server.idle_wait());
                next = orders.recv_timeout(wait).map_err(|e| e == RecvTimeoutError::Disconnected);
            }
        }
        match next {
            Ok(Order::Stop) | Err(true) => break,
            Ok(order) => {
                server.handle(order, &report);
                continue;
            }
            Err(false) => {}
        }
        server.step(&report);
    }
    server.close(&report);
}

impl Server {
    fn stopped(&self) -> bool {
        // El escritorio se graba siempre, haya o no un juego delante.
        let whole = self.job.as_ref().is_some_and(|job| job.is_desktop());
        (self.away && !whole) || self.hidden || self.paused
    }

    /// Se está capturando ahora mismo.
    fn running(&self) -> bool {
        self.live.as_ref().is_some_and(|live| !live.shared.timeline.is_paused())
    }

    fn idle_wait(&self) -> u64 {
        match (&self.live, &self.job) {
            (Some(live), _) if !live.saves.is_empty() => 50,
            _ if self.back.is_some() => 20,
            // El juego está delante, pero su ventana aún no.
            (_, Some(_)) if !self.away && !self.paused => 100,
            _ => 1000,
        }
    }

    fn handle(&mut self, order: Order, report: &Reporter) {
        match order {
            Order::Start(job) => {
                job.lang.set();
                // Con otra ventana del mismo juego se conserva lo grabado siempre
                // que el tamaño no cambie; de eso se ocupa `step`.
                let same = self.job.as_ref().is_some_and(|old| {
                    old.pid == job.pid
                        && old.capture == job.capture
                        && old.controls.twice() == job.controls.twice()
                        && self.live.as_mut().is_none_or(|live| {
                            (old.audio == job.audio || live.hear(&job.audio))
                                && (old.window == job.window || live.follow(&job))
                        })
                });
                let style = |job: &Job| (job.controls.clone(), job.accent, job.window);
                if same
                    && let (Some(live), Some(old)) = (&mut self.live, &self.job)
                    && style(old) != style(&job)
                {
                    live.dress(&job);
                }
                if !same {
                    self.close(report);
                    self.keep_recording = false;
                }
                self.job = Some(job);
                self.attempts = 0;
                self.retry = 0;
                (self.away, self.hidden) = (false, false);
            }
            Order::Foreground(front) => {
                self.away = !front;
                if self.hidden {
                    self.look();
                }
            }
            Order::Paused(paused) => self.paused = paused,
            Order::Save => match &mut self.live {
                Some(live) => live.request_save(),
                None => report(Report::Trouble(Problem::NothingToSave)),
            },
            Order::Record(on) => {
                if let (Some(live), Some(job)) = (&mut self.live, &self.job) {
                    if on {
                        live.start_recording(job, report);
                    } else {
                        live.stop_recording(report);
                    }
                }
            }
            Order::Watch(on) => {
                self.watch = on;
                if on && let Some(live) = &self.live {
                    if live.announced {
                        report(Report::Live(live.info.clone()));
                    }
                    report(Report::Buffer(live.status()));
                }
            }
            Order::Stop => {}
        }
    }

    /// Mira si se ve el juego. Capturando no hace falta: se mira en cada imagen.
    fn look(&mut self) {
        let Some(job) = &self.job else { return };
        let covered = self.live.as_mut().is_some_and(|live| live.covered(job));
        self.hidden = covered || region(window_of(job)).is_none();
    }

    /// Para o reanuda la captura según lo que se sepa en este momento.
    fn settle(&mut self) {
        let mut away = self.stopped();
        let (Some(live), Some(job)) = (&mut self.live, &self.job) else { return };
        let (paused, still) = (live.shared.timeline.is_paused(), live.is_still());
        if (paused || still) && !away && live.sees_all() {
            // La ventana de la que se vuelve aún se ve un instante.
            away = now() - *self.back.get_or_insert_with(now) < RETURN;
        } else {
            self.back = None;
        }
        // Con el juego en segundo plano se sigue con su última imagen, si se puede.
        let hold = away && !self.paused && live.can_hold(job);
        let stop = away && !hold;
        if (paused, still) == (stop, hold) {
            return;
        }
        if !away {
            self.back = None;
        }
        // Sin esto en el registro, no habría forma de saber por qué falta algo.
        log::info!(
            "{}",
            match () {
                () if hold => "el juego está en segundo plano: se sigue con su última imagen",
                () if !stop => "sigue la captura",
                () if self.paused => "en pausa a petición del usuario",
                () => "en pausa: el juego no está delante",
            }
        );
        if still && !hold {
            live.hold_still(job, false);
        }
        live.shared.timeline.set_paused(stop);
        if hold && !still {
            live.hold_still(job, true);
        }
        if let Some(overlay) = live.overlay.as_mut().filter(|_| away) {
            overlay.rest();
        }
        if paused != stop
            && let Some(listener) = &live.listener
        {
            listener.wake();
        }
        live.due = now();
    }

    fn step(&mut self, report: &Reporter) {
        // Mientras se espera para reanudar, podría volver a ponerse algo delante.
        if self.hidden || self.back.is_some() {
            self.look();
        }
        let stopped = self.stopped();
        let Some(job) = &self.job else { return };
        let Some(live) = &mut self.live else {
            if !stopped && now() >= self.retry {
                self.start(report);
            }
            return;
        };
        if live.is_still() {
            if let Err(e) = live.still(job, self.watch, report) {
                log::error!("captura interrumpida: {e:#}");
                self.keep_recording = self.close(report);
                self.retry = now() + SECOND;
            }
            return;
        }
        // Si acaba de volver, `settle` la reanuda antes del próximo paso.
        if stopped || live.shared.timeline.is_paused() {
            live.run_saves(job, report, now());
            return;
        }
        match live.step(job, self.watch, !self.away, report) {
            Ok(Step::Continue) => {}
            Ok(Step::Hidden) => self.hidden = true,
            Ok(Step::Restart) => {
                log::info!("la imagen ha cambiado de tamaño: se reinicia la captura");
                // Un vídeo no puede cambiar de tamaño a mitad: la grabación
                // sigue en un archivo nuevo.
                self.keep_recording = self.close(report);
                self.retry = 0;
            }
            Err(e) => {
                log::error!("captura interrumpida: {e:#}");
                self.keep_recording = self.close(report);
                self.retry = now() + SECOND;
            }
        }
    }

    fn start(&mut self, report: &Reporter) {
        let Some(job) = &self.job else { return };
        match Live::new(job, report) {
            Ok(mut live) => {
                live.record_soon = std::mem::take(&mut self.keep_recording);
                let i = &live.info;
                log::info!("capturando {}×{} a {} con {}", i.width, i.height, i.fps, i.encoder);
                self.live = Some(live);
                self.attempts = 0;
            }
            Err(e) => {
                self.attempts += 1;
                self.retry = now() + SECOND / 2 * i64::from(self.attempts.min(6));
                log::warn!("intento {} de captura: {e:#}", self.attempts);
                if self.attempts == MAX_ATTEMPTS {
                    let message = format!("{e:#}");
                    let no_encoder = message.contains("codificador");
                    report(Report::Failed(if no_encoder {
                        Problem::NoEncoder
                    } else {
                        Problem::CaptureDenied
                    }));
                    self.job = None;
                }
            }
        }
    }

    /// Cierra la captura guardando lo pendiente. Devuelve si estaba grabando.
    fn close(&mut self, report: &Reporter) -> bool {
        let (Some(mut live), Some(job)) = (self.live.take(), &self.job) else { return false };
        // Un clip recién pedido no se pierde porque el juego se cierre.
        for writer in live.run_saves(job, report, i64::MAX) {
            let _ = writer.join();
        }
        let files = std::mem::take(&mut *live.shared.recording());
        let active = !files.is_empty() || live.record_soon;
        if !files.is_empty() {
            report(Report::Recording(false));
            finish(files.into_iter().map(Recording::finish), report);
        }
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Un grabador con un encargo para esa ventana. La 0 es la pantalla entera,
    /// que siempre está; la 1 no existe nunca.
    fn server(window: u64) -> Server {
        let job = Job {
            window,
            pid: 70,
            game_id: String::new(),
            game: String::new(),
            profile: String::new(),
            lang: eklypse_core::i18n::Lang::Es,
            capture: Default::default(),
            audio: Audio::default(),
            controls: Default::default(),
            accent: Default::default(),
            folder: Default::default(),
            template: String::new(),
            cache: Default::default(),
        };
        Server { job: Some(Box::new(job)), ..Server::default() }
    }

    #[test]
    fn vuelve_solo_cuando_reaparece_la_ventana() {
        let mut gone = Server { hidden: true, ..server(1) };
        gone.look();
        assert!(gone.stopped());
        // Con el juego delante hay que mirar a menudo; detrás, casi nunca.
        assert_eq!(gone.idle_wait(), 100);
        gone.away = true;
        assert_eq!(gone.idle_wait(), 1000);

        let mut back = Server { hidden: true, ..server(0) };
        back.look();
        assert!(!back.stopped());
    }

    #[test]
    fn solo_estorba_lo_que_se_pone_delante_del_juego() {
        let mut front = Front::default();
        let mut look = |pid| {
            front.saw(pid, 70);
            front
        };
        assert_eq!(look(Some(7)), Front::Unknown, "aún no se ha visto el juego delante");
        assert_eq!(look(Some(70)), Front::Game);
        assert_eq!(look(None), Front::Game, "a mitad de un cambio no hay nada delante");
        assert_eq!(look(Some(7)), Front::Other);
        assert_eq!(look(None), Front::Other, "que no haya nada delante no es haber vuelto");
        assert_eq!(look(Some(70)), Front::Game);
    }

    #[test]
    fn la_imagen_quieta_no_llena_el_clip() {
        let clip = 30 * SECOND;
        let mut behind = Behind::default();
        behind.start(100 * SECOND);
        assert!(behind.fits(114 * SECOND, clip));
        assert!(!behind.fits(115 * SECOND, clip));
        behind.end(115 * SECOND, clip);
        // Volver un momento no da otra mitad entera.
        behind.start(118 * SECOND);
        assert!(!behind.fits(118 * SECOND, clip));
        // Según lo de antes va quedando atrás, vuelve a haber sitio.
        behind.end(118 * SECOND, clip);
        behind.start(140 * SECOND);
        assert!(behind.fits(145 * SECOND, clip));
        behind.end(150 * SECOND, clip);
        assert_eq!(behind.spans.len(), 1, "lo viejo no se acumula");
    }

    #[test]
    fn cada_motivo_para_estar_parado_cuenta_por_separado() {
        let report: Reporter = Arc::new(|_| {});
        let mut s = Server { hidden: true, ..server(1) };
        // El proceso central dice que el juego está delante, pero no hay ventana.
        s.handle(Order::Foreground(true), &report);
        assert!(s.stopped());
        s.job = server(0).job;
        s.handle(Order::Paused(true), &report);
        s.handle(Order::Foreground(true), &report);
        assert!(!s.hidden && s.stopped(), "sigue en pausa porque lo ha pedido el usuario");
        s.handle(Order::Paused(false), &report);
        assert!(!s.stopped());
        s.handle(Order::Foreground(false), &report);
        assert!(s.stopped());

        // El escritorio se graba haya lo que haya delante, pero también se puede parar.
        s.job.as_mut().unwrap().pid = 0;
        assert!(!s.stopped());
        s.handle(Order::Paused(true), &report);
        assert!(s.stopped());
    }
}
