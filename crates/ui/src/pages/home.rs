//! Inicio: el eclipse en marcha y lo último que se ha guardado.

use egui::{Align2, Popup, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use eklypse_core::clip::{decimal, duration, size};
use eklypse_core::i18n::{Lang, T};
use eklypse_core::profile::MotionKind;
use eklypse_core::protocol::{Phase, Request, Status};

use crate::app::{App, Page};
use crate::dial::{Dial, Ray, Sun, unroll};
use crate::icons::Icon;
use crate::pages::clips::{self, card, card_height};
use crate::pages::settings::Tab;
use crate::shelf::Picture;
use crate::skin::{Once, Skin, body, display, mix, smooth, strong};
use crate::transit::{Face, Transit};
use crate::widgets::{self, Tone, button, button_with, text};

/// Un valor que viaja hasta otro.
#[derive(Clone, Copy, Debug)]
struct Glide {
    from: f32,
    to: f32,
    trip: Once,
}

impl Glide {
    fn at(value: f32) -> Self {
        Self { from: value, to: value, trip: Once::default() }
    }

    fn aim(&mut self, ctx: &egui::Context, to: f32, seconds: f32) -> f32 {
        if (to - self.to).abs() > f32::EPSILON {
            self.from = self.value(ctx);
            self.to = to;
            self.trip = Once::start(ctx, seconds);
        }
        self.value(ctx)
    }

    fn value(&self, ctx: &egui::Context) -> f32 {
        egui::lerp(self.from..=self.to, smooth(self.trip.progress(ctx)))
    }
}

pub struct State {
    /// Segundos que ha dado la aguja.
    head: usize,
    /// Lo que se ve en el sol y el paso de la luna cuando cambia.
    transit: Transit,
    light: Glide,
    bloom: Glide,
    /// La corona de camino a la tira del último clip.
    flight: Option<(Once, Vec<Ray>, f32)>,
    /// Lo que se dibujó en el último fotograma, por si hay que echarlo a volar.
    rays: Vec<Ray>,
    /// Lo que ocuparon entonces los mandos.
    tall: f32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            head: 0,
            transit: Transit::default(),
            light: Glide::at(1.0),
            bloom: Glide::at(0.0),
            flight: None,
            rays: Vec::new(),
            tall: 0.0,
        }
    }
}

impl State {
    /// Un segundo más: avanza la aguja si el búfer sigue corriendo.
    pub fn tick(&mut self, before: &Status, now: &Status) {
        let (old, new) = (&before.buffer.levels, &now.buffer.levels);
        if new.is_empty() {
            self.head = 0;
        } else if new.len() != old.len() {
            self.head = new.len();
        } else if new != old {
            self.head += 1;
        }
    }

    pub fn launch(&mut self, ctx: &egui::Context, seconds: f32) {
        if seconds > 0.0 && !self.rays.is_empty() {
            self.flight = Some((Once::start(ctx, seconds), self.rays.clone(), 2.2));
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let area = ui.max_rect();
    let columns = if area.width() > 1300.0 { 5 } else { 4 };
    let gap = 18.0;
    let wide = (area.width() - gap * (columns - 1) as f32) / columns as f32;
    // En ventanas bajas ceden las miniaturas, no el eclipse.
    let tall = card_height(wide);
    let below = 40.0 + tall + 14.0;
    let shelf_visible = area.height() - below > 260.0;
    let stage = Rect::from_min_max(
        area.min,
        pos2(area.right(), area.bottom() - if shelf_visible { below } else { 0.0 }),
    );
    eclipse(app, ui, stage);
    if !shelf_visible {
        return;
    }

    let mut lower = ui.new_child(
        UiBuilder::new()
            .id_salt("ultimos")
            .max_rect(Rect::from_min_max(pos2(area.left(), stage.bottom()), area.max)),
    );
    let skin = Skin::of(ui);
    lower.horizontal(|ui| {
        ui.set_height(widgets::HEIGHT);
        text(ui, T::HomeRecent.s(), strong(17.0), skin.text);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if !app.shelf.clips.is_empty() && button(ui, T::HomeAll.s(), Tone::Quiet).clicked() {
                app.go(&ui.ctx().clone(), Page::Clips);
            }
        });
    });
    let top = stage.bottom() + 40.0;
    if app.shelf.clips.is_empty() {
        if app.shelf.loaded {
            let at = pos2(area.left(), top + 6.0);
            let words = match app.profile().hotkeys.save {
                Some(key) => T::HomeEmpty.with(&[&key]),
                None => T::HomeEmptyNoKey.s().into(),
            };
            lower.painter().text(at, Align2::LEFT_TOP, words, body(14.5), skin.dim);
        }
        return;
    }
    let recent: Vec<_> = app.shelf.clips.iter().take(columns).cloned().collect();
    for (i, clip) in recent.iter().enumerate() {
        let x = area.left() + (wide + gap) * i as f32;
        let rect = Rect::from_min_size(pos2(x, top), vec2(wide, tall));
        let done = card(app, &mut lower, rect, clip, false);
        clips::act(app, ui.ctx(), clip, done);
        if i == 0
            && let Some((trip, rays, width)) = &app.home.flight
        {
            let t = trip.progress(ui.ctx());
            let picture = Rect::from_min_size(rect.min, vec2(wide, wide * 9.0 / 16.0));
            let strip = Rect::from_min_size(picture.left_bottom(), vec2(wide, clips::STRIP));
            unroll(ui.painter(), rays, strip, t, *width);
            if t >= 1.0 {
                app.home.flight = None;
            }
        }
    }
}

