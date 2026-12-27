//! Banco de pruebas de extremo a extremo.
//!
//! Abre una ventana propia que dibuja un código de barras distinto en cada
//! fotograma y, una vez por segundo, un destello acompañado de un pitido casi
//! inaudible. La graba con el motor real, descodifica el clip y comprueba el
//! orden de las imágenes, los saltos y la sincronía con el sonido.
//!
//! `cargo run --release -p eklypse-recorder --example banco -- [opciones]`
//!
//! Opciones: `segundos=8 fps=60 codec=hevc metodo=ventana ritmo=variable
//! disco=si cambio=si salida=carpeta conservar=si comprobar=archivo`
//!
//! `metodo=ventana oculta=si` deja la ventana detrás de las demás, sin estorbar.
//!
//! Con `juego=Nombre.exe` graba la ventana de un programa que ya esté abierto,
//! sin abrir nada ni molestarle, y cuenta qué ha sido de cada imagen.
//!
//! El sonido: `micro=si programas=uno.exe,otro.exe pistas=si` dicen qué se oye.
//! `voces=si` abre además dos programas que emiten un tono cada uno, los enciende
//! y los apaga a mitad del clip y comprueba qué se oye en cada pista.

#[cfg(not(windows))]
fn main() {
    eprintln!("El banco solo funciona en Windows.");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("ventana") => stage::run(),
        Some("tono") => stage::sing(args.next().and_then(|a| a.parse().ok()).unwrap_or(1000.0)),
        _ => bench::run(),
    }
}

/// La ventana que hace de juego.
#[cfg(windows)]
mod stage {
    use std::io::Write as _;

    use anyhow::Result;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Dwm::DwmFlush;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::Media::Audio::*;
    use windows::Win32::System::Com::*;
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Performance::*;
    use windows::Win32::UI::HiDpi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    pub const BIT: i32 = 40;
    pub const BITS: i32 = 16;
    pub const FLASH_TOP: i32 = 200;

    fn seconds() -> f64 {
        let (mut t, mut f) = (0, 0);
        unsafe {
            let _ = QueryPerformanceCounter(&mut t);
            let _ = QueryPerformanceFrequency(&mut f);
        }
        t as f64 / f as f64
    }

    extern "system" fn procedure(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    pub fn run() -> Result<()> {
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let instance = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance.into(),
                lpszClassName: w!("EklypseBanco"),
                ..Default::default()
            };
            RegisterClassW(&class);
            // Encima de todo pero sin robar el foco a quien esté trabajando. Una
            // ventana de herramientas no estorba, pero Windows no deja capturarla
            // por separado.
            let alone = std::env::args().any(|a| a == "sola");
            // Detrás de todo tampoco estorba.
            let hidden = std::env::args().any(|a| a == "oculta");
            let kind = match (alone, hidden) {
                (true, true) => WS_EX_APPWINDOW,
                (true, false) => WS_EX_TOPMOST | WS_EX_APPWINDOW,
                _ => WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            };
            // «activa» sí toma el foco: hace de juego para el programa entero.
            let active = std::env::args().any(|a| a == "activa");
            let big = std::env::args().any(|a| a == "grande");
            let (wide, tall) = if big { (1920, 1080) } else { (1280, 720) };
            let quiet = if active { WINDOW_EX_STYLE(0) } else { WS_EX_NOACTIVATE };
            let window = CreateWindowExW(
                quiet | kind,
                w!("EklypseBanco"),
                w!("Banco de Eklypse"),
                WS_POPUP,
                if active { 0 } else { 160 },
                if active { 0 } else { 120 },
                wide,
                tall,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            if hidden {
                let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                SetWindowPos(window, Some(HWND_BOTTOM), 0, 0, 0, 0, flags)?;
            }
            let _ = ShowWindow(window, if active { SW_SHOW } else { SW_SHOWNOACTIVATE });
            if active {
                let _ = SetForegroundWindow(window);
            }
            println!("{}", window.0 as usize);
            std::io::stdout().flush()?;
            std::thread::spawn(move || {
                // Un tono de 1 kHz muy flojo mientras dura el destello.
                let loud = if hidden { 0.002 } else { 0.01 };
                let beep = |at: f64| if at.fract() < 0.1 { loud } else { 0.0 };
                if let Err(e) = play(1000.0, beep) {
                    eprintln!("sin sonido de prueba: {e}");
                }
            });
            leave_with_the_bench();
            let resize_at = std::env::args().skip(2).find_map(|a| a.parse::<f64>().ok());
            let start = seconds();
            let mut resized = false;

            let dc = GetDC(Some(window));
            let memory = CreateCompatibleDC(Some(dc));
            let bitmap = CreateCompatibleBitmap(dc, wide, tall);
            SelectObject(memory, bitmap.into());
            let brush = |r: u32, g: u32, b: u32| CreateSolidBrush(COLORREF(r | g << 8 | b << 16));
            let (white, black) = (brush(255, 255, 255), brush(0, 0, 0));
            let (red, blue) = (brush(200, 30, 30), brush(30, 60, 200));
            let mut frame = 0u32;
            loop {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
                let now = seconds();
                if let Some(at) = resize_at
                    && !resized
                    && now - start > at
                {
                    resized = true;
                    let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                    let _ = SetWindowPos(window, None, 0, 0, 960, 540, flags);
                }
                let all = RECT { left: 0, top: 0, right: wide, bottom: tall };
                FillRect(memory, &all, brush_for(frame, red, blue));
                for i in 0..BITS {
                    let on = frame >> i & 1 == 1;
                    let r = RECT { left: i * BIT, top: 0, right: (i + 1) * BIT, bottom: BIT };
                    FillRect(memory, &r, if on { white } else { black });
                }
                let flash = now.fract() < 0.1;
                let r = RECT { left: 0, top: FLASH_TOP, right: 200, bottom: FLASH_TOP + 100 };
                FillRect(memory, &r, if flash { white } else { black });
                // Movimiento de relleno para que el codificador trabaje.
                for i in 0..40 {
                    let x = (frame as i32 * (3 + i % 7) + i * 97) % 1280;
                    let r =
                        RECT { left: x, top: 320 + i * 10, right: x + 60, bottom: 329 + i * 10 };
                    FillRect(memory, &r, if i % 2 == 0 { white } else { blue });
                }
                let _ = BitBlt(dc, 0, 0, wide, tall, Some(memory), 0, 0, SRCCOPY);
                let _ = GdiFlush();
                frame = frame.wrapping_add(1);
                let _ = DwmFlush();
            }
        }
    }

