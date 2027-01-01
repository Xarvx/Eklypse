//! Una biblioteca inventada, para enseñar Eklypse sin enseñar la de nadie.
//!
//! Los juegos no existen y sus carátulas se pintan aquí mismo.

use std::path::PathBuf;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use chrono::Local;
use egui::{ColorImage, Context, Pos2, RawInput, ViewportCommand, pos2};
use eklypse_core::controls::{Pressed, key, mouse};
use eklypse_core::game::Origin;
use eklypse_core::library::Library;
use eklypse_core::profile::{AppSound, Codec, ColorSource, Emblem};
use eklypse_core::protocol::{
    BufferStatus, Event, Phase, Request, SavedClip, Snapshot, Status, VideoInfo,
};
use eklypse_core::settings::Language;
use eklypse_core::theme::Base;
use eklypse_core::{Game, Profile, Rgb, palette};

use crate::app::{App, Page};
use crate::pages::clips::Place;
use crate::pages::editor::Editor;
use crate::pages::settings::Tab;
use crate::shelf::{Clip, Picture};
use crate::sounds::{Activity, Microphone, Program, Sound};
use crate::{Demo, Link};

/// Micrófonos y programas que tampoco existen.
pub const SOUND: Sound = Sound {
    microphones: || {
        let names = ["Micrófono de mesa", "Micrófono de los auriculares"];
        let wireless = [false, true];
        std::iter::zip(names, wireless)
            .map(|(name, wireless)| Microphone { id: name.into(), name: name.into(), wireless })
            .collect()
    },
    programs: |_| {
        [
            ("tertulia.exe", "Tertulia", Activity::Playing),
            ("gramola.exe", "Gramola", Activity::Playing),
            ("cuaderno.exe", "Cuaderno", Activity::Open),
            ("pizarra.exe", "Pizarra", Activity::Open),
        ]
        .map(|(exe, name, activity)| Program { exe: exe.into(), name: name.into(), activity })
        .into()
    },
    voices: |_, _| Some(vec!["Juego".into(), "Micrófono".into(), "Tertulia".into()]),
    remix: |_, _, _, _, _| Err(std::io::ErrorKind::Unsupported.into()),
    listen: |_, _| None,
    ear: |_| {
        let start = std::time::Instant::now();
        // Alguien que habla a ratos.
        Box::new(move || {
            let t = start.elapsed().as_secs_f32();
            let word = (t * 9.0).sin().abs() * (t * 1.3).sin().max(0.0);
            (t < 30.0).then_some(0.001 + 0.22 * word)
        })
    },
};

/// Cielo arriba, cielo abajo, astro y suelo.
struct World {
    name: &'static str,
    origin: Origin,
    sky: [Rgb; 2],
    orb: Rgb,
    land: Rgb,
    /// Altura del horizonte y tamaño del astro, de 0 a 1.
    shape: (f32, f32),
}

/// Lo que hay de fondo en el escritorio.
const WALLPAPER: World = World {
    name: "Escritorio",
    origin: Origin::Windows,
    sky: [Rgb(0x12, 0x2A, 0x3F), Rgb(0x6E, 0x9F, 0xA8)],
    orb: Rgb(0xF7, 0xE7, 0xC4),
    land: Rgb(0x0D, 0x26, 0x2B),
    shape: (0.64, 0.11),
};

