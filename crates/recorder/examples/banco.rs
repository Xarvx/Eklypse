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
//! `esconde=si` la encoge un momento hasta no dejar nada que grabar y luego la
//! cambia por otra igual, como hacen algunos juegos: la captura debe seguir sola.
//!
//! `detras=si` deja el juego en segundo plano un momento sin parar: el vídeo debe seguir con
//! la última imagen y el aviso, y el sonido, igual. `quieta=archivo` guarda esa imagen, en NV12.
//!
//! Con `juego=Nombre.exe` graba la ventana de un programa que ya esté abierto,
//! sin abrir nada ni molestarle, y cuenta qué ha sido de cada imagen. Con
//! `escritorio=si` graba así la pantalla principal entera.
//!
//! El sonido: `micro=si programas=uno.exe,otro.exe pistas=si` dicen qué se oye.
//! `voces=si` abre además dos programas que emiten un tono cada uno, los enciende
//! y los apaga a mitad del clip y comprueba qué se oye en cada pista.
//! `llamada=si` abre uno que está en una llamada, que Windows no deja escuchar, y
//! otro que no se ha elegido: solo puede oírse el primero. Con `llamada=otros` el
//! segundo suena por otros altavoces.
//! `demas=si` oye todo lo que suene menos uno de los dos, que está apagado en la
//! lista. Con `demas=llamada` el apagado está en una llamada, y con `demas=cambio` se
//! apaga y se vuelve a encender con la captura en marcha.
//!
//! `entero=si` lo oye todo, como viene de fábrica: un tono sale por los altavoces de
//! siempre y otro, en una llamada, por los segundos.
//!
//! `controles=si` dibuja encima el teclado y el ratón, y `controles=dos` guarda además
//! otro vídeo sin ellos. Se comprueba que están donde toca, no qué se pulsa. Con
//! `foto=archivo` guarda ese trozo de una imagen en la que nadie pulsa nada.
//!
//! `altavoces=1` hace sonar todo eso por los segundos de la lista de Windows. Si son
//! virtuales, no se oye nada, y con `fuerza=25` los tonos de los otros programas se
//! distinguen de la música que tenga puesta quien prueba.

#[cfg(not(windows))]
fn main() {
    eprintln!("El banco solo funciona en Windows.");
}

#[cfg(windows)]
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("ventana") => stage::run(),
        Some("tono") => {
            let pitch = args.next().and_then(|a| a.parse().ok()).unwrap_or(1000.0);
            stage::sing(pitch, args.next().as_deref().unwrap_or_default())
        }
        _ => bench::run(),
    }
}

/// La ventana que hace de juego.
#[cfg(windows)]
mod stage {
    use std::io::Write as _;

    use anyhow::{Context as _, Result};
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
    /// Opción que dice por dónde suena todo.
    pub const SPEAKERS: &str = "altavoces=";
    /// Y la que dice cuántas veces más fuerte suenan los otros programas.
    pub const STRENGTH: &str = "fuerza=";
    /// A cuánto suenan si no se dice nada: casi no se oye.
    pub const FAINT: f32 = 0.002;

    pub fn strength() -> f32 {
        std::env::args().find_map(|a| a.strip_prefix(STRENGTH)?.parse().ok()).unwrap_or(1.0)
    }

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
            let open = || -> Result<HWND> {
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
                Ok(window)
            };
            let mut window = open()?;
            std::thread::spawn(move || {
                // Un tono de 1 kHz muy flojo mientras dura el destello.
                let loud = if hidden { FAINT } else { 0.01 };
                let beep = |at: f64| if at.fract() < 0.1 { loud } else { 0.0 };
                if let Err(e) = play(1000.0, "", beep) {
                    eprintln!("sin sonido de prueba: {e}");
                }
            });
            leave_with_the_bench();
            let resize_at = std::env::args().skip(2).find_map(|a| a.parse::<f64>().ok());
            let start = seconds();
            let mut resized = false;
            let hide_at = std::env::args()
                .find_map(|a| a.strip_prefix("esconde=").and_then(|at| at.parse::<f64>().ok()));
            let (mut small, mut swapped) = (false, false);