fn eclipse(app: &mut App, ui: &mut Ui, stage: Rect) {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let status = app.model.status.clone();
    let live = matches!(status.phase, Phase::Capturing | Phase::Away | Phase::Starting);

    // Los rayos llegan a 1,45 radios.
    let sun = (stage.height() / 2.0 / 1.52).min(stage.width() * 0.17).clamp(70.0, 168.0);
    let center = pos2(stage.left() + sun * 1.46, stage.center().y - 4.0);
    let slow = app.air.seconds(MotionKind::Eclipse, 1.2);
    // Parado no se tapa nada: solo luce menos.
    let light = match status.phase {
        Phase::Capturing | Phase::Starting | Phase::Idle => 1.0,
        Phase::Away => 0.6,
        Phase::Paused | Phase::Failed => 0.35,
    };
    let light = app.home.light.aim(&ctx, light, slow * 0.4);
    let bloom = app.home.bloom.aim(&ctx, if live { 1.0 } else { 0.55 }, slow);
    let wanted = match &status.game {
        None => Face::Empty,
        Some(game) => match &game.cover {
            Some(path) => Face::Cover(path.clone()),
            None => Face::Plain(game.id.clone()),
        },
    };
    let image = |app: &mut App, face: &Face| match face {
        Face::Cover(path) => app.shelf.picture(&ctx, &Picture::Cover(path.clone())),
        _ => None,
    };
    // Se encarga ya la nueva: así está lista cuando la luna se aparte.
    let ready = image(app, &wanted).is_some() || !matches!(wanted, Face::Cover(_));
    let now = ctx.input(|i| i.time);
    let moon = app.home.transit.pass(&wanted, ready, now, slow);
    if moon.is_some() {
        ctx.request_repaint();
    }
    let shown = app.home.transit.face().clone();
    let dial = Dial {
        center,
        sun,
        face: match (&shown, image(app, &shown)) {
            (Face::Empty, _) => Sun::Empty,
            (_, Some(cover)) => Sun::Cover(cover),
            _ => Sun::Plain,
        },
        light,
        levels: &status.buffer.levels,
        capacity: status.capacity.max(app.profile().capture.seconds) as usize,
        head: app.home.head,
        moon,
        bloom,
    };
    let painter = ui.painter().clone();
    dial.paint(&painter, &skin);
    app.home.rays = dial.rays(&skin);

    let left = center.x + sun * 1.46 + 46.0;
    let column = Rect::from_min_max(pos2(left, stage.top()), stage.max);
    let height = 290.0;
    // Centrados, salvo que por abajo no quepan.
    let lowest = column.bottom() - app.home.tall - 4.0;
    let top = (column.center().y - height / 2.0).min(lowest).max(column.top());
    let mut ui = ui.new_child(
        UiBuilder::new()
            .id_salt("mandos")
            .max_rect(Rect::from_min_size(pos2(left, top), vec2(column.width(), height))),
    );
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 5.0;
    controls(app, ui, &skin, &status);
    app.home.tall = ui.min_rect().height();
}

