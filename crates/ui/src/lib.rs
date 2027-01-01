//! La ventana de Eklypse.
//!
//! Vive en su propio proceso y solo mientras está abierta: al cerrarla no queda
//! en memoria ni un byte de la interfaz.

mod app;
mod demo;
mod dial;
mod icons;
mod pages;
mod player;
mod preview;
mod ribbon;
pub mod setup;
mod shelf;
mod skin;
mod sounds;
mod strip;
mod sys;
mod transit;
mod update;
mod widgets;

use std::io::{BufReader, stdin, stdout};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use egui::{Context, IconData, ViewportBuilder, vec2};
use eklypse_core::paths::Paths;
use eklypse_core::protocol::{Event, Request, receive, send};
use eklypse_core::raster::{Mark, mark};

pub use preview::{Drawing, Joypad};
pub use sounds::{Activity, Ear, Microphone, Mixer, Program, Sound};

/// Lo que la ventana necesita saber al arrancar.
pub struct Options {
    pub paths: Paths,
    /// Idioma del sistema, como `es-ES`.
    pub locale: String,
    pub sound: Sound,
    pub drawing: Drawing,
    pub demo: Option<Demo>,
}

/// Datos inventados, para enseñar la ventana sin nada de quien la usa.
#[derive(Clone, Debug, Default)]
pub struct Demo {
    /// Página que se abre.
    pub page: String,
    /// Guarda una captura aquí y se cierra.
    pub shot: Option<PathBuf>,
    /// Guarda aquí las animaciones de la página, fotograma a fotograma.
    pub film: Option<PathBuf>,
    pub size: Option<(f32, f32)>,
    pub locale: Option<String>,
    /// `day`, `black` o `fixed`: otro aspecto que el de fábrica.
    pub look: Option<String>,
}

impl Demo {
    fn hidden(&self) -> bool {
        self.shot.is_some() || self.film.is_some()
    }
}

/// Los dos extremos de la conversación con el proceso central.
pub(crate) struct Link {
    pub inbox: Receiver<Event>,
    pub requests: Sender<Request>,
}

impl Link {
    fn pipe(ctx: &Context) -> Self {
        let (events, inbox) = channel();
        let (requests, outbox) = channel::<Request>();
        let ctx = ctx.clone();
        thread::spawn(move || {
            for event in receive(BufReader::new(stdin())) {
                if events.send(event).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
            // El central ha terminado: sin él la ventana no pinta nada.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx.request_repaint();
        });
        thread::spawn(move || {
            let mut out = stdout();
            for request in outbox {
                if send(&mut out, &request).is_err() {
                    return;
                }
            }
        });
        Self { inbox, requests }
    }
}

/// Una ventana sin marco y con nuestro icono.
fn viewport(size: (f32, f32), demo: Option<&Demo>) -> ViewportBuilder {
    let icon = IconData { rgba: mark(64, Mark::default()).to_rgba(), width: 64, height: 64 };
    let viewport = ViewportBuilder::default()
        .with_title("Eklypse")
        .with_app_id("eklypse")
        .with_icon(icon)
        .with_decorations(false)
        .with_inner_size(vec2(size.0, size.1));
    // Las capturas se hacen fuera de la pantalla, sin molestar a nadie.
    if demo.is_some_and(Demo::hidden) {
        viewport.with_position([-9000.0, 0.0]).with_active(false).with_taskbar(false)
    } else {
        viewport
    }
}

/// Sombra y letra, lo primero al crear cualquier ventana.
fn dress(cc: &eframe::CreationContext) {
    #[cfg(windows)]
    if let Some(window) = cc.winit_window() {
        use winit::platform::windows::WindowExtWindows;
        window.set_undecorated_shadow(true);
    }
    skin::install_fonts(&cc.egui_ctx);
}

pub fn run(options: Options) -> Result<(), String> {
    if let Some(demo) = options.demo.as_ref().filter(|d| d.page.starts_with("setup")) {
        return setup::run(demo::setup(demo));
    }
    let size = options.demo.as_ref().and_then(|d| d.size).unwrap_or((1120.0, 740.0));
    let viewport = viewport(size, options.demo.as_ref()).with_min_inner_size(vec2(900.0, 600.0));
    let hidden = options.demo.as_ref().is_some_and(Demo::hidden);
    let native = eframe::NativeOptions {
        viewport,
        centered: !hidden,
        dithering: true,
        ..Default::default()
    };
    eframe::run_native(
        "Eklypse",
        native,
        Box::new(|cc| {
            dress(cc);
            let link = match &options.demo {
                Some(demo) => demo::link(&cc.egui_ctx, demo),
                None => Link::pipe(&cc.egui_ctx),
            };
            Ok(Box::new(app::App::new(&cc.egui_ctx, options, link)))
        }),
    )
    .map_err(|e| e.to_string())
}