const WORLDS: [World; 8] = [
    World {
        name: "Ciudad Brasa",
        origin: Origin::Steam,
        sky: [Rgb(0x2B, 0x12, 0x2E), Rgb(0xD9, 0x4A, 0x2B)],
        orb: Rgb(0xFF, 0xC4, 0x5E),
        land: Rgb(0x1B, 0x0B, 0x14),
        shape: (0.62, 0.21),
    },
    World {
        name: "Marea Baja",
        origin: Origin::Steam,
        sky: [Rgb(0x0B, 0x2C, 0x48), Rgb(0x3F, 0xA7, 0xA6)],
        orb: Rgb(0xF4, 0xF1, 0xD0),
        land: Rgb(0x06, 0x1B, 0x2B),
        shape: (0.70, 0.13),
    },
    World {
        name: "Valle Sereno",
        origin: Origin::Epic,
        sky: [Rgb(0x6F, 0xB3, 0xC9), Rgb(0xF3, 0xD9, 0x9C)],
        orb: Rgb(0xFF, 0xF3, 0xC9),
        land: Rgb(0x2F, 0x63, 0x3B),
        shape: (0.55, 0.12),
    },
    World {
        name: "Órbita Cero",
        origin: Origin::Gog,
        sky: [Rgb(0x0A, 0x08, 0x1E), Rgb(0x3B, 0x23, 0x7A)],
        orb: Rgb(0xB9, 0x8C, 0xFF),
        land: Rgb(0x12, 0x0C, 0x2B),
        shape: (0.80, 0.30),
    },
    World {
        name: "El Último Farero",
        origin: Origin::Steam,
        sky: [Rgb(0x18, 0x24, 0x3B), Rgb(0x55, 0x6B, 0x86)],
        orb: Rgb(0xFF, 0xDE, 0x73),
        land: Rgb(0x0C, 0x14, 0x22),
        shape: (0.72, 0.07),
    },
    World {
        name: "Nieve Roja",
        origin: Origin::Xbox,
        sky: [Rgb(0xC9, 0xD6, 0xE2), Rgb(0xEC, 0xEE, 0xF1)],
        orb: Rgb(0xD0, 0x21, 0x3B),
        land: Rgb(0x6A, 0x7C, 0x92),
        shape: (0.66, 0.19),
    },
    World {
        name: "Jardín de Óxido",
        origin: Origin::Steam,
        sky: [Rgb(0x23, 0x30, 0x1C), Rgb(0x9A, 0x8B, 0x3E)],
        orb: Rgb(0xD6, 0xE5, 0x6A),
        land: Rgb(0x14, 0x1C, 0x12),
        shape: (0.60, 0.16),
    },
    World {
        name: "Hora Violeta",
        origin: Origin::Epic,
        sky: [Rgb(0x2C, 0x14, 0x47), Rgb(0xE0, 0x6B, 0xA8)],
        orb: Rgb(0xFF, 0xD8, 0xEC),
        land: Rgb(0x1C, 0x0C, 0x30),
        shape: (0.68, 0.17),
    },
];

/// Paisaje de sierras superpuestas bajo un astro.
fn paint(world: &World, w: usize, h: usize, seed: f32) -> ColorImage {
    let (horizon, orb) = world.shape;
    let aspect = w as f32 / h as f32;
    let unit = aspect.min(1.0);
    let center =
        (0.5 + (seed * 1.7).sin() * 0.16 * f32::from(u8::from(seed > 0.0)), horizon - 0.18);
    let mut pixels = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut c = world.sky[0].mix(world.sky[1], (v / horizon).min(1.0).powf(1.3));
            let far = ((u - center.0) * aspect).hypot(v - center.1);
            let radius = orb * unit;
            let glow = (1.0 - (far - radius).max(0.0) / (radius * 2.6)).clamp(0.0, 1.0);
            c = c.mix(world.orb, glow.powi(3) * 0.45);
            let edge = ((radius - far) * h as f32 + 0.5).clamp(0.0, 1.0);
            c = c.mix(world.orb, edge);
            for layer in 0..4 {
                let l = layer as f32;
                let k = 3.0 + l * 2.3;
                let phase = seed * 5.1 + l * 1.9;
                let wide = u * aspect;
                let ridge = horizon + l * 0.085
                    - 0.055 * (wide * k + phase).sin()
                    - 0.022 * (wide * k * 2.7 + phase * 1.6).sin()
                    - 0.008 * (wide * k * 7.3 + phase).sin();
                let cover = ((v - ridge) * h as f32 + 0.5).clamp(0.0, 1.0);
                let tone = world.sky[1].mix(world.land, 0.45 + 0.18 * l);
                c = c.mix(tone, cover);
            }
            pixels.push(egui::Color32::from_rgb(c.0, c.1, c.2));
        }
    }
    ColorImage::new([w, h], pixels)
}

fn cover_path(i: usize) -> PathBuf {
    format!("demo/{i}.jpg").into()
}

fn game(i: usize) -> Game {
    let world = &WORLDS[i];
    dress(i, world, Game::new(world.origin, world.name, world.name))
}

/// El escritorio, con su fondo como carátula.
fn desktop() -> Game {
    dress(WORLDS.len(), &WALLPAPER, Game::desktop())
}

fn dress(i: usize, world: &World, game: Game) -> Game {
    let small = paint(world, 100, 150, 0.0);
    let rgba: Vec<u8> = small.pixels().iter().flat_map(|p| p.to_array()).collect();
    Game { cover: Some(cover_path(i)), colors: palette::extract(&rgba), ..game }
}