            let mut dc = GetDC(Some(window));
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
                if let Some(at) = hide_at {
                    // Más de lo que tarda el grabador en mirar la ventana.
                    let gone = |from: f64| (from..from + 0.8).contains(&(now - start));
                    if gone(at) != small {
                        small = !small;
                        let (w, h) = if small { (32, 32) } else { (wide, tall) };
                        let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                        let _ = SetWindowPos(window, None, 0, 0, w, h, flags);
                    }
                    if gone(at * 2.0) && !swapped {
                        swapped = true;
                        let _ = DestroyWindow(window);
                        std::thread::sleep(std::time::Duration::from_millis(800));
                        window = open()?;
                        dc = GetDC(Some(window));
                    }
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
    pub fn sing(pitch: f64, how: &str) -> Result<()> {
        leave_with_the_bench();
        let loud = FAINT * strength();
        play(pitch, how, |_| loud)
    }

    /// Un tono con el volumen que toque en cada instante. Puede ser una «llamada» o
    /// sonar por «otros» altavoces.
    fn play(pitch: f64, how: &str, volume: impl Fn(f64) -> f32) -> Result<()> {
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
            let mut device = all.GetDefaultAudioEndpoint(eRender, eConsole)?;
            let devices = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
            let place = std::env::args().find_map(|a| a.strip_prefix(SPEAKERS)?.parse().ok());
            if let Some(place) = place {
                device = devices.Item(place)?;
            }
            if how.ends_with("otros") {
                let main = device.GetId()?.to_string()?;
                let mut rest = (0..devices.GetCount()?).filter_map(|i| devices.Item(i).ok());
                let other = |d: &IMMDevice| {
                    d.GetId().is_ok_and(|id| id.to_string().is_ok_and(|id| id != main))
                };
                device = rest.find(other).context("no hay otros altavoces")?;
            }
            let client: IAudioClient2 = device.Activate(CLSCTX_ALL, None)?;
            if how.starts_with("llamada") {
                client.SetClientProperties(&AudioClientProperties {
                    cbSize: size_of::<AudioClientProperties>() as u32,
                    // Windows la calla igual que a una llamada, pero sin bajar el
                    // volumen de lo que esté oyendo quien use el equipo.
                    eCategory: AudioCategory_GameChat,
                    ..Default::default()
                })?;
            }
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
            // Algo de ruido: un tono limpio se repite, y no se sabría qué momento es
            // cuál.
            let mut noise = std::process::id();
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
                    noise ^= noise << 13;
                    noise ^= noise >> 17;
                    noise ^= noise << 5;
                    let rough = noise as f32 / u32::MAX as f32 - 0.5;
                    *data.add(i as usize) = [(wave + rough) * loud; 2];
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
    use std::ops::Range;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    use anyhow::{Context as _, Result, bail, ensure};
    use eklypse_core::color::Rgb;
    use eklypse_core::i18n::Lang;
    use eklypse_core::profile::{
        AppSound, Audio, Board, Buffer, Capture, Codec, Controls, Corner, Method, Timing,
    };
    use eklypse_core::protocol::{Job, Order, Report, SavedClip};
    use windows::Win32::Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::ProcessStatus::*;
    use windows::Win32::System::Threading::*;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClientRect, GetWindowThreadProcessId, IsWindowVisible,
    };
    use windows::core::{BOOL, HSTRING, PWSTR};

    use super::stage::{BIT, BITS, FLASH_TOP, SPEAKERS, STRENGTH, strength};

    /// Los otros programas, con tonos lejos entre sí y del pitido de la ventana.
    const VOICES: [(&str, f64); 2] = [("banco-voz-1.exe", 700.0), ("banco-voz-2.exe", 1900.0)];
    /// Los tonos que se buscan: los de los programas y el pitido.
    const TONES: [f64; 3] = [VOICES[0].1, VOICES[1].1, 1000.0];

    struct Stage(Child);

    /// Las opciones de por dónde suena todo y cuánto, tal como se han pedido.
    fn speakers() -> impl Iterator<Item = String> {
        std::env::args().filter(|a| a.starts_with(SPEAKERS) || a.starts_with(STRENGTH))
    }

    /// Abre una copia del banco con otro nombre, que Windows ve como otro programa.
    fn singer(folder: &Path, (name, pitch): (&str, f64), how: &str) -> Result<Stage> {
        let copy = folder.join(name);
        std::fs::create_dir_all(folder)?;
        std::fs::copy(std::env::current_exe()?, &copy)?;
        let mut command = Command::new(copy);
        command.args(["tono", &pitch.to_string(), how]).args(speakers()).stdin(Stdio::piped());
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
            for (name, track) in tracks(&path)? {
                println!("pista «{name}»: {track}");
            }
            let game = String::new();
            let clip = SavedClip {
                path,
                game,
                seconds: 1.0,
                bytes,
                recording: false,
                shot: false,
                copy: None,
            };
            return check("archivo", &clip, fps, true, false);
        }
        let folder = match get("salida") {
            "" => std::env::temp_dir().join("eklypse-banco"),
            path => PathBuf::from(path),
        };

        let hides = get("esconde") == "si";
        let mut windows = None;
        let borrowed = match options.get("juego") {
            // Sin ventana ni proceso, lo que se graba es la pantalla.
            None if get("escritorio") == "si" => Some((0, 0)),
            name => name.map(|name| find(name)).transpose()?,
        };
        let (stage, window, pid) = if let Some((window, pid)) = borrowed {
            (None, window, pid)
        } else {
            let mut command = Command::new(std::env::current_exe()?);
            command.arg("ventana").args(speakers()).stdin(Stdio::piped()).stdout(Stdio::piped());
            if get("cambio") == "si" {
                command.arg(format!("{}", f64::from(seconds) / 2.0));
            }
            if get("metodo") == "ventana" {
                command.arg("sola");
            }
            if get("oculta") == "si" {
                command.arg("oculta");
            }
            if hides {
                command.arg(format!("esconde={}", 1.0 + f64::from(seconds) / 3.0));
            }
            let mut stage = Stage(command.spawn()?);
            let mut line = String::new();
            let mut output = BufReader::new(stage.0.stdout.take().context("sin salida")?);
            output.read_line(&mut line)?;
            windows = Some(output);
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
            // Quien esté usando el equipo pasaría el ratón sobre el código de barras.
            cursor: get("oculta") != "si",
            behind: get("detras") == "si",
            ..Capture::default()
        };
        let controls = get("controles");
        let voices = get("voces") == "si";
        let mut apps: Vec<AppSound> = get("programas")
            .split(',')
            .filter(|name| !name.is_empty())
            .map(|name| AppSound::new(name, ""))
            .collect();
        let mut singers = Vec::new();
        if voices {
            apps.extend(VOICES.map(|(name, _)| AppSound::new(name, "")));
            singers.push(singer(&folder, VOICES[0], "")?);
        }
        let call = get("llamada");
        if !call.is_empty() {
            apps.push(AppSound::new(VOICES[0].0, ""));
            singers.push(singer(&folder, VOICES[0], "llamada")?);
            singers.push(singer(&folder, VOICES[1], if call == "otros" { call } else { "" })?);
        }
        let rest = get("demas");
        if !rest.is_empty() {
            // El primero está en la lista y el segundo no: es uno más.
            let on = rest == "cambio";
            // Con todo al mismo volumen se escucharían los altavoces de siempre, y puede
            // que esto suene por otros.
            let volume = if options.contains_key("altavoces") { 0.99 } else { 1.0 };
            apps.push(AppSound { on, volume, ..AppSound::new(VOICES[0].0, "") });
            singers.push(singer(&folder, VOICES[0], if rest == "llamada" { rest } else { "" })?);
            singers.push(singer(&folder, VOICES[1], "")?);
        }
        let whole = get("entero") == "si";
        if whole {
            singers.push(singer(&folder, VOICES[0], "")?);
            singers.push(singer(&folder, VOICES[1], "llamada-otros")?);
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
                game: pid != 0,
                mic: get("micro") == "si",
                others: whole || !rest.is_empty(),
                separate: voices
                    || !call.is_empty()
                    || ["si", "llamada"].contains(&rest)
                    || get("pistas") == "si",
                apps,
                ..Audio::default()
            },
            controls: Controls {
                show: !controls.is_empty(),
                both: controls == "dos",
                board: Board::Half,
                // La única esquina de la ventana en la que no se mueve nada.
                corner: Corner::TopRight,
                ..Controls::default()
            },
            // Un verde que no hay en la ventana: así se sabe si algo se enciende.
            accent: Rgb(0, 255, 0),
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

        // Si la ventana cambia por otra, se avisa como lo haría el proceso central:
        // para él, el juego nunca ha dejado de estar delante.
        if let Some(output) = windows.filter(|_| hides) {
            let (orders, mut job) = (orders.clone(), job.clone());
            std::thread::spawn(move || {
                for line in output.lines().map_while(Result::ok) {
                    let Ok(window) = line.trim().parse() else { continue };
                    println!("el juego ha cambiado de ventana");
                    job.window = window;
                    let _ = orders.send(Order::Start(Box::new(job.clone())));
                }
            });
        }

        std::thread::sleep(Duration::from_secs(1));
        orders.send(Order::Record(true))?;
        let (cpu0, t0) = (cpu(), Instant::now());
        if voices {
            // El segundo se abre con el clip ya empezado y a los tres cuartos se apaga
            // el primero y se le dobla el volumen a ese.
            let part = Duration::from_secs(1 + u64::from(seconds)) / 4;
            std::thread::sleep(part * 7 / 4);
            singers.push(singer(&folder, VOICES[1], "")?);
            std::thread::sleep(part * 5 / 4);
            let apps = &mut job.audio.apps;
            let last = apps.len() - 1;
            (apps[last - 1].on, apps[last].volume) = (false, 2.0);
            orders.send(Order::Start(Box::new(job)))?;
            std::thread::sleep(part);
        } else if rest == "cambio" {
            let part = Duration::from_secs(1 + u64::from(seconds)) / 3;
            for on in [false, true] {
                std::thread::sleep(part);
                job.audio.apps[0].on = on;
                orders.send(Order::Start(Box::new(job.clone())))?;
            }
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
        let state = if get("detras") == "si" { "con la imagen quieta" } else { "en pausa" };
        println!("{state}: {:.2} % de un núcleo", idle * 100.0);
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
            let mut files = Vec::new();
            for (name, saved) in [("clip", clip.clone()), ("grabación", recording.clone())] {
                let copy = saved.copy.clone();
                ensure!(copy.is_some() == (controls == "dos"), "{name}: sobra o falta un archivo");
                files.push((name.to_owned(), saved.clone(), controls == "si"));
                files.extend(copy.map(|path| {
                    let bytes = std::fs::metadata(&path).map_or(0, |m| m.len());
                    (format!("{name} con controles"), SavedClip { path, bytes, ..saved }, true)
                }));
            }
            files
                .iter()
                .try_for_each(|(name, clip, drawn)| check(name, clip, fps, variable, *drawn))
        };
        if borrowed.is_some() {
            println!("{}", rhythm(&clip.path, fps)?);
        }
        let heard = tracks(&clip.path)?;
        for (name, track) in &heard {
            println!("pista «{name}»: {track}");
        }
        // Con el equipo cargado puede fallar la imagen, y el sonido interesa igual.
        let sounds = match call {
            "" if voices => chosen(&heard),
            "" if whole => everything(&heard),
            "" if !rest.is_empty() => others(&heard, rest == "cambio"),
            "" => Ok(()),
            _ => called(&heard),
        };
        println!(
            "sonido: {}",
            sounds.as_ref().map_or_else(ToString::to_string, |()| "bien".into())
        );
        let result = result.and(sounds);
        // Lo que ha estado sin ventana, más lo que se tarda en verlo, no llega a 3 s.
        let (long, whole) = (recording.seconds, seconds as f32 + 2.0);
        ensure!(!hides || long > whole - 3.0, "de {whole} s solo se han grabado {long:.1}");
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
    fn check(name: &str, clip: &SavedClip, fps: u32, variable: bool, drawn: bool) -> Result<()> {
        println!(
            "\n{name}: {:.2} s, {:.1} MB ({:.1} Mb/s)",
            clip.seconds,
            clip.bytes as f64 / 1e6,
            clip.bytes as f64 * 8e-6 / f64::from(clip.seconds)
        );
        let frames = video(&clip.path)?;
        ensure!(frames.len() > 10, "solo {} imágenes", frames.len());
        // Una ventana recién abierta sale en negro hasta que se pinta.
        // Y en la imagen quieta, oscurecida, el código no se lee.
        let still = std::env::args().any(|a| a == "detras=si");
        let hides = still || std::env::args().any(|a| a == "esconde=si");
        let painted: Vec<&Frame> = frames.iter().filter(|f| f.number > 0 || !hides).collect();
        let numbers: Vec<i64> = painted.iter().map(|f| i64::from(f.number)).collect();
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
        for (i, _) in steps.iter().enumerate().filter(|(_, s)| **s < 0) {
            let near = &numbers[i.saturating_sub(3)..(i + 5).min(numbers.len())];
            println!("  fuera de orden a los {:.2} s: {near:?}", painted[i].time as f64 / 1e7);
        }
        ensure!(back == 0, "{back} imágenes fuera de orden");
        if still {
            let held = (frames.len() - painted.len()) as f32 / fps as f32;
            println!("  {held:.2} s con la última imagen y el aviso");
            ensure!((1.0..2.2).contains(&held), "la imagen quieta no dura lo que debe");
        }
        let count = |test: fn(&Frame) -> bool| frames.iter().filter(|f| test(f)).count();
        // Las primeras pueden ser de antes de que la ventana se pinte.
        let with = count(|f| f.drawn > 8.0);
        println!("  controles en {with}, y algo encendido en {}", count(|f| f.lit > 0));
        let right = if drawn { with + 8 >= frames.len() } else { with <= 8 };
        ensure!(right, "los controles no están donde deberían");
        let period = 1000.0 / f64::from(fps);
        if !variable {
            ensure!((min - period).abs() < 0.2 && (max - period).abs() < 0.2, "ritmo irregular");
        }

        // Con una sola pista, lo demás no deja oír los pitidos.
        if std::env::args().any(|a| a == "demas=cambio") {
            return Ok(());
        }
        let edges = |on: Vec<(i64, bool)>| -> Vec<f64> {
            on.windows(2).filter(|w| !w[0].1 && w[1].1).map(|w| w[1].0 as f64 / 1e4).collect()
        };
        let flashes = edges(frames.iter().map(|f| (f.time, f.flash)).collect());
        // En la mezcla, las voces tapan los pitidos.
        let sound = match alone(&clip.path, 1)? {
            Some((_, copy)) => audio(&copy)?,
            None => audio(&clip.path)?,
        };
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
        if std::env::args().any(|a| a == "entero=si") {
            // En una sola pista, los tonos tapan los pitidos.
            return Ok(());
        }
        ensure!(offsets.len() >= 2, "no se oyen los pitidos");
        // Si faltaran trozos, cada pitido saldría partido en varios. Sin ventana no
        // hay destellos, pero el pitido sigue: cada vez puede sobrar alguno.
        let spare = if hides { 4 } else { 1 };
        ensure!(beeps.len().abs_diff(flashes.len()) <= spare, "el sonido llega cortado");
        let mean = offsets.iter().sum::<f64>() / offsets.len() as f64;
        ensure!(mean.abs() < 60.0, "desfase medio de {mean:.0} ms");
        Ok(())
    }

    /// Lo que se oye en una pista, por medios segundos.
    struct Heard {
        /// Volumen en decibelios.
        level: Vec<f64>,
        /// Fuerza de cada uno de los tonos de prueba.
        tones: Vec<[f64; 3]>,
        /// Silencio más largo desde que se oye algo hasta que se deja de oír, en ms.
        hole: usize,
    }

    impl Heard {
        /// Volumen que no se pasa durante esa parte del tiempo.
        fn at(&self, part: f64) -> f64 {
            let mut sorted = self.level.clone();
            sorted.sort_by(f64::total_cmp);
            sorted.get((sorted.len() as f64 * part) as usize).copied().unwrap_or(-120.0)
        }
    }

    impl std::fmt::Display for Heard {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            let time = self.level.len() as f64 / 2.0;
            let (low, high, usual) = (self.at(0.0), self.at(0.99), self.at(0.5));
            write!(f, "{time:.1} s, de {low:.0} a {high:.0} dB (lo normal, {usual:.0})")
        }
    }

