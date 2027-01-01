//! Un solo ejecutable que se reparte el trabajo en varios procesos.
//!
//! - Sin argumentos: abre la ventana, arrancando el proceso central si hace falta.
//! - `--background`: solo el proceso central, como al iniciar sesión.
//! - `--recorder`, `--shot`, `--ui`, `--library`: los hijos que lanza el central.
//! - `--install`, o llamarse «…Setup.exe»: la ventana que lo instala. Con `--quiet` no
//!   pregunta nada.
//! - `--uninstall`: lo contrario.
//! - `--demo [página]`: la ventana con datos inventados. Con `--shot archivo`
//!   guarda una captura y se cierra; así se hacen las del README. Con `--film
//!   carpeta` guarda las animaciones de la página, fotograma a fotograma.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod brain;
mod helper;
mod logger;
#[cfg(windows)]
mod win;
mod worker;

use eklypse_core::paths::Paths;

fn main() -> anyhow::Result<()> {
    let paths = Paths::discover();
    let mut mode = std::env::args().nth(1).unwrap_or_default();
    if is_setup() && matches!(mode.as_str(), "" | "--quiet") {
        mode = "--install".into();
    }
    match mode.as_str() {
        "--recorder" => {
            logger::start(&paths.log(), "grabador", false);
            helper::recorder();
        }
        "--library" => {
            logger::start(&paths.log(), "biblioteca", false);
            helper::library(&paths)?;
        }
        "--shot" => {
            logger::start(&paths.log(), "captura", false);
            helper::shot()?;
        }
        "--ui" => {
            logger::start(&paths.log(), "ventana", false);
            window(paths, None)?;
        }
        "--install" => setup(paths, false)?,
        "--uninstall" => setup(paths, true)?,
        "--demo" => window(Paths::under(&std::env::temp_dir().join("eklypse-demo")), Some(demo()))?,
        "" | "--background" => central(paths, mode.is_empty())?,
        _ => {
            #[cfg(windows)]
            win::console();
            println!(concat!("Eklypse ", env!("CARGO_PKG_VERSION")));
            println!("Uso: eklypse [--background]");
        }
    }
    Ok(())
}

/// El instalador es este mismo programa con otro nombre.
fn is_setup() -> bool {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.file_stem().is_some_and(|n| n.to_string_lossy().to_lowercase().contains("setup"))
}

#[cfg(windows)]
fn setup(paths: Paths, remove: bool) -> anyhow::Result<()> {
    use eklypse_core::store::Store;
    use eklypse_ui::setup::{Choice, Job, Options};
    use win::install::{self, Places};

    logger::start(&paths.log(), "instalador", false);
    let places = Places::discover()?;
    let store = Store::new(&paths.config);
    let fresh = brain::never_opened(&paths);
    let settings = store.load_settings();
    settings.language.apply(&win::locale());
    let (dir, exe, startup) = (places.dir.clone(), places.exe(), settings.autostart);
    let work = move |choice: &Choice| -> std::io::Result<()> {
        install::close(&paths.config)?;
        if remove {
            places.remove()?;
            return if choice.data { install::forget(&paths) } else { Ok(()) };
        }
        places.install(&std::env::current_exe()?, choice.desktop)?;
        let mut settings = store.load_settings();
        if settings.autostart != choice.startup {
            settings.autostart = choice.startup;
            // Que al abrirlo por primera vez no parezca que viene de otra versión.
            if fresh {
                settings.move_to(eklypse_core::news::VERSION, true);
            }
            store.save_settings(&settings)?;
        }
        Ok(())
    };
    let job = match (remove, fresh) {
        (true, _) => Job::Remove,
        (false, true) => Job::Install,
        (false, false) => Job::Update,
    };
    let choice = Choice { desktop: true, startup, data: false };
    if std::env::args().any(|a| a == "--quiet") {
        return Ok(work(&choice)?);
    }
    let open = move || {
        if let Err(e) = install::launch(&exe) {
            log::error!("no se pudo abrir: {e}");
        }
    };
    let options =
        Options { job, dir, choice, work: Box::new(work), open: Box::new(open), demo: None };
    eklypse_ui::setup::run(options).map_err(|e| anyhow::anyhow!("sin ventana: {e}"))
}

#[cfg(not(windows))]
fn setup(_: Paths, _: bool) -> anyhow::Result<()> {
    anyhow::bail!("fuera de Windows no hay instalador")
}