/// Volumen creíble: calma, un par de golpes y vuelta a la calma.
fn loudness(i: usize) -> u8 {
    let t = i as f32;
    let calm = 0.22 + 0.10 * (t * 0.9).sin() + 0.07 * (t * 2.3 + 1.0).sin();
    let hit = |at: f32, wide: f32| (-((t % 61.0 - at) / wide).powi(2)).exp();
    let loud = calm + 0.62 * hit(17.0, 3.2) + 0.42 * hit(38.0, 5.0) + 0.55 * hit(51.0, 2.2);
    (loud.clamp(0.04, 1.0) * 255.0) as u8
}

fn wave(seed: usize, seconds: f32) -> Vec<u8> {
    (0..(seconds * 4.0) as usize).map(|i| loudness(i / 2 + seed * 13 + i % 3)).collect()
}

pub fn furnish(ctx: &Context, app: &mut App) {
    for (i, world) in WORLDS.iter().chain([&WALLPAPER]).enumerate() {
        let art = paint(world, 400, 600, 0.0);
        app.shelf.insert(ctx, Picture::Cover(cover_path(i)), Some(art));
    }
    // Una hora fija: la de verdad diría desde dónde se hizo la captura.
    let night = Local::now().date_naive().and_hms_opt(21, 40, 0);
    let now = night.and_then(|n| n.and_local_timezone(Local).earliest());
    let now = now.map_or(0, |n| n.timestamp());
    let hour = 3600;
    let made = [
        (0, 30.0, 0),
        (0, 21.5, hour),
        (3, 45.0, 3 * hour),
        (1, 30.0, 22 * hour),
        (7, 12.0, 25 * hour),
        (0, 184.0, 27 * hour),
        (2, 30.0, 49 * hour),
        (4, 60.0, 74 * hour),
        (5, 18.5, 99 * hour),
        (1, 30.0, 120 * hour),
        (6, 30.0, 170 * hour),
        (3, 26.0, 200 * hour),
    ];
    for (i, (world, seconds, ago)) in made.into_iter().enumerate() {
        let game = game(world);
        let clip = Clip {
            id: format!("demo-{i}"),
            path: format!("demo/clip {i}.mp4").into(),
            game: game.name.clone(),
            game_id: game.id.clone(),
            when: now - ago - 240,
            modified: 0,
            seconds,
            bytes: (seconds * 1_760_000.0) as u64,
            size: (1920, 1080),
            hevc: false,
            controls: false,
            shot: i % 5 == 4,
            wave: wave(i, seconds),
            title: match i {
                1 => "La remontada".into(),
                4 => "Último salto".into(),
                _ => String::new(),
            },
        };
        let frame = paint(&WORLDS[world], 480, 270, i as f32 + 1.0);
        app.shelf.insert(ctx, Picture::Frame(clip.path.clone()), Some(frame));
        app.shelf.clips.push(clip);
    }
    app.shelf.loaded = true;
    // Una vacía, que no se guarda en ningún sitio: la de verdad no se toca.
    app.shelf.library = Library::default();
    let library = &mut app.shelf.library;
    library.last = "demo-2".into();
    for (folder, ids) in [
        ("Mejores jugadas", ["demo-0", "demo-2", "demo-5", "demo-9"].as_slice()),
        ("Risas", &["demo-1", "demo-6"]),
        ("Para el montaje", &["demo-3"]),
    ] {
        // Sin archivo detrás, no hay nada que pueda fallar.
        let _ = library.put(ids.iter().copied(), folder);
    }
    let _ = library.set_favorite(["demo-1", "demo-3"], true);
    let page = app.demo_page();
    match page.as_str() {
        "editor" => {
            let clip = app.shelf.clips[2].clone();
            app.editor = Some(Editor::staged(ctx, clip, SOUND));
        }
        "mixer" => {
            let clip = app.shelf.clips[2].clone();
            app.shelf.library.by_track = true;
            let mut editor = Editor::staged(ctx, clip, SOUND);
            editor.show_mixer(ctx);
            app.editor = Some(editor);
        }
        "recover" => {
            let clip = app.shelf.clips[2].clone();
            app.editor = Some(Editor::cut_before(ctx, clip, SOUND));
        }
        "full" => {
            let clip = app.shelf.clips[2].clone();
            let mut editor = Editor::staged(ctx, clip, SOUND);
            editor.full = true;
            app.editor = Some(editor);
        }
        "shot" => {
            let clip = app.shelf.clips[4].clone();
            app.editor = Some(Editor::open(ctx, clip, SOUND));
        }
        "folder" => app.clips.wanted.place = Place::Folder("Mejores jugadas".into()),
        "picked" => app.clips.pick_first(3),
        "update" => app.updater.stage = crate::update::Stage::sample(),
        "games" => app.games.chosen = Some(game(1).id),
        "controls" => {
            app.settings.tab = Tab::Controls;
            // Alguien que corre hacia delante mientras dispara y mira hacia un lado.
            let mut now = Pressed { buttons: mouse::LEFT, motion: (24, -14), ..Pressed::default() };
            now.keys.set(key::letter('W'), true);
            now.keys.set(key::SHIFT, true);
            app.preview.pose = Some(now);
        }
        name => {
            if let Some(tab) = Tab::from_name(name) {
                app.settings.tab = tab;
            }
        }
    }
}

