//! Un solo ejecutable que se reparte el trabajo en varios procesos.
//!
//! - Sin argumentos: abre la ventana, arrancando el proceso central si hace falta.
//! - `--background`: solo el proceso central, como al iniciar sesión.
//! - `--recorder`, `--ui`, `--library`: los hijos que lanza el central.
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
    let mode = std::env::args().nth(1).unwrap_or_default();
    match mode.as_str() {
        "--recorder" => {
            logger::start(&paths.log(), "grabador", false);
            helper::recorder();
        }
        "--library" => {
            logger::start(&paths.log(), "biblioteca", false);
            helper::library(&paths)?;
        }
        "--ui" => {
            logger::start(&paths.log(), "ventana", false);
            window(paths, None)?;
        }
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
};

#[cfg(not(windows))]
const SOUND: eklypse_ui::Sound = eklypse_ui::Sound {
    microphones: Vec::new,
    programs: |_| Vec::new(),
    ear: |_| Box::new(|| None),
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
    let Some(_single) = win::claim(&paths.config, open) else { return Ok(()) };
    logger::start(&paths.log(), "central", true);
    win::run(|locale| brain::Brain::new(paths, locale), open)
}

#[cfg(not(windows))]
fn central(_: Paths, _: bool) -> anyhow::Result<()> {
    anyhow::bail!("Eklypse aún no funciona fuera de Windows")
}