fn window(paths: Paths, demo: Option<eklypse_ui::Demo>) -> anyhow::Result<()> {
    #[cfg(windows)]
    let locale = win::locale();
    #[cfg(not(windows))]
    let locale = std::env::var("LANG").unwrap_or_default();
    let options = eklypse_ui::Options { paths, locale, sound: SOUND, drawing: DRAWING, demo };
    eklypse_ui::run(options).map_err(|e| anyhow::anyhow!("no se pudo abrir la ventana: {e}"))
}

#[cfg(windows)]
const SOUND: eklypse_ui::Sound = eklypse_ui::Sound {
    microphones: || {
        let list = eklypse_recorder::microphones().into_iter();
        list.map(|eklypse_recorder::Device { id, name, wireless }| eklypse_ui::Microphone {
            id,
            name,
            wireless,
        })
        .collect()
    },
    programs: |game| {
        use eklypse_recorder::Sound;
        use eklypse_ui::{Activity, Program};
        let list = eklypse_recorder::programs(game).into_iter();
        list.map(|p| Program {
            name: eklypse_games::program_name(&p.path),
            exe: p.exe,
            activity: match p.sound {
                Sound::Never => Activity::Open,
                Sound::Ready => Activity::Quiet,
                Sound::Playing => Activity::Playing,
            },
        })
        .collect()
    },
    ear: |device| {
        let ear = eklypse_recorder::Ear::open(device);
        Box::new(move || ear.peak())
    },
    voices: eklypse_recorder::voices,
    remix: eklypse_recorder::remix,
    listen: |clip, levels| {
        struct Listener(eklypse_recorder::Listener);
        impl eklypse_ui::Mixer for Listener {
            fn set(&self, levels: &eklypse_core::clip::Levels, volume: f32) {
                self.0.set(levels, volume);
            }
            fn follow(&self, time: Option<f64>) {
                self.0.follow(time);
            }
        }
        Some(Box::new(Listener(eklypse_recorder::Listener::open(clip, levels))))
    },
};

#[cfg(not(windows))]
const SOUND: eklypse_ui::Sound = eklypse_ui::Sound {
    microphones: Vec::new,
    programs: |_| Vec::new(),
    ear: |_| Box::new(|| None),
    voices: |_, _| None,
    remix: |input, output, from, to, _| eklypse_mp4::trim(input, output, from, to),
    listen: |_, _| None,
};

#[cfg(windows)]
const DRAWING: eklypse_ui::Drawing = eklypse_ui::Drawing {
    scene: eklypse_recorder::controls,
    pad: || {
        let mut pads = eklypse_recorder::Pads::new();
        Box::new(move || pads.as_mut()?.look())
    },
};

#[cfg(not(windows))]
const DRAWING: eklypse_ui::Drawing = eklypse_ui::Drawing {
    scene: |style, accent, frame| {
        let blank = eklypse_core::raster::Stamp { width: 1, pixels: vec![0] };
        eklypse_core::controls::Scene::new(style, accent, frame, &|_| None, &|_, _| blank.clone())
    },
    pad: || Box::new(|| None),
};

/// `--demo página --shot archivo.png --size 1120x740 --lang en`
fn demo() -> eklypse_ui::Demo {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let after =
        |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    eklypse_ui::Demo {
        page: args.first().filter(|a| !a.starts_with("--")).cloned().unwrap_or_default(),
        shot: after("--shot").map(Into::into),
        film: after("--film").map(Into::into),
        size: after("--size").and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        }),
        locale: after("--lang"),
        look: after("--look"),
    }
}

#[cfg(windows)]
fn central(paths: Paths, open: bool) -> anyhow::Result<()> {
    let Some(single) = win::claim(&paths.config, open) else { return Ok(()) };
    logger::start(&paths.log(), "central", true);
    win::install::sweep();
    let recovery = eklypse_core::recovery::Recovery::new(&paths.config);
    let settings = eklypse_core::store::Store::new(&paths.config).load_settings();
    std::thread::spawn(move || {
        let gone = recovery.sweep(&settings, true, chrono::Utc::now().timestamp());
        if gone > 0 {
            log::info!("versiones completas que ya no hacían falta: {gone}");
        }
    });
    let restart = win::run(|locale| brain::Brain::new(paths, locale), open)?;
    drop(single);
    if restart {
        win::install::launch(&std::env::current_exe()?)?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn central(_: Paths, _: bool) -> anyhow::Result<()> {
    anyhow::bail!("Eklypse aún no funciona fuera de Windows")
}
