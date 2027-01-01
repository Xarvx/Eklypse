//! La ventana que instala Eklypse, y la que lo quita.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use egui::{
    Align, Align2, CentralPanel, Color32, Frame, Id, Layout, Rect, Sense, Ui, UiBuilder,
    ViewportCommand, pos2, vec2,
};
use eklypse_core::i18n::T;
use eklypse_core::news::VERSION;
use eklypse_core::profile::{Look, Motion};

use crate::icons::{self, Icon};
use crate::skin::{Atmosphere, Skin, body, display, mix, smooth};
use crate::widgets::{self, Tone, button, text};
use crate::{Demo, demo, sys};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Job {
    Install,
    /// Ya se usaba Eklypse en este equipo.
    Update,
    Remove,
}

/// Lo que se puede elegir.
#[derive(Clone, Debug)]
pub struct Choice {
    pub desktop: bool,
    pub startup: bool,
    /// Al quitarlo, borrar también perfiles y ajustes.
    pub data: bool,
}

pub type Work = Box<dyn Fn(&Choice) -> io::Result<()> + Send + Sync>;

pub struct Options {
    pub job: Job,
    pub dir: PathBuf,
    pub choice: Choice,
    pub work: Work,
    pub open: Box<dyn Fn()>,
    pub demo: Option<Demo>,
}

enum Step {
    Ask,
    Working(Receiver<io::Result<()>>),
    Done,
    Failed(String),
}

struct Setup {
    job: Job,
    dir: PathBuf,
    choice: Choice,
    work: Arc<Work>,
    open: Box<dyn Fn()>,
    step: Step,
    air: Atmosphere,
    demo: Option<Demo>,
}

const SIZE: (f32, f32) = (560.0, 430.0);

pub fn run(options: Options) -> Result<(), String> {
    let Options { job, dir, choice, work, open, demo } = options;
    let viewport = crate::viewport(SIZE, demo.as_ref()).with_resizable(false);
    let centered = demo.is_none();
    let native = eframe::NativeOptions { viewport, centered, ..Default::default() };
    eframe::run_native(
        "Eklypse",
        native,
        Box::new(move |cc| {
            crate::dress(cc);
            let theme = Atmosphere::derive(&Look::default(), None, None, None);
            let done = demo.as_ref().is_some_and(|d| d.page == "setup-done");
            Ok(Box::new(Setup {
                job,
                dir,
                choice,
                work: Arc::new(work),
                open,
                step: if done { Step::Done } else { Step::Ask },
                air: Atmosphere::new(theme, sys::animations()),
                demo,
            }))
        }),
    )
    .map_err(|e| e.to_string())
}

impl eframe::App for Setup {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        let theme = Atmosphere::derive(&Look::default(), None, None, None);
        self.air.steer(ctx, theme, &Motion::default(), false);
        if let Step::Working(result) = &self.step
            && let Ok(result) = result.try_recv()
        {
            self.step = match result {
                Ok(()) => Step::Done,
                Err(e) => {
                    log::error!("la instalación ha fallado: {e}");
                    Step::Failed(e.to_string())
                }
            };
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let skin = Skin::of(ui);
        CentralPanel::default().frame(Frame::new().fill(skin.ground)).show(ui, |ui| {
            self.paint(ui, &skin);
        });
        if let Some(demo) = &self.demo {
            demo::shoot(&ctx, demo);
        }
    }
}

impl Setup {
    fn start(&mut self, ctx: &egui::Context) {
        let (outbox, inbox) = channel();
        let (work, choice, ctx) = (self.work.clone(), self.choice.clone(), ctx.clone());
        self.step = Step::Working(inbox);
        thread::spawn(move || {
            let _ = outbox.send(work(&choice));
            ctx.request_repaint();
        });
    }

    fn paint(&mut self, ui: &mut Ui, skin: &Skin) {
        let ctx = ui.ctx().clone();
        let full = ui.max_rect();
        let bar = Rect::from_min_size(full.min, vec2(full.width(), 44.0));
        if ui.interact(bar, Id::unique("barra"), Sense::drag()).drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }
        let working = matches!(self.step, Step::Working(_));
        let corner = Rect::from_min_size(pos2(full.right() - 46.0, full.top()), vec2(46.0, 36.0));
        let close = ui.interact(corner, Id::unique("cerrar"), Sense::click());
        if !working {
            let near = ctx.animate_bool_with_time(close.id, close.hovered(), skin.quick);
            let red = Color32::from_rgb(0xC4, 0x2B, 0x1C);
            ui.painter().rect_filled(corner, 0, red.gamma_multiply(near));
            let ink = mix(skin.dim, Color32::WHITE, near);
            let place = Rect::from_center_size(corner.center(), vec2(14.0, 14.0));
            icons::paint(ui.painter(), place, Icon::Close, ink);
            if close.clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }

        // La luna se aparta según avanza la instalación.
        let orb = pos2(full.left() + 82.0, full.top() + 96.0);
        let clear = matches!(self.step, Step::Done) && self.job != Job::Remove;
        let t = smooth(ctx.animate_bool_with_time(Id::unique("luna"), clear, 0.9));
        ui.painter().circle_filled(orb, 42.0, skin.accent);
        if t < 1.0 {
            let away = vec2(5.0, -4.0) + vec2(80.0, -62.0) * t;
            let painter = ui.painter_at(Rect::from_center_size(orb, vec2(84.0, 84.0)));
            painter.circle_filled(orb + away, 37.0 - 3.0 * t, skin.ground);
        }

        let (title, detail) = match (&self.step, self.job) {
            (Step::Ask, Job::Install) => (T::SetupTitle, T::SetupWhat.s().to_owned()),
            (Step::Ask, Job::Update) => (T::SetupUpdateTitle, T::SetupKeeps.s().into()),
            (Step::Ask, Job::Remove) => (T::SetupRemoveTitle, T::SetupRemoveHint.s().into()),
            (Step::Working(_), Job::Remove) => (T::SetupRemoving, String::new()),
            (Step::Working(_), _) => (T::SetupWorking, String::new()),
            (Step::Done, Job::Remove) => (T::SetupRemoved, T::SetupRemovedHint.s().into()),
            (Step::Done, _) => (T::SetupDone, T::SetupDoneHint.s().into()),
            (Step::Failed(why), Job::Remove) => (T::SetupRemoveFailed, why.clone()),
            (Step::Failed(why), _) => (T::SetupFailed, why.clone()),
        };
        let words = Rect::from_min_max(
            pos2(full.left() + 152.0, full.top() + 62.0),
            pos2(full.right() - 40.0, full.top() + 170.0),
        );
        let mut head = ui.new_child(UiBuilder::new().id_salt("titulo").max_rect(words));
        text(&mut head, title.s(), display(28.0), skin.text);
        text(&mut head, &detail, body(14.5), skin.dim);

        let middle = Rect::from_min_max(
            pos2(full.left() + 40.0, full.top() + 182.0),
            pos2(full.right() - 40.0, full.bottom() - 90.0),
        );
        let mut rows = ui.new_child(UiBuilder::new().id_salt("opciones").max_rect(middle));
        rows.spacing_mut().item_spacing.y = 0.0;
        match (&self.step, self.job) {
            (Step::Ask, Job::Remove) => {
                let on = &mut self.choice.data;
                widgets::row(&mut rows, T::SetupRemoveData.s(), "", |ui| widgets::toggle(ui, on));
            }
            (Step::Ask, _) => {
                let on = &mut self.choice.desktop;
                widgets::row(&mut rows, T::SetupDesktop.s(), "", |ui| widgets::toggle(ui, on));
                let on = &mut self.choice.startup;
                widgets::row(&mut rows, T::SetupStartup.s(), "", |ui| widgets::toggle(ui, on));
                rows.add_space(12.0);
                let place = T::SetupPlace.with(&[&self.dir.display()]);
                widgets::clipped(&mut rows, &place, body(13.0), skin.faint);
            }
            (Step::Working(_), _) => {
                // No hay porcentaje que dar: dura un suspiro.
                let y = middle.top() + 20.0;
                let t = ctx.input(|i| i.time * 0.9).fract() as f32;
                let (a, b) = ((t * 1.4 - 0.4).max(0.0), (t * 1.4).min(1.0));
                let at = |t: f32| egui::lerp(middle.x_range(), t);
                let painter = rows.painter();
                painter.hline(middle.x_range(), y, egui::Stroke::new(4.0, skin.line));
                painter.hline(at(a)..=at(b), y, egui::Stroke::new(4.0, skin.accent));
                ctx.request_repaint();
            }
            _ => {}
        }

        let foot = Rect::from_min_max(
            pos2(full.left() + 40.0, full.bottom() - 76.0),
            pos2(full.right() - 40.0, full.bottom() - 28.0),
        );
        let builder = UiBuilder::new()
            .id_salt("pie")
            .max_rect(foot)
            .layout(Layout::right_to_left(Align::Center));
        let mut side = ui.new_child(builder);
        match (&self.step, self.job) {
            (Step::Working(_), _) => {}
            (Step::Done, Job::Remove) => {
                if button(&mut side, T::SetupClose.s(), Tone::Main).clicked() {
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            (Step::Done, _) => {
                if button(&mut side, T::SetupOpen.s(), Tone::Main).clicked() {
                    (self.open)();
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            (_, job) => {
                let words = match job {
                    Job::Install => T::SetupGo,
                    Job::Update => T::SetupGoUpdate,
                    Job::Remove => T::SetupRemove,
                };
                if button(&mut side, words.s(), Tone::Main).clicked() {
                    self.start(&ctx);
                }
            }
        }
        let note = format!("Eklypse {VERSION}, iXarvox");
        ui.painter().text(foot.left_center(), Align2::LEFT_CENTER, note, body(13.0), skin.faint);
    }
}