fn status(phase: Phase, seconds: usize, recording: Option<f32>, whole: bool) -> Status {
    let kept = seconds.min(30);
    Status {
        phase,
        game: Some(if whole { desktop() } else { game(0) }),
        desktop: whole,
        pid: 0,
        capacity: 30,
        buffer: BufferStatus {
            seconds: kept as f32,
            bytes: kept as u64 * 1_780_000,
            levels: (seconds - kept..seconds).map(loudness).collect(),
            dropped: 0,
            recording,
        },
        video: Some(VideoInfo {
            width: 1920,
            height: 1080,
            fps: 60,
            codec: Codec::H264,
            encoder: "Demo".into(),
            on_disk: false,
        }),
        problem: None,
    }
}

/// El instalador, sin instalar nada.
pub fn setup(demo: &Demo) -> crate::setup::Options {
    use crate::setup::{Choice, Job, Options};
    if let Some(locale) = &demo.locale {
        Language::Auto.apply(locale);
    }
    let job = match demo.page.as_str() {
        "setup-update" => Job::Update,
        "setup-remove" => Job::Remove,
        _ => Job::Install,
    };
    Options {
        job,
        dir: r"C:\Programas\Eklypse".into(),
        choice: Choice { desktop: true, startup: false, data: false },
        work: Box::new(|_| {
            thread::sleep(Duration::from_secs(2));
            Ok(())
        }),
        open: Box::new(|| {}),
        demo: Some(demo.clone()),
    }
}