fn controls(app: &mut App, ui: &mut Ui, skin: &Skin, status: &Status) {
    let hotkeys = app.profile().hotkeys.clone();
    let title = match &status.game {
        Some(game) => game.name.clone(),
        None => T::HomeWaiting.s().into(),
    };
    // Los nombres largos encogen antes de recortarse.
    let mut big = 46.0;
    while big > 28.0 {
        let wide = ui.painter().layout_no_wrap(title.clone(), display(big), skin.text).size().x;
        if wide <= ui.available_width() {
            break;
        }
        big -= 2.0;
    }
    widgets::clipped(ui, &title, display(big), skin.text);

    let Some(_) = status.game else {
        text(ui, T::HomeWaitingHint.s(), body(16.0), skin.dim);
        ui.add_space(18.0);
        if button(ui, T::HomeAddGame.s(), Tone::Plain).clicked() {
            app.go(&ui.ctx().clone(), Page::Games);
        }
        ui.add_space(12.0);
        seen(app, ui, skin);
        heard(app, ui, skin);
        return;
    };

    let key = |k: Option<eklypse_core::Hotkey>| k.map(|k| k.to_string()).unwrap_or_default();
    let paused = matches!(status.phase, Phase::Paused | Phase::Failed);
    let can_save = status.buffer.seconds >= 1.0;
    if can_save {
        kept(ui, skin, status.buffer.seconds);
    }
    let state = match status.phase {
        Phase::Failed => {
            let problem = status.problem.unwrap_or(eklypse_core::protocol::Problem::Unexpected);
            let (what, fix) = problem.explain();
            Some((format!("{what}. {fix}."), skin.danger))
        }
        Phase::Paused => Some((T::StatePaused.s().into(), skin.dim)),
        Phase::Away if can_save && app.profile().capture.behind => {
            Some((T::StateBehind.s().into(), skin.dim))
        }
        Phase::Away => Some((T::StateAway.s().into(), skin.dim)),
        _ if !can_save => Some((T::StateStarting.s().into(), skin.dim)),
        _ => None,
    };
    if let Some((words, tone)) = state {
        text(ui, &words, body(16.0), tone);
    }
    ui.add_space(16.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_enabled_ui(can_save, |ui| {
            if button_with(ui, T::TraySave.s(), &key(hotkeys.save), Tone::Main).clicked() {
                app.send(Request::SaveClip);
            }
        });
        let words = if paused { T::TrayResume } else { T::TrayPause };
        if button_with(ui, words.s(), &key(hotkeys.pause), Tone::Quiet).clicked() {
            app.send(Request::SetPaused(!paused));
        }
        let recording = status.buffer.recording.is_some();
        let words = if recording { T::TrayRecordStop } else { T::TrayRecord };
        let tone = if recording { Tone::Danger } else { Tone::Quiet };
        ui.add_enabled_ui(!paused, |ui| {
            if button_with(ui, words.s(), &key(hotkeys.record), tone).clicked() {
                app.send(Request::SetRecording(!recording));
            }
        });
    });
    ui.add_space(12.0);
    seen(app, ui, skin);
    heard(app, ui, skin);
    ui.add_space(6.0);
    if let Some(seconds) = status.buffer.recording {
        ui.horizontal(|ui| {
            let (dot, _) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
            ui.painter().circle_filled(dot.center(), 4.5, skin.danger);
            text(ui, &T::StateRecording.with(&[&duration(seconds)]), body(14.0), skin.text);
        });
    }
    if let Some(video) = &status.video {
        let lang = Lang::current();
        let place = if video.on_disk { T::VideoOnDisk } else { T::VideoInMemory };
        let used = place.with(&[&size(status.buffer.bytes, lang)]);
        let line = T::VideoLine.with(&[
            &video.width,
            &video.height,
            &video.fps,
            &video.codec.label(),
            &used,
        ]);
        text(ui, &line, body(13.5), mix(skin.faint, skin.dim, 0.4));
        if status.buffer.dropped > 0 {
            let lost = decimal(f64::from(status.buffer.dropped), 0, lang);
            text(ui, &T::VideoDropped.with(&[&lost]), body(13.5), skin.danger);
        }
    }
}

/// Cuánto hay guardado, que es lo que se llevaría un clip ahora mismo.
fn kept(ui: &mut Ui, skin: &Skin, seconds: f32) {
    let painter = ui.painter().clone();
    let time = painter.layout_no_wrap(duration(seconds), display(30.0), skin.text);
    let words = painter.layout_no_wrap(T::HomeReady.s().into(), body(16.0), skin.dim);
    let size = vec2(time.size().x + 9.0 + words.size().x, time.size().y);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    // Sobre el mismo renglón, aunque la cifra sea mayor.
    let below = time.size().y - words.size().y;
    let at = pos2(rect.right() - words.size().x, rect.top() + below * 0.82);
    painter.galley(rect.min, time, skin.text);
    painter.galley(at, words, skin.dim);
}