    /// Copia una pista de sonido a un archivo para ella sola: Windows las numera a
    /// su manera. `None` si no hay tantas.
    fn alone(path: &Path, which: usize) -> Result<Option<(String, PathBuf)>> {
        let data = std::fs::read(path)?;
        let movie = eklypse_mp4::Movie::read(&mut std::io::Cursor::new(&data))?;
        let mut sounds =
            std::iter::zip(movie.tracks, movie.offsets).filter(|(track, _)| track.size.0 == 0);
        let Some((track, places)) = sounds.nth(which) else { return Ok(None) };
        let copy = path.with_extension("pista.mp4");
        let mut file = std::fs::File::create(&copy)?;
        let (sizes, name) = (track.samples.clone(), track.name.clone());
        eklypse_mp4::write(&mut file, &[track], &Default::default(), |file, _, i| {
            let at = places[i] as usize;
            file.write_all(&data[at..at + sizes[i].size as usize])
        })?;
        Ok(Some((name, copy)))
    }

    /// Mide todas las pistas de sonido. Solo números: ni se oye ni se guarda nada.
    fn tracks(path: &Path) -> Result<Vec<(String, Heard)>> {
        let mut out = Vec::new();
        while let Some((name, alone)) = alone(path, out.len())? {
            let mut sound: Vec<f64> = Vec::new();
            each(&reader(&alone, Some(0))?, |_, data| {
                let left = data.as_chunks::<8>().0.iter();
                sound.extend(left.map(|s| f64::from(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))));
                Ok(())
            })?;
            let _ = std::fs::remove_file(alone);
            let loud = |ms: &[f64; 48]| ms.iter().any(|s| s.abs() > 0.0008);
            let loud: Vec<bool> = sound.as_chunks::<48>().0.iter().map(loud).collect();
            let end = loud.iter().rposition(|on| *on).unwrap_or_default();
            let begin = loud.iter().position(|on| *on).unwrap_or_default();
            let quiet = loud[begin..end].split(|on| *on).map(<[bool]>::len);
            let hole = quiet.max().unwrap_or_default();
            let mut heard = Heard { level: Vec::new(), tones: Vec::new(), hole };
            for half in sound.as_chunks::<24_000>().0 {
                let energy = half.iter().map(|s| s * s).sum::<f64>() / half.len() as f64;
                heard.level.push(10.0 * energy.max(1e-12).log10());
                // Por trozos cortos: al ajustar los relojes el tono se desvía un pelo
                // y en uno largo se anularía a sí mismo.
                let parts = half.as_chunks::<2_400>().0;
                heard.tones.push(TONES.map(|pitch| {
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
        // La costura de la pausa cae en una de las últimas mitades de segundo.
        let last = second.tones[n - 5..].iter().map(|t| t[1]).fold(0.0, f64::max);
        let louder = last / second.tones[start][1];
        println!("  la pausa le quita {} ms a la segunda voz", second.hole);
        // Lo normal es de 40 a 60; con el equipo cargado, el doble.
        ensure!(second.hole < 200, "la segunda voz tarda {} ms en volver", second.hole);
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

    /// Comprueba que la llamada se oye siempre y que no trae nada de lo que no se ha
    /// elegido.
    fn called(tracks: &[(String, Heard)]) -> Result<()> {
        let find = |name: &str| {
            tracks.iter().find(|t| t.0 == name).map(|t| &t.1).context("falta una pista")
        };
        let (mix, game) = (find("Mezcla")?, find("Juego")?);
        let call = find(VOICES[0].0.trim_end_matches(".exe"))?;
        let show = |heard: &Heard, i: usize| -> String {
            heard.tones.iter().map(|t| format!("{:.2} ", t[i] * 1e3)).collect()
        };
        println!("  la llamada, en su pista: {}", show(call, 0));
        println!("  la llamada, en la mezcla: {}", show(mix, 0));
        println!("  lo no elegido, en la mezcla: {}", show(mix, 1));
        println!("  la pausa le quita {} ms", call.hole);
        let n = call.tones.len().min(mix.tones.len()) - 1;
        ensure!(n > 8, "las pistas son muy cortas");
        if call.at(0.5) > -45.0 {
            println!("  hay otra llamada, de verdad, que tapa los tonos: no se comprueba más");
            return Ok(());
        }
        for (name, heard) in [("su pista", call), ("la mezcla", mix)] {
            let quiet = heard.tones[..n].iter().filter(|t| t[0] < 0.0012).count();
            // La costura de la pausa puede dejar medio segundo a medias.
            ensure!(quiet <= 1, "la llamada falta en {name} {quiet} veces");
        }
        let leaks = mix.tones.iter().map(|t| t[1]).fold(0.0, f64::max);
        ensure!(leaks < 0.0002, "se oye algo que no se ha elegido: {leaks:.5}");
        // El juego llega por un camino u otro, pero nunca por los dos ni por ninguno.
        let beeps = |heard: &Heard| heard.tones[..n].iter().map(|t| t[2]).sum::<f64>();
        let twice = beeps(mix) / beeps(game);
        println!("  el juego suena en la mezcla {twice:.2} veces lo que en su pista");
        ensure!((0.8..1.25).contains(&twice), "el juego no suena una sola vez");
        // El ruido de los tonos ya da una décima.
        let inside = beeps(call) / beeps(game);
        println!("  y en la de la llamada, {inside:.2}");
        ensure!(inside < 0.3, "el juego se cuela en la pista de la llamada");
        Ok(())
    }

    /// Comprueba que se oye lo que suena por cada uno de los altavoces.
    fn everything(tracks: &[(String, Heard)]) -> Result<()> {
        let mix = tracks.first().map(|t| &t.1).context("sin sonido")?;
        let n = mix.tones.len() - 1;
        ensure!(n > 8, "las pistas son muy cortas");
        for (i, name) in ["los de siempre", "los otros, en una llamada"].iter().enumerate() {
            let mut all: Vec<f64> = mix.tones[1..n].iter().map(|t| t[i] * 1e3).collect();
            all.sort_by(f64::total_cmp);
            let (least, usual) = (all[all.len() / 4], all[all.len() / 2]);
            println!("  por {name}: {usual:.2}, y casi siempre más de {least:.2}");
            let once = f64::from(strength()) * 2.0;
            ensure!(least > once * 0.6, "falta lo que suena por {name}");
        }
        Ok(())
    }

    /// Comprueba que se oye lo que no está en la lista y nunca lo que está apagado.
    fn others(tracks: &[(String, Heard)], swapped: bool) -> Result<()> {
        let find = |name: &str| tracks.iter().find(|t| t.0 == name).map(|t| &t.1);
        let mix = tracks.first().map(|t| &t.1).context("sin sonido")?;
        let show = |heard: &Heard, i: usize| -> String {
            heard.tones.iter().map(|t| format!("{:.2} ", t[i] * 1e3)).collect()
        };
        println!("  lo de la lista, en la mezcla: {}", show(mix, 0));
        println!("  lo demás, en la mezcla: {}", show(mix, 1));
        println!("  el juego, en la mezcla: {}", show(mix, 2));
        // La última mitad de segundo puede estar a medias.
        let n = mix.tones.len() - 1;
        ensure!(n > 8, "las pistas son muy cortas");
        // Aquí se cuela lo que tenga puesto quien prueba, y la música a ratos también da
        // en estas notas. Pero un tono de verdad está siempre: se mira el peor cuarto.
        let least = |i: usize, range: std::ops::Range<usize>| {
            let mut all: Vec<f64> = mix.tones[range].iter().map(|t| t[i]).collect();
            all.sort_by(f64::total_cmp);
            all[all.len() / 4]
        };
        let loud = f64::from(strength()) * 0.002;
        let on = |tone: f64| tone > loud * 0.6;
        ensure!(on(least(1, 0..n)), "falta lo que no está en la lista");
        if swapped {
            // Sin las costuras, que caen cerca de cada tercio.
            let third = n / 3;
            let turns = [1..third - 1, third + 2..third * 2 - 1, third * 2 + 2..n];
            let turns = turns.map(|range| on(least(0, range)));
            ensure!(turns == [true, false, true], "al apagarlo y encenderlo, se oye {turns:?}");
            return Ok(());
        }
        let leaks = least(0, 0..n);
        ensure!(leaks < loud * 0.3, "se oye lo que está apagado: {leaks:.5}");
        let (game, rest) = (find("Juego"), find("Otros programas"));
        let (game, rest) = (game.context("falta el juego")?, rest.context("falta lo demás")?);
        let same = rest.tones[..n].iter().map(|t| t[1]).sum::<f64>();
        let same = mix.tones[..n].iter().map(|t| t[1]).sum::<f64>() / same;
        println!("  lo demás suena en la mezcla {same:.2} veces lo que en su pista");
        ensure!((0.9..1.1).contains(&same), "lo demás no suena una sola vez");
        let leaks = mix.tones.iter().map(|t| t[0]).fold(0.0, f64::max);
        // El pitido del juego es muy flojo, y con cualquier otra cosa al lado no se mide.
        if leaks > loud * 0.1 || strength() > 1.0 {
            println!("  hay otros sonidos más fuertes que el juego: no se comprueba más");
            return Ok(());
        }
        let sum = |heard: &Heard| heard.tones[..n].iter().map(|t| t[2]).sum::<f64>();
        let twice = sum(mix) / sum(game);
        println!("  y el juego, {twice:.2}");
        ensure!((0.8..1.25).contains(&twice), "el juego no suena una sola vez");
        Ok(())
    }

    struct Frame {
        time: i64,
        number: u32,
        flash: bool,
        /// Cuánto se nota que hay algo dibujado donde van los controles.
        drawn: f32,
        /// Cuántos puntos hay ahí encendidos.
        lit: usize,
    }

    /// Dónde caen los controles en la ventana: columnas y filas.
    const CONTROLS: (Range<i32>, Range<i32>) = (980..1260, 20..184);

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
        let args: Vec<String> = std::env::args().collect();
        let mut photo = args.iter().find_map(|a| a.strip_prefix("foto="));
        let mut still = args.iter().find_map(|a| a.strip_prefix("quieta="));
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
            // Donde van los controles, cuánto se aparta la imagen del color de fondo.
            let back = i32::from(luma(900, 100));
            let zone =
                CONTROLS.1.step_by(2).flat_map(|y| CONTROLS.0.step_by(2).map(move |x| (x, y)));
            let far = zone.clone().map(|(x, y)| (i32::from(luma(x, y)) - back).unsigned_abs());
            let drawn = far.sum::<u32>() as f32 / zone.clone().count() as f32;
            // Los colores van detrás, a la mitad de tamaño y en parejas.
            let colors = &data[data.len() * 2 / 3..];
            let green = |(x, y): &(i32, i32)| {
                let (x, y) = ((*x as f32 * scale) as usize, (*y as f32 * scale) as usize);
                let pair = &colors[y / 2 * stride + (x & !1)..][..2];
                pair[0] < 80 && pair[1] < 80
            };
            let lit = zone.filter(green).count();
            if let Some(path) = photo.filter(|_| drawn > 8.0 && lit == 0) {
                // Solo ese trozo, y solo si nadie está pulsando nada.
                let part = CONTROLS.1.flat_map(|y| CONTROLS.0.map(move |x| (x, y)));
                std::fs::write(path, part.map(|(x, y)| luma(x, y)).collect::<Vec<_>>())?;
                photo = None;
            }
            if let Some(path) = still.filter(|_| number == 0 && time > 20_000_000) {
                std::fs::write(path, data)?;
                still = None;
            }
            let flash = luma(100, FLASH_TOP + 50) > 128;
            frames.push(Frame { time, number, flash, drawn, lit });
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