    fn brush_for(frame: u32, a: HBRUSH, b: HBRUSH) -> HBRUSH {
        if (frame / 120).is_multiple_of(2) { a } else { b }
    }

    /// Se cierra cuando el banco cierra su extremo de la tubería.
    fn leave_with_the_bench() {
        std::thread::spawn(|| {
            let mut line = String::new();
            while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {}
            std::process::exit(0);
        });
    }

    /// Hace de otro programa: un tono continuo que casi no se oye.
    pub fn sing(pitch: f64) -> Result<()> {
        leave_with_the_bench();
        play(pitch, |_| 0.002)
    }

    /// Un tono con el volumen que toque en cada instante.
    fn play(pitch: f64, volume: impl Fn(f64) -> f32) -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let format = WAVEFORMATEX {
                wFormatTag: 3,
                nChannels: 2,
                nSamplesPerSec: 48_000,
                nAvgBytesPerSec: 384_000,
                nBlockAlign: 8,
                wBitsPerSample: 32,
                cbSize: 0,
            };
            let flags =
                AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 2_000_000, 0, &format, None)?;
            let size = client.GetBufferSize()?;
            let clock: IAudioClock = client.GetService()?;
            let rate = clock.GetFrequency()? as f64;
            let render: IAudioRenderClient = client.GetService()?;
            client.Start()?;
            let mut written = 0u64;
            loop {
                let free = size - client.GetCurrentPadding()?;
                // Cuándo saldrá por los altavoces la próxima muestra que se escriba.
                let (mut played, mut at) = (0, 0);
                clock.GetPosition(&mut played, Some(&mut at))?;
                let ahead = written as f64 / 48_000.0 - played as f64 / rate;
                let heard = at as f64 / 1e7 + ahead;
                let data = render.GetBuffer(free)?.cast::<[f32; 2]>();
                for i in 0..free {
                    let turns = (written as f64 + f64::from(i)) / 48_000.0 * pitch;
                    let wave = (turns.fract() * std::f64::consts::TAU).sin() as f32;
                    let loud = volume(heard + f64::from(i) / 48_000.0);
                    *data.add(i as usize) = [wave * loud; 2];
                }
                written += u64::from(free);
                render.ReleaseBuffer(free, 0)?;
                std::thread::sleep(std::time::Duration::from_millis(40));
            }
        }
    }
}

