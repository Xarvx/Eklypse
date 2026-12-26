//! El bucle de captura.
//!
//! Un solo hilo captura, convierte, alimenta al codificador y recoge lo que
//! sale. Despierta una vez por fotograma del clip, aunque el juego vaya a 240.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context as _, Result};
use eklypse_core::profile::{Method, Timing};
use eklypse_core::protocol::{BufferStatus, Job, Order, Problem, Report, VideoInfo};
use windows::Win32::Foundation::{HWND, POINT, RECT, WAIT_OBJECT_0};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::Media::MediaFoundation::IMFSample;
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CreateWaitableTimerExW, GetCurrentThread,
    SetThreadPriority, SetWaitableTimer, THREAD_PRIORITY_ABOVE_NORMAL, TIMER_ALL_ACCESS,
    WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClientRect, IsIconic, IsWindow};
use windows::core::PCWSTR;

use super::audio::{Listener, layout};
use super::encoder::{Encoder, Settings};
use super::gpu::{Converter, Gpu};
use super::screen::{Grab, Screen};
use super::window::{Window, borderless};
use super::{Owned, now};
use crate::cadence::Cadence;
use crate::ring::{Ring, Spool};
use crate::save::{self, Format, Recording};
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
    recording: Mutex<Option<Recording>>,
    disk_failed: AtomicBool,
}