/// El nombre de una fila, si lo tiene. Ocupa lo que el más largo: así empiezan todas a la vez.
fn label(ui: &mut Ui, skin: &Skin, words: Option<T>) {
    let lay = |t: T| ui.painter().layout_no_wrap(t.s().into(), body(14.5), skin.dim);
    let wide = lay(T::HomeSeen).size().x.max(lay(T::HomeHeard).size().x);
    let galley = words.map(lay);
    let (place, _) = ui.allocate_exact_size(vec2(wide + 6.0, widgets::HEIGHT), Sense::hover());
    if let Some(galley) = galley {
        let at = pos2(place.left(), place.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, skin.dim);
    }
}

/// Lo que se ve en los clips: el juego o la pantalla entera.
fn seen(app: &mut App, ui: &mut Ui, skin: &Skin) {
    let desktop = app.model.status.desktop;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        label(ui, skin, Some(T::HomeSeen));
        for (whole, name, tip) in [
            (false, T::HomeSeenGame, T::HomeSeenGameTip),
            (true, T::HomeSeenDesktop, T::HomeSeenDesktopTip),
        ] {
            let lit = widgets::lit(ui, name.s(), desktop == whole).on_hover_text(tip.s());
            if lit.clicked() && desktop != whole {
                app.send(Request::SetDesktop(whole));
                if whole {
                    app.tell(T::HomeDesktopTold.s(), T::HomeDesktopToldHint.s());
                }
            }
        }
    });
    // Solo hace falta contarlo cuando no es lo de siempre.
    let mut settings = app.model.settings.clone();
    if settings.desktop == desktop {
        return;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        label(ui, skin, None);
        ui.add_space(4.0);
        text(ui, T::HomeSeenNow.s(), body(13.5), skin.dim);
        if button(ui, T::HomeSeenKeep.s(), Tone::Quiet).clicked() {
            settings.desktop = desktop;
            app.put_settings(settings);
        }
    });
}

/// Lo que se oye en los clips, a mano para cambiarlo sin salir de aquí.
fn heard(app: &mut App, ui: &mut Ui, skin: &Skin) {
    /// Más no caben con holgura; el resto está en el menú.
    const SHOWN: usize = 4;
    let ctx = ui.ctx().clone();
    // Grabando el escritorio no hay un juego aparte: es el equipo entero.
    let desktop = app.model.status.desktop;
    let before = app.profile().clone();
    let mut profile = before.clone();
    let audio = &mut profile.audio;
    let tips = [T::HomeHeardOn.s(), T::HomeHeardOff.s()];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        label(ui, skin, Some(T::HomeHeard));
        let first = if desktop { T::HomeHeardComputer } else { T::HomeHeardGame };
        widgets::sun(ui, first.s(), &mut audio.game, tips);
        widgets::sun(ui, T::HomeHeardMic.s(), &mut audio.mic, tips);
        for sound in audio.apps.iter_mut().take(SHOWN) {
            ui.push_id(&sound.exe, |ui| widgets::sun(ui, &sound.name, &mut sound.on, tips));
        }
        if !desktop {
            widgets::sun(ui, T::HomeHeardOthers.s(), &mut audio.others, tips);
        }
        let more = widgets::icon_button(ui, Icon::Plus, T::HomeHeardAdd.s());
        Popup::menu(&more).width(250.0).frame(widgets::menu_frame(skin)).show(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            app.sounds.watch(&ctx, app.model.status.pid);
            ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
                for sound in audio.apps.iter_mut().skip(SHOWN) {
                    if widgets::entry(ui, &sound.name, sound.on).clicked() {
                        sound.on = !sound.on;
                        ui.close();
                    }
                }
                for program in app.sounds.programs() {
                    let on = audio.now(desktop).hears(&program.exe);
                    if !audio.apps.iter().any(|s| s.exe == program.exe)
                        && widgets::entry(ui, &program.name, on).clicked()
                    {
                        audio.set_app(&program.exe, &program.name, !on);
                        ui.close();
                    }
                }
            });
            ui.separator();
            if widgets::entry(ui, T::HomeHeardMore.s(), false).clicked() {
                app.settings.tab = Tab::Sound;
                app.go(&ctx, Page::Settings);
                ui.close();
            }
        });
    });
    if profile != before {
        app.put_profile(&ctx, profile);
    }
}