#[cfg(windows)]
mod bench {
    use std::collections::HashMap;
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result, bail, ensure};
    use eklypse_core::i18n::Lang;
    use eklypse_core::profile::{AppSound, Audio, Buffer, Capture, Codec, Method, Timing};
    use eklypse_core::protocol::{Job, Order, Report, SavedClip};
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::ProcessStatus::*;
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::{BOOL, HSTRING, PWSTR};

    use super::stage::{BIT, BITS, FLASH_TOP};

    /// Los tonos de `voces=si`, lejos entre sí y del pitido de la ventana.
    const VOICES: [(&str, f64); 2] = [("banco-voz-1.exe", 700.0), ("banco-voz-2.exe", 1900.0)];

    struct Stage(Child);

    /// Abre una copia del banco con otro nombre, que Windows ve como otro programa.
    fn singer(folder: &Path, (name, pitch): (&str, f64)) -> Result<Stage> {
        let copy = folder.join(name);
        std::fs::create_dir_all(folder)?;
        std::fs::copy(std::env::current_exe()?, &copy)?;
        let mut command = Command::new(copy);
        command.args(["tono", &pitch.to_string()]).stdin(Stdio::piped());
        Ok(Stage(command.spawn()?))
    }

    impl Drop for Stage {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn cpu() -> Duration {
        let (mut a, mut b) = (FILETIME::default(), FILETIME::default());
        let (mut kernel, mut user) = (FILETIME::default(), FILETIME::default());
        unsafe {
            let _ = GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut kernel, &mut user);
        }
        let ticks = |t: FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
        Duration::from_nanos((ticks(kernel) + ticks(user)) * 100)
    }

    fn memory() -> (f64, f64) {
        let mut info = PROCESS_MEMORY_COUNTERS::default();
        unsafe {
            let size = size_of_val(&info) as u32;
            let _ = K32GetProcessMemoryInfo(GetCurrentProcess(), &mut info, size);
        }
        (info.WorkingSetSize as f64 / 1e6, info.PagefileUsage as f64 / 1e6)
    }

    fn wait<T>(
        reports: &Receiver<Report>,
        seconds: u64,
        mut pick: impl FnMut(&Report) -> Option<T>,
    ) -> Result<T> {
        let end = Instant::now() + Duration::from_secs(seconds);
        loop {
            let left = end.saturating_duration_since(Instant::now());
            let report = reports.recv_timeout(left).context("el grabador no contesta")?;
            if let Some(found) = pick(&report) {
                return Ok(found);
            }
            if let Report::Failed(p) | Report::Trouble(p) = &report {
                bail!("el grabador avisa: {p:?}");
            }
        }
    }

    pub fn run() -> Result<()> {
        struct Log;
        impl log::Log for Log {
            fn enabled(&self, m: &log::Metadata<'_>) -> bool {
                m.target().starts_with("eklypse")
            }
            fn log(&self, r: &log::Record<'_>) {
                if self.enabled(r.metadata()) {
                    eprintln!("  [{}] {}", r.level(), r.args());
                }
            }
            fn flush(&self) {}
        }
        let _ = log::set_logger(&Log).map(|()| log::set_max_level(log::LevelFilter::Debug));

        let options: HashMap<String, String> = std::env::args()
            .skip(1)
            .filter_map(|a| a.split_once('=').map(|(k, v)| (k.to_owned(), v.to_owned())))
            .collect();
        let get = |key: &str| options.get(key).map_or("", String::as_str);
        let seconds: u32 = get("segundos").parse().unwrap_or(8);
        let fps: u32 = get("fps").parse().unwrap_or(60);
        let variable = get("ritmo") == "variable";
        // Solo comprobar un archivo que ya existe, por ejemplo uno recodificado.
        if let Some(path) = options.get("comprobar") {
            unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
            let path = PathBuf::from(path);
            let bytes = std::fs::metadata(&path)?.len();
            let clip =
                SavedClip { path, game: String::new(), seconds: 1.0, bytes, recording: false };
            return check("archivo", &clip, fps, true);
        }
        let folder = match get("salida") {
            "" => std::env::temp_dir().join("eklypse-banco"),
            path => PathBuf::from(path),
        };

        let borrowed = options.get("juego").map(|name| find(name)).transpose()?;
        let (stage, window, pid) = if let Some((window, pid)) = borrowed {
            (None, window, pid)
        } else {
            let mut command = Command::new(std::env::current_exe()?);
            command.arg("ventana").stdin(Stdio::piped()).stdout(Stdio::piped());
            if get("cambio") == "si" {
                command.arg(format!("{}", f64::from(seconds) / 2.0));
            }
            if get("metodo") == "ventana" {
                command.arg("sola");
            }
            if get("oculta") == "si" {
                command.arg("oculta");
            }
            let mut stage = Stage(command.spawn()?);
            let mut line = String::new();
            BufReader::new(stage.0.stdout.take().context("sin salida")?).read_line(&mut line)?;
            let pid = stage.0.id();
            (Some(stage), line.trim().parse()?, pid)
        };

        let capture = Capture {
            seconds,
            fps,
            codec: if get("codec") == "hevc" { Codec::Hevc } else { Codec::H264 },
            method: match get("metodo") {
                "ventana" => Method::Window,
                "pantalla" => Method::Screen,
                _ => Method::Auto,
            },
            timing: if variable { Timing::Variable } else { Timing::Constant },
            buffer: if get("disco") == "si" { Buffer::Disk } else { Buffer::Memory },
            ..Capture::default()
        };
        let voices = get("voces") == "si";
        let mut apps: Vec<AppSound> = get("programas")
            .split(',')
            .filter(|name| !name.is_empty())
            .map(|name| AppSound::new(name, ""))
            .collect();
        let mut singers = Vec::new();
        if voices {
            apps.extend(VOICES.map(|(name, _)| AppSound::new(name, "")));
            singers.push(singer(&folder, VOICES[0])?);
        }
        let mut job = Job {
            window,
            pid,
            game_id: "banco".into(),
            game: "Banco de pruebas".into(),
            profile: "Principal".into(),
            lang: Lang::Es,
            capture,
            audio: Audio {
                mic: get("micro") == "si",
                separate: voices || get("pistas") == "si",
                apps,
                ..Audio::default()
            },
            folder: folder.clone(),
            template: "{game} {profile}".into(),
            cache: folder.join("cache"),
        };

        let (orders, inbox) = channel();
        let (outbox, reports) = channel();
        let engine = std::thread::spawn(move || {
            eklypse_recorder::run(inbox, move |r| {
                let _ = outbox.send(r);
            });
        });
        let begin = Instant::now();
        orders.send(Order::Start(Box::new(job.clone())))?;
        let info = wait(&reports, 15, |r| match r {
            Report::Live(info) => Some(info.clone()),
            _ => None,
        })?;
        println!(
            "en marcha en {:.0} ms: {}×{} a {} fps, {}{}",
            begin.elapsed().as_secs_f64() * 1e3,
            info.width,
            info.height,
            info.fps,
            info.encoder,
            if info.on_disk { ", búfer en disco" } else { "" }
        );

        std::thread::sleep(Duration::from_secs(1));
        orders.send(Order::Record(true))?;
        let (cpu0, t0) = (cpu(), Instant::now());
        if voices {
            // El segundo se abre con la captura en marcha y a los tres cuartos se
            // apaga el primero y se le dobla el volumen a ese.
            let part = Duration::from_secs(1 + u64::from(seconds)) / 4;
            singers.push(singer(&folder, VOICES[1])?);
            std::thread::sleep(part * 3);
            let apps = &mut job.audio.apps;
            let last = apps.len() - 1;
            (apps[last - 1].on, apps[last].volume) = (false, 2.0);
            orders.send(Order::Start(Box::new(job)))?;
            std::thread::sleep(part);
        } else {
            std::thread::sleep(Duration::from_secs(u64::from(seconds) + 1));
        }
        let used = (cpu() - cpu0).as_secs_f64() / t0.elapsed().as_secs_f64();
        let (resident, private) = memory();
        println!(
            "grabando: {:.2} % de un núcleo, {resident:.0} MB residentes, {private:.0} MB privados",
            used * 100.0
        );

        // Una pausa como la de un Alt+Tab no debe dejar un hueco en el clip.
        orders.send(Order::Foreground(false))?;
        let (cpu0, t0) = (cpu(), Instant::now());
        std::thread::sleep(Duration::from_millis(1500));
        let idle = (cpu() - cpu0).as_secs_f64() / t0.elapsed().as_secs_f64();
        println!("en pausa: {:.2} % de un núcleo", idle * 100.0);
        orders.send(Order::Foreground(true))?;
        std::thread::sleep(Duration::from_secs(1));

        orders.send(Order::Watch(true))?;
        let status = wait(&reports, 5, |r| match r {
            Report::Buffer(b) if b.seconds > 0.0 => Some(b.clone()),
            _ => None,
        })?;
        println!(
            "búfer: {:.1} s, {:.1} MB, {} imágenes perdidas, niveles {:?}",
            status.seconds,
            status.bytes as f64 / 1e6,
            status.dropped,
            status.levels
        );

        let asked = Instant::now();
        orders.send(Order::Save)?;
        let saved = |recording: bool| {
            move |r: &Report| match r {
                Report::Saved(clip) if clip.recording == recording => Some((**clip).clone()),
                _ => None,
            }
        };
        let clip = wait(&reports, 10, saved(false))?;
        println!("clip en {:.0} ms", asked.elapsed().as_secs_f64() * 1e3);
        orders.send(Order::Record(false))?;
        let recording = wait(&reports, 10, saved(true))?;
        orders.send(Order::Stop)?;
        engine.join().ok().context("el grabador ha fallado")?;
        drop((stage, singers));

        unsafe { MFStartup(MF_VERSION, MFSTARTUP_LITE)? };
        if info.codec == Codec::Hevc {
            println!("{}", inspect(&clip.path)?);
        }
        // De un juego de verdad no se sabe qué debería verse.
        let result = if borrowed.is_some() {
            Ok(())
        } else {
            check("clip", &clip, fps, variable)
                .and_then(|()| check("grabación", &recording, fps, variable))
        };
        if borrowed.is_some() {
            println!("{}", rhythm(&clip.path, fps)?);
        }
        let heard = tracks(&clip.path)?;
        for (name, track) in &heard {
            println!("pista «{name}»: {track}");
        }
        let result = result.and_then(|()| if voices { chosen(&heard) } else { Ok(()) });
        if get("conservar") == "si" {
            println!("archivos en {}", folder.display());
        } else {
            let _ = std::fs::remove_dir_all(&folder);
        }
        result
    }

    /// La ventana más grande de un programa abierto.
    fn find(name: &str) -> Result<(u64, u32)> {
        struct Search<'a> {
            name: &'a str,
            best: (i32, u64, u32),
        }
        extern "system" fn each(window: HWND, data: LPARAM) -> BOOL {
            // SAFETY: `data` apunta a la búsqueda, que vive durante la llamada.
            unsafe {
                let search = &mut *(data.0 as *mut Search<'_>);
                let (mut pid, mut area) = (0, RECT::default());
                GetWindowThreadProcessId(window, Some(&mut pid));
                let _ = GetClientRect(window, &mut area);
                let size = area.right * area.bottom;
                if IsWindowVisible(window).as_bool()
                    && size > search.best.0
                    && let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
                {
                    let (mut path, mut len) = ([0u16; 1024], 1024);
                    let path_ptr = PWSTR(path.as_mut_ptr());
                    let _ =
                        QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path_ptr, &mut len);
                    let _ = CloseHandle(process);
                    let path = String::from_utf16_lossy(&path[..len as usize]);
                    if Path::new(&path)
                        .file_name()
                        .is_some_and(|n| n.eq_ignore_ascii_case(search.name))
                    {
                        search.best = (size, window.0 as u64, pid);
                    }
                }
            }
            true.into()
        }
        let mut search = Search { name, best: (0, 0, 0) };
        // SAFETY: la función solo usa `search` mientras dura la llamada.
        unsafe { EnumWindows(Some(each), LPARAM((&raw mut search) as isize))? };
        ensure!(search.best.1 != 0, "{name} no está abierto");
        Ok((search.best.1, search.best.2))
    }

    /// Cuánto dura cada imagen en el índice: con ritmo fijo, siempre lo mismo.
    fn rhythm(path: &Path, fps: u32) -> Result<String> {
        let movie = eklypse_mp4::Movie::read(&mut std::fs::File::open(path)?)?;
        let track = movie.video().context("sin vídeo")?;
        let mut lengths = std::collections::BTreeMap::new();
        for s in &track.samples {
            let slots = f64::from(s.duration) * f64::from(fps) / f64::from(track.timescale);
            *lengths.entry((slots * 10.0).round() as i64).or_insert(0) += 1;
        }
        Ok(format!(
            "índice: {} imágenes; duración en décimas (veces): {lengths:?}",
            track.samples.len()
        ))
    }

    /// Lo que dice el índice, por si Windows no sabe descodificar el formato.
    fn inspect(path: &Path) -> Result<String> {
        let movie = eklypse_mp4::Movie::read(&mut std::fs::File::open(path)?)?;
        let track = movie.video().context("sin vídeo")?;
        let keys = movie.keys();
        Ok(format!(
            "índice: {} imágenes de {}×{}, {:.2} s, {} claves cada {:.2} s",
            track.samples.len(),
            track.size.0,
            track.size.1,
            movie.seconds(),
            keys.len(),
            keys.get(1).copied().unwrap_or_default()
        ))
    }

    /// Descodifica el archivo con Media Foundation, como haría un reproductor.
    fn check(name: &str, clip: &SavedClip, fps: u32, variable: bool) -> Result<()> {
        println!(
            "\n{name}: {:.2} s, {:.1} MB ({:.1} Mb/s)",
            clip.seconds,
            clip.bytes as f64 / 1e6,
            clip.bytes as f64 * 8e-6 / f64::from(clip.seconds)
        );
        let frames = video(&clip.path)?;
        ensure!(frames.len() > 10, "solo {} imágenes", frames.len());
        let numbers: Vec<i64> = frames.iter().map(|f| i64::from(f.number)).collect();
        let steps: Vec<i64> = numbers.windows(2).map(|w| w[1] - w[0]).collect();
        let back = steps.iter().filter(|s| **s < 0).count();
        let mut histogram: HashMap<i64, u32> = HashMap::new();
        for s in &steps {
            *histogram.entry(*s).or_default() += 1;
        }
        let mut histogram: Vec<_> = histogram.into_iter().collect();
        histogram.sort_unstable();
        println!("  {} imágenes; avance entre ellas (paso: veces) {histogram:?}", frames.len());
        let gaps: Vec<f64> =
            frames.windows(2).map(|w| (w[1].time - w[0].time) as f64 / 1e4).collect();
        let (min, max) = gaps.iter().fold((f64::MAX, 0f64), |(a, b), g| (a.min(*g), b.max(*g)));
        println!("  separación entre {min:.2} y {max:.2} ms");
        ensure!(back == 0, "{back} imágenes fuera de orden");
        let period = 1000.0 / f64::from(fps);
        if !variable {
            ensure!((min - period).abs() < 0.2 && (max - period).abs() < 0.2, "ritmo irregular");
        }

        let edges = |on: Vec<(i64, bool)>| -> Vec<f64> {
            on.windows(2).filter(|w| !w[0].1 && w[1].1).map(|w| w[1].0 as f64 / 1e4).collect()
        };
        let flashes = edges(frames.iter().map(|f| (f.time, f.flash)).collect());
        let sound = audio(&clip.path)?;
        if std::env::args().any(|a| a == "detalle=si") {
            let mut from = 0;
            for w in sound.windows(2).filter(|w| w[0].1 != w[1].1) {
                let at = w[1].0 / 10_000;
                println!(
                    "    {} desde {from} hasta {at} ms",
                    if w[0].1 { "tono" } else { "silencio" }
                );
                from = at;
            }
        }
        let beeps = edges(sound);
        let offsets: Vec<f64> = flashes
            .iter()
            .filter_map(|f| beeps.iter().map(|b| b - f).min_by(|a, b| a.abs().total_cmp(&b.abs())))
            .filter(|d| d.abs() < 400.0)
            .collect();
        println!(
            "  {} destellos, {} pitidos; sonido respecto a imagen (ms): {:?}",
            flashes.len(),
            beeps.len(),
            offsets.iter().map(|d| d.round()).collect::<Vec<_>>()
        );
        ensure!(offsets.len() >= 2, "no se oyen los pitidos");
        // Si faltaran trozos, cada pitido saldría partido en varios.
        ensure!(beeps.len().abs_diff(flashes.len()) <= 1, "el sonido llega cortado");
        let mean = offsets.iter().sum::<f64>() / offsets.len() as f64;
        ensure!(mean.abs() < 60.0, "desfase medio de {mean:.0} ms");
        Ok(())
    }

    /// Lo que se oye en una pista, por medios segundos.
    struct Heard {
        /// Volumen en decibelios.
        level: Vec<f64>,
        /// Fuerza de cada uno de los tonos de prueba.
        tones: Vec<[f64; 2]>,
    }

    impl std::fmt::Display for Heard {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let mut sorted = self.level.clone();
            sorted.sort_by(f64::total_cmp);
            let at =
                |q: f64| sorted.get((sorted.len() as f64 * q) as usize).copied().unwrap_or(-120.0);
            let time = self.level.len() as f64 / 2.0;
            write!(
                f,
                "{time:.1} s, de {:.0} a {:.0} dB (lo normal, {:.0})",
                at(0.0),
                at(0.99),
                at(0.5)
            )
        }
    }

    /// Mide todas las pistas de sonido. Solo números: ni se oye ni se guarda nada.
    fn tracks(path: &Path) -> Result<Vec<(String, Heard)>> {
        let data = std::fs::read(path)?;
        let movie = eklypse_mp4::Movie::read(&mut std::io::Cursor::new(&data))?;
        let mut out = Vec::new();
        for (track, places) in std::iter::zip(movie.tracks, movie.offsets) {
            if track.size.0 != 0 {
                continue;
            }
            // Cada una en un archivo aparte: Windows las numera a su manera.
            let alone = path.with_extension("pista.mp4");
            let mut file = std::fs::File::create(&alone)?;
            let (sizes, name) = (track.samples.clone(), track.name.clone());
            eklypse_mp4::write(&mut file, &[track], &Default::default(), |file, _, i| {
                let at = places[i] as usize;
                file.write_all(&data[at..at + sizes[i].size as usize])
            })?;
            drop(file);
            let mut sound: Vec<f64> = Vec::new();
            each(&reader(&alone, Some(0))?, |_, data| {
                let left = data.as_chunks::<8>().0.iter();
                sound.extend(left.map(|s| f64::from(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))));
                Ok(())
            })?;
            let _ = std::fs::remove_file(alone);
            let mut heard = Heard { level: Vec::new(), tones: Vec::new() };
            for half in sound.as_chunks::<24_000>().0 {
                let energy = half.iter().map(|s| s * s).sum::<f64>() / half.len() as f64;
                heard.level.push(10.0 * energy.max(1e-12).log10());
                // Por trozos cortos: al ajustar los relojes el tono se desvía un pelo
                // y en uno largo se anularía a sí mismo.
                let parts = half.as_chunks::<2_400>().0;
                heard.tones.push(VOICES.map(|(_, pitch)| {
                    let strength = |part: &[f64; 2_400]| {
                        let turn = |n: usize| n as f64 / 48_000.0 * pitch * std::f64::consts::TAU;
                        let sum = |wave: fn(f64) -> f64| -> f64 {
                            part.iter().enumerate().map(|(n, s)| s * wave(turn(n))).sum()
                        };
                        2.0 * sum(f64::sin).hypot(sum(f64::cos)) / part.len() as f64
                    };
                    parts.iter().map(strength).sum::<f64>() / parts.len() as f64
                }));
            }
            out.push((name, heard));
        }
        Ok(out)
    }

    /// Comprueba que cada tono está donde toca, desde que toca y hasta que toca.
    fn chosen(tracks: &[(String, Heard)]) -> Result<()> {
        let find = |i: usize| {
            let name = VOICES[i].0.trim_end_matches(".exe");
            tracks.iter().find(|t| t.0 == name).map(|t| &t.1).context("falta la pista de una voz")
        };
        let (first, second) = (find(0)?, find(1)?);
        // Emiten a 0,002, pero los efectos de sonido de Windows pueden subirlo.
        let on = |tone: f64| tone > 0.0012;
        let show = |heard: &Heard, i: usize| -> String {
            heard.tones.iter().map(|t| format!("{:.1} ", t[i] * 1e3)).collect()
        };
        println!("  voz 1: {}\n  voz 2: {}", show(first, 0), show(second, 1));
        let (n, m) = (first.tones.len(), second.tones.len());
        ensure!(n == m && n > 8, "las pistas no duran lo mismo");
        ensure!(on(first.tones[1][0]), "la primera voz no se oye al empezar");
        ensure!(!on(first.tones[n - 2][0]), "la primera voz se sigue oyendo apagada");
        ensure!(on(second.tones[n - 2][1]), "la segunda voz no aparece al abrirse");
        let start = second.tones.iter().position(|t| on(t[1])).unwrap_or_default() + 1;
        let louder = second.tones[n - 2][1] / second.tones[start][1];
        ensure!((1.8..2.2).contains(&louder), "la segunda voz sube {louder:.2} veces, no el doble");
        ensure!(
            first.tones.iter().all(|t| !on(t[1])) && second.tones.iter().all(|t| !on(t[0])),
            "una voz se cuela en la pista de la otra"
        );
        // Cada una cambia una sola vez: la primera calla y la segunda aparece. La
        // pausa del final no puede dejarlas mudas.
        let turns = |heard: &Heard, i: usize| {
            heard.tones.windows(2).filter(|w| on(w[0][i]) != on(w[1][i])).count()
        };
        ensure!(turns(first, 0) == 1, "la primera voz llega cortada");
        ensure!(turns(second, 1) == 1, "la segunda voz llega cortada");
        Ok(())
    }

    struct Frame {
        time: i64,
        number: u32,
        flash: bool,
    }

    /// Lee el vídeo o una de las pistas de sonido.
    fn reader(path: &Path, sound: Option<usize>) -> Result<(IMFSourceReader, u32)> {
        let video = sound.is_none();
        unsafe {
            let mut options = None;
            MFCreateAttributes(&mut options, 1)?;
            let options = options.context("sin atributos")?;
            options.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path), &options)?;
            let wanted = if video { MFMediaType_Video } else { MFMediaType_Audio };
            let stream = (0..)
                .map_while(|i| Some((i, reader.GetNativeMediaType(i, 0).ok()?)))
                .filter(|(_, kind)| kind.GetGUID(&MF_MT_MAJOR_TYPE).is_ok_and(|k| k == wanted))
                .nth(sound.unwrap_or_default())
                .context("falta una pista")?
                .0;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(stream, true)?;
            let kind = MFCreateMediaType()?;
            if video {
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
                kind.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            } else {
                kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)?;
            }
            reader.SetCurrentMediaType(stream, None, &kind)?;
            Ok((reader, stream))
        }
    }

    fn each(
        (reader, stream): &(IMFSourceReader, u32),
        mut f: impl FnMut(i64, &[u8]) -> Result<()>,
    ) -> Result<()> {
        loop {
            let (mut flags, mut time, mut sample) = (0, 0, None);
            unsafe {
                reader.ReadSample(
                    *stream,
                    0,
                    None,
                    Some(&mut flags),
                    Some(&mut time),
                    Some(&mut sample),
                )?;
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer()?;
                    let (mut data, mut len) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut len))?;
                    let result = f(time, std::slice::from_raw_parts(data, len as usize));
                    buffer.Unlock()?;
                    result?;
                }
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                return Ok(());
            }
        }
    }

    fn video(path: &Path) -> Result<Vec<Frame>> {
        let source = reader(path, None)?;
        let kind = unsafe { source.0.GetCurrentMediaType(source.1)? };
        let size = unsafe { kind.GetUINT64(&MF_MT_FRAME_SIZE)? };
        let (width, height) = ((size >> 32) as usize, size as u32 as usize);
        let resized = std::env::args().any(|a| a == "cambio=si");
        let scale = width as f32 / if resized { 960.0 } else { 1280.0 };
        let mut frames = Vec::new();
        each(&source, |time, data| {
            // El alto real puede ir relleno hasta un múltiplo de 16.
            let stride = data.len() * 2 / 3 / height.next_multiple_of(16);
            let stride = if stride < width { width } else { stride };
            let luma = |x: i32, y: i32| {
                let (x, y) = ((x as f32 * scale) as usize, (y as f32 * scale) as usize);
                data[y * stride + x]
            };
            let number = (0..BITS)
                .filter(|i| luma(i * BIT + BIT / 2, BIT / 2) > 128)
                .fold(0u32, |n, i| n | 1 << i);
            frames.push(Frame { time, number, flash: luma(100, FLASH_TOP + 50) > 128 });
            Ok(())
        })?;
        Ok(frames)
    }

    /// Tramos de 2 ms en los que suena algo.
    fn audio(path: &Path) -> Result<Vec<(i64, bool)>> {
        let mut out = Vec::new();
        let mut quiet = 100;
        each(&reader(path, Some(0))?, |time, data| {
            for (i, block) in data.as_chunks::<{ 96 * 8 }>().0.iter().enumerate() {
                let peak = block
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|s| f32::from_le_bytes([s[0], s[1], s[2], s[3]]).abs())
                    .fold(0f32, f32::max);
                // Con histéresis: el tono cruza por cero.
                quiet = if peak > 0.0008 { 0 } else { quiet + 1 };
                out.push((time + i as i64 * 20_000, quiet < 10));
            }
            Ok(())
        })?;
        Ok(out)
    }
}