impl Shared {
    fn ring(&self) -> MutexGuard<'_, Ring> {
        self.ring.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn recording(&self) -> MutexGuard<'_, Option<Recording>> {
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
                if let Some(recording) = &*self.recording() {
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
struct Region {
    monitor: HMONITOR,
    /// En coordenadas del escritorio.
    rect: RECT,
}

impl Region {
    fn size(&self) -> (i32, i32) {
        (self.rect.right - self.rect.left, self.rect.bottom - self.rect.top)
    }
}

/// `None` si la ventana está minimizada o ya no existe. Con el identificador a
/// cero se graba el monitor principal entero.
fn region(window: HWND) -> Option<Region> {
    // SAFETY: consultas que admiten ventanas ya cerradas.
    unsafe {
        if window.is_invalid() {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            return Some(Region { monitor, rect: RECT::default() });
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

/// Una captura en marcha con un tamaño de imagen fijo.
struct Live {
    // El orden importa: primero se para el audio y al final se suelta la GPU.
    listener: Option<Listener>,
    source: Source,
    converter: Converter,
    encoder: Encoder,
    last: Option<IMFSample>,
    shared: Arc<Shared>,
    gpu: Gpu,
    cadence: Cadence,
    sleeper: Sleeper,
    region: Region,
    /// Cambio de tamaño visto una vez, a la espera de confirmarse.
    resized: bool,
    crop: RECT,
    info: VideoInfo,
    announced: bool,
    due: i64,
    /// Última marca aceptada: el tiempo nunca va hacia atrás.
    clock: i64,
    next_check: i64,
    next_status: i64,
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
    /// La ventana está minimizada o cerrada.
    Hidden,
}

fn window_of(job: &Job) -> HWND {
    HWND(job.window as usize as *mut _)
}

impl Live {
    fn new(job: &Job) -> Result<Self> {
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
        if capture.cursor && !drawn_by_system && !converter.can_draw_cursor() {
            log::info!("esta GPU no puede superponer el cursor");
        }

        let estimate = capture.buffer_bytes(size.0, size.1, job.audio.total_kbps());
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
            recording: Mutex::new(None),
            disk_failed: AtomicBool::new(false),
        });
        let listener = Listener::start(&job.audio, job.pid, shared.clone());
        let start = now();
        Ok(Self {
            listener,
            source,
            converter,
            encoder,
            last: None,
            shared,
            gpu,
            cadence: Cadence::new(capture.fps, capture.timing == Timing::Constant),
            sleeper: Sleeper::new(),
            region,
            resized: false,
            crop,
            info,
            announced: false,
            due: start,
            clock: 0,
            next_check: start,
            next_status: start,
            saves: Vec::new(),
            record_soon: false,
            lost_until: 0,
        })
    }

    fn step(&mut self, job: &Job, watch: bool, report: &Reporter) -> Result<Step> {
        self.sleeper.until(self.due);
        let period = self.cadence.period();
        let grabbed = self.grab(period)?;
        let real = now();
        match grabbed {
            Grab::Frame(texture, shown) => {
                let time = self.shared.timeline.at(shown).unwrap_or(self.clock);
                let time = time.max(self.clock);
                self.clock = time;
                if let Some(slot) = self.cadence.place(time) {
                    if let Some(last) = &self.last {
                        for n in 0..slot.repeats {
                            self.encoder.feed(last, self.cadence.repeat_time(slot, n))?;
                        }
                    }
                    if let Some((sample, target, slice)) = self.encoder.blank() {
                        let cursor = match &self.source {
                            Source::Screen(Some(s)) => s.cursor.as_ref().zip(s.cursor_at),
                            _ => None,
                        };
                        self.converter.convert(&texture, self.crop, cursor, &target, slice)?;
                        self.encoder.feed(&sample, slot.time)?;
                        self.last = Some(sample);
                    } else {
                        self.encoder.dropped += 1;
                    }
                }
            }
            Grab::Same => {
                let time = self.shared.timeline.current();
                if let Some(time) = self.cadence.idle(time)
                    && let Some(last) = &self.last
                {
                    self.encoder.feed(last, time)?;
                }
            }
        }
        match &mut self.source {
            Source::Screen(Some(s)) => s.release(),
            Source::Window(w) => w.release(),
            Source::Screen(None) => {}
        }
        // Se despierta algo antes de que toque: el resto lo espera la GPU, y
        // así la captura se engancha al ritmo del juego.
        self.due = (self.due + period).max(real + period * 6 / 10);
        self.collect()?;
        if !self.announced && self.encoder.params.complete(job.capture.codec) {
            self.announced = true;
            report(Report::Live(self.info.clone()));
        }
        if self.record_soon && self.announced {
            self.record_soon = false;
            self.start_recording(job, report);
        }
        self.housekeeping(job, watch, report, real)
    }

    fn grab(&mut self, period: i64) -> Result<Grab> {
        let slot = match &mut self.source {
            Source::Window(window) => return Ok(window.next()?),
            Source::Screen(slot) => slot,
        };
        let Some(screen) = slot else {
            // Se perdió al cambiar de modo de vídeo o al salir el bloqueo.
            if now() >= self.lost_until {
                self.lost_until = now() + SECOND / 4;
                *slot = Screen::new(&self.gpu, true)
                    .inspect_err(|e| log::debug!("la pantalla aún no está lista: {e}"))
                    .ok();
            }
            return Ok(Grab::Same);
        };
        let wait = (period / 10_000 + 1) as u32;
        match screen.next(&self.gpu, wait) {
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

    /// Lleva al búfer lo que el codificador tenga listo.
    fn collect(&mut self) -> Result<()> {
        let (shared, codec) = (&self.shared, self.info.codec);
        self.encoder.drain(|frame| {
            shared.store(0, frame.time, frame.data.len() + 64, |out| {
                nal::append(codec, frame.data, out) || frame.key
            });
            Ok(())
        })
    }

    fn housekeeping(
        &mut self,
        job: &Job,
        watch: bool,
        report: &Reporter,
        real: i64,
    ) -> Result<Step> {
        self.run_saves(job, report, real);
        if watch && real >= self.next_status {
            self.next_status = real + SECOND;
            report(Report::Buffer(self.status()));
        }
        if self.shared.disk_failed.swap(false, Ordering::Relaxed) {
            report(Report::Trouble(Problem::DiskFull));
        }
        let failed = self.shared.recording().as_ref().is_some_and(Recording::failed);
        if failed {
            self.stop_recording(report);
        }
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
        let recording = self.shared.recording().as_ref().map(|r| r.started);
        let ring = self.shared.ring();
        BufferStatus {
            seconds: ring.seconds(),
            bytes: ring.bytes(),
            levels: ring.per_second(),
            dropped: self.encoder.dropped,
            recording: recording
                .map(|s| (self.shared.timeline.current() - s) as f32 / SECOND as f32),
        }
    }

    fn format(&self, job: &Job) -> Format {
        Format {
            width: self.info.width,
            height: self.info.height,
            fps: self.info.fps,
            codec: self.info.codec,
            params: self.encoder.params.clone(),
            audio: layout(&job.audio),
        }
    }

    fn request_save(&mut self) {
        let to = self.shared.timeline.current();
        // Dos pulsaciones seguidas son un solo clip.
        if self.saves.iter().any(|(_, t)| to - t < SECOND / 2) {
            return;
        }
        // Margen para que lleguen el sonido y los fotogramas en curso.
        self.saves.push((now() + SECOND * 35 / 100, to));
    }

    fn run_saves(&mut self, job: &Job, report: &Reporter, real: i64) -> Vec<JoinHandle<()>> {
        let mut writers = Vec::new();
        while let Some(i) = self.saves.iter().position(|(due, _)| *due <= real) {
            let (_, to) = self.saves.remove(i);
            let from = to - i64::from(job.capture.seconds) * SECOND;
            let shot = self.shared.ring().snapshot(from, to);
            let (format, job, report) = (self.format(job), job.clone(), report.clone());
            let write = move || {
                let result = shot.and_then(|shot| save::clip(&shot, &format, &job, to));
                finish(result, &report);
            };
            match thread::Builder::new().name("guardar".into()).spawn(write) {
                Ok(writer) => writers.push(writer),
                Err(e) => log::error!("no se pudo lanzar el guardado: {e}"),
            }
        }
        writers
    }

    fn start_recording(&mut self, job: &Job, report: &Reporter) {
        let mut slot = self.shared.recording();
        if slot.is_some() {
            return;
        }
        if !self.announced {
            self.record_soon = true;
            return;
        }
        match Recording::start(&self.format(job), job, self.shared.timeline.current()) {
            Ok(recording) => {
                *slot = Some(recording);
                self.encoder.force_key();
                report(Report::Recording(true));
            }
            Err(e) => report(Report::Trouble(save::problem(&e))),
        }
    }

    fn stop_recording(&mut self, report: &Reporter) {
        self.record_soon = false;
        if let Some(recording) = self.shared.recording().take() {
            report(Report::Recording(false));
            let report = report.clone();
            thread::spawn(move || finish(recording.finish(), &report));
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        // Antes que nada, el hilo de audio: usa el búfer y la línea de tiempo.
        self.listener = None;
    }
}

fn finish(result: io::Result<eklypse_core::protocol::SavedClip>, report: &Reporter) {
    match result {
        Ok(clip) => report(Report::Saved(Box::new(clip))),
        Err(e) => {
            log::error!("no se pudo guardar: {e}");
            report(Report::Trouble(save::problem(&e)));
        }
    }
}

/// Recorte dentro del monitor, siempre par y sin salirse.
fn crop_of(region: &Region, gpu: &Gpu) -> RECT {
    let d = gpu.desktop;
    let (w, h) = (d.right - d.left, d.bottom - d.top);
    if region.rect == RECT::default() {
        return RECT { left: 0, top: 0, right: w, bottom: h };
    }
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
    away: bool,
    paused: bool,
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
        // Capturando, las órdenes se miran de paso. Parado, se duerme de verdad.
        let next = if server.running() {
            orders.try_recv().map_err(|e| e == TryRecvError::Disconnected)
        } else {
            let wait = Duration::from_millis(server.idle_wait());
            orders.recv_timeout(wait).map_err(|e| e == RecvTimeoutError::Disconnected)
        };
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
    fn running(&self) -> bool {
        self.live.is_some() && !self.away && !self.paused
    }

    fn idle_wait(&self) -> u64 {
        match (&self.live, &self.job) {
            (Some(live), _) if !live.saves.is_empty() => 50,
            (None, Some(_)) if !self.away && !self.paused => 100,
            _ => 1000,
        }
    }

    fn handle(&mut self, order: Order, report: &Reporter) {
        match order {
            Order::Start(job) => {
                // Mismo juego y ajustes, otra ventana: se conserva lo grabado
                // siempre que el tamaño no cambie; de eso se ocupa `step`.
                let same = self.job.as_ref().is_some_and(|old| {
                    old.pid == job.pid && old.capture == job.capture && old.audio == job.audio
                });
                if !same {
                    self.close(report);
                    self.keep_recording = false;
                }
                self.job = Some(job);
                self.attempts = 0;
                self.retry = 0;
                self.away = false;
            }
            Order::Foreground(front) => {
                self.away = !front;
                self.sync_pause();
            }
            Order::Paused(paused) => {
                self.paused = paused;
                self.sync_pause();
            }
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

    fn sync_pause(&mut self) {
        if let Some(live) = &mut self.live {
            live.shared.timeline.set_paused(self.away || self.paused);
            if let Some(listener) = &live.listener {
                listener.wake();
            }
            live.due = now();
        }
    }

    fn step(&mut self, report: &Reporter) {
        let Some(job) = &self.job else { return };
        let running = self.running();
        let Some(live) = &mut self.live else {
            if !self.away && !self.paused && now() >= self.retry {
                self.start(report);
            }
            return;
        };
        if !running {
            live.run_saves(job, report, now());
            return;
        }
        match live.step(job, self.watch, report) {
            Ok(Step::Continue) => {}
            Ok(Step::Hidden) => {
                // Al volver al primer plano, el proceso central avisa.
                self.away = true;
                self.sync_pause();
            }
            Ok(Step::Restart) => {
                log::info!("el juego ha cambiado de tamaño: se reinicia la captura");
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
        match Live::new(job) {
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
        let recording = live.shared.recording().take();
        let active = recording.is_some() || live.record_soon;
        if let Some(recording) = recording {
            report(Report::Recording(false));
            finish(recording.finish(), report);
        }
        active
    }
}