/// Hace de proceso central con respuestas de mentira.
pub fn link(ctx: &Context, demo: &Demo) -> Link {
    if let Some(locale) = &demo.locale {
        Language::Auto.apply(locale);
    }
    let mut first = Profile::default();
    first.audio.apps = vec![AppSound::new("tertulia.exe", "Tertulia")];
    first.controls.show = demo.page == "controls";
    match demo.look.as_deref() {
        Some("day") => first.look.base = Base::Day,
        Some("black") => first.look.base = Base::Black,
        Some("fixed") => first.look.color = ColorSource::Fixed,
        _ => {}
    }
    let mut whole = demo.page == "desktop";
    let page = demo.page.clone();
    let (events, inbox) = channel();
    let (requests, orders) = channel::<Request>();
    let ctx = ctx.clone();
    thread::spawn(move || {
        let mut world = Snapshot {
            profiles: vec![
                first,
                Profile {
                    id: "competitivo".into(),
                    name: "Competitivo".into(),
                    emblem: Emblem {
                        phase: 0.34,
                        angle: 200.0,
                        rays: 0,
                        color: Rgb(0x8F, 0xD3, 0xF7),
                        image: false,
                    },
                    ..Profile::default()
                },
                Profile {
                    id: "tranquilo".into(),
                    name: "Tardes tranquilas".into(),
                    emblem: Emblem {
                        phase: 0.55,
                        angle: 60.0,
                        rays: 12,
                        color: Rgb(0xB4, 0xD8, 0x8B),
                        image: false,
                    },
                    ..Profile::default()
                },
            ],
            games: (0..WORLDS.len()).map(game).collect(),
            ..Snapshot::default()
        };
        world.settings.news = page == "news";
        world.settings.tips = page == "tip";
        let (mut seconds, mut phase, mut recording) = (47, Phase::Capturing, None::<f32>);
        world.status = status(phase, seconds, recording, whole);
        let _ = events.send(Event::Snapshot(Box::new(world.clone())));
        loop {
            match orders.recv_timeout(Duration::from_secs(1)) {
                Ok(Request::SaveClip) => {
                    let clip = SavedClip {
                        path: "demo/clip 0.mp4".into(),
                        game: WORLDS[0].name.into(),
                        seconds: 30.0,
                        bytes: 53_000_000,
                        recording: false,
                        shot: false,
                        copy: None,
                    };
                    let _ = events.send(Event::Saved(Box::new(clip)));
                }
                Ok(Request::SetPaused(on)) => {
                    phase = if on { Phase::Paused } else { Phase::Capturing };
                }
                Ok(Request::SetRecording(on)) => recording = on.then_some(0.0),
                Ok(Request::SetDesktop(on)) => (whole, seconds) = (on, 0),
                Ok(Request::PutProfile(profile)) => {
                    match world.profiles.iter_mut().find(|p| p.id == profile.id) {
                        Some(old) => *old = *profile,
                        None => world.profiles.push(*profile),
                    }
                }
                Ok(Request::PutSettings(settings)) => world.settings = *settings,
                Ok(Request::ActivateProfile(id)) => world.settings.active_profile = id,
                Ok(Request::DeleteProfile(id)) => world.profiles.retain(|p| p.id != id),
                Ok(Request::Quit) => ctx.send_viewport_cmd(ViewportCommand::Close),
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => {
                    if phase == Phase::Capturing {
                        seconds += 1;
                    }
                    recording = recording.map(|r| r + 1.0);
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
            world.status = status(phase, seconds, recording, whole);
            if events.send(Event::Snapshot(Box::new(world.clone()))).is_err() {
                return;
            }
            let _ = events.send(Event::Status(Box::new(world.status.clone())));
            ctx.request_repaint();
        }
    });
    Link { inbox, requests }
}

/// Fotogramas por segundo de una película.
const FILM: f64 = 60.0;

/// Pone la hora de la película, un fotograma más cada vez, y mueve el ratón.
pub fn direct(ctx: &Context, page: Page, input: &mut RawInput) {
    let slot = egui::Id::unique("claqueta");
    let frame: u64 = ctx.data(|d| d.get_temp(slot)).unwrap_or(0);
    ctx.data_mut(|d| d.insert_temp(slot, frame + 1));
    input.time = Some(frame as f64 / FILM);
    // Qué se pulsa, dónde y en qué fotograma.
    let clicks: &[(u64, Pos2)] = match page {
        Page::Games => &[(70, pos2(299.0, 233.0)), (150, pos2(653.0, 513.0))],
        _ => &[],
    };
    for &(at, pos) in clicks {
        if frame == at - 20 {
            input.events.push(egui::Event::PointerMoved(pos));
        }
        if frame == at || frame == at + 2 {
            input.events.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed: frame == at,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
}

/// Hace en la página lo que haría alguien y guarda uno de cada dos fotogramas.
pub fn film(ctx: &Context, app: &mut App, demo: &Demo) {
    let Some(folder) = demo.film.clone() else { return };
    ctx.request_repaint();
    let now = ctx.input(|i| i.time);
    let end = match app.page {
        Page::Games => 3.8,
        _ => {
            // Un juego, luego otro, y al final ninguno.
            let playing = match now {
                t if t < 1.0 => None,
                t if t < 4.0 => Some(0),
                t if t < 7.0 => Some(3),
                _ => None,
            };
            let phase = if playing.is_some() { Phase::Capturing } else { Phase::Idle };
            let seconds = if playing.is_some() { 47 + now as usize } else { 0 };
            let game = playing.map(game);
            app.model.status = Status { game, ..status(phase, seconds, None, false) };
            9.0
        }
    };
    let frame = (now * FILM).round() as u64;
    let last = now >= end;
    if frame.is_multiple_of(2) || last {
        let closer = ctx.clone();
        ctx.request_screenshot(move |image| {
            save(&folder.join(format!("{frame:04}.png")), &image);
            if last {
                closer.send_viewport_cmd(ViewportCommand::Close);
            }
        });
    }
}

fn save(path: &std::path::Path, image: &ColorImage) {
    let rgb: Vec<u8> = image.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
    let (w, h) = (image.width() as u32, image.height() as u32);
    if let Err(e) = image::save_buffer(path, &rgb, w, h, image::ColorType::Rgb8) {
        log::error!("no se pudo guardar la captura: {e}");
    }
}

/// Guarda lo que se ve y cierra la ventana.
pub fn shoot(ctx: &Context, demo: &Demo) {
    let Some(path) = demo.shot.clone() else { return };
    ctx.request_repaint();
    // Desde el primer fotograma, para que las animaciones se hayan asentado.
    let (now, slot) = (ctx.input(|i| i.time), egui::Id::unique("foto"));
    let (first, done) = ctx.data(|d| d.get_temp(slot)).unwrap_or((now, false));
    let ready = !done && now - first > 2.4;
    ctx.data_mut(|d| d.insert_temp(slot, (first, done || ready)));
    if !ready {
        return;
    }
    let closer = ctx.clone();
    ctx.request_screenshot(move |image| {
        save(&path, &image);
        closer.send_viewport_cmd(ViewportCommand::Close);
        closer.request_repaint();
    });
}
