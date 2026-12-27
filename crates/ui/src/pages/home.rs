//! Inicio: el eclipse en marcha y lo último que se ha guardado.

use egui::{Align2, Color32, Popup, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use eklypse_core::clip::{decimal, duration, size};
use eklypse_core::i18n::{Lang, T};
use eklypse_core::profile::{AppSound, GameAudio, MotionKind};
use eklypse_core::protocol::{Phase, Request, Status};

use crate::app::{App, Page};
use crate::dial::{Dial, Ray, unroll};
use crate::icons::Icon;
use crate::pages::clips::{self, card, card_height};
use crate::pages::settings::Tab;
use crate::shelf::Picture;
use crate::skin::{Once, Skin, body, display, mix, smooth, strong};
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
    moon: Glide,
    bloom: Glide,
    /// La corona de camino a la tira del último clip.
    flight: Option<(Once, Vec<Ray>, f32)>,
    /// Lo que se dibujó en el último fotograma, por si hay que echarlo a volar.
    rays: Vec<Ray>,
    /// Qué volver a oír al encender el juego: solo él o todo el equipo.
    unmuted: GameAudio,
}

impl Default for State {
    fn default() -> Self {
        Self {
            head: 0,
            moon: Glide::at(1.0),
            bloom: Glide::at(0.0),
            flight: None,
            rays: Vec::new(),
            unmuted: GameAudio::Game,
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
        let done = card(app, &mut lower, rect, clip);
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
    let slow = app.air.seconds(MotionKind::Eclipse, 1.1);
    let target = match status.phase {
        Phase::Capturing | Phase::Starting => 0.0,
        Phase::Away => 0.16,
        Phase::Paused | Phase::Failed => 0.42,
        Phase::Idle => 1.0,
    };
    let moon = app.home.moon.aim(&ctx, target, slow);
    let bloom = app.home.bloom.aim(&ctx, if live { 1.0 } else { 0.55 }, slow);
    let cover = status
        .game
        .as_ref()
        .and_then(|g| g.cover.clone())
        .and_then(|path| app.shelf.picture(&ctx, &Picture::Cover(path)));
    let dial = Dial {
        center,
        sun,
        cover,
        empty: status.game.is_none(),
        levels: &status.buffer.levels,
        capacity: status.capacity.max(app.profile().capture.seconds) as usize,
        head: app.home.head,
        phase: moon,
        angle: -0.72,
        bloom,
    };
    let painter = ui.painter().clone();
    dial.paint(&painter, &skin);
    app.home.rays = dial.rays(&skin);

    // Sobre la luna, cuánto hay guardado.
    let shown = 1.0 - smooth(moon / 0.12);
    if live && shown > 0.0 {
        let ink = Color32::from_gray(245).gamma_multiply(shown);
        let time = duration(status.buffer.seconds);
        let at = center - vec2(0.0, sun * 0.09);
        painter.text(at, Align2::CENTER_CENTER, time, display(sun * 0.52), ink);
        let under = center + vec2(0.0, sun * 0.30);
        let ink = Color32::from_gray(165).gamma_multiply(shown);
        painter.text(under, Align2::CENTER_CENTER, T::HomeReady.s(), body(sun * 0.115), ink);
    }

    let left = center.x + sun * 1.46 + 46.0;
    let column = Rect::from_min_max(pos2(left, stage.top()), stage.max);
    let height = 290.0;
    let top = column.center().y - height / 2.0;
    let mut ui = ui.new_child(
        UiBuilder::new()
            .id_salt("mandos")
            .max_rect(Rect::from_min_size(pos2(left, top), vec2(column.width(), height))),
    );
    let ui = &mut ui;
    ui.spacing_mut().item_spacing.y = 5.0;
    controls(app, ui, &skin, &status);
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
        heard(app, ui, skin);
        return;
    };

    let key = |k: Option<eklypse_core::Hotkey>| k.map(|k| k.to_string()).unwrap_or_default();
    let paused = matches!(status.phase, Phase::Paused | Phase::Failed);
    let (state, tone) = match status.phase {
        Phase::Failed => {
            let problem = status.problem.unwrap_or(eklypse_core::protocol::Problem::Unexpected);
            let (what, fix) = problem.explain();
            (format!("{what}. {fix}."), skin.danger)
        }
        Phase::Paused => (T::StatePaused.s().into(), skin.dim),
        Phase::Away => (T::StateAway.s().into(), skin.dim),
        Phase::Starting => (T::StateStarting.s().into(), skin.dim),
        _ => (T::StateCapturing.with(&[&duration(status.capacity as f32)]), skin.dim),
    };
    text(ui, &state, body(16.0), tone);
    ui.add_space(18.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let can_save = status.buffer.seconds >= 1.0;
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

/// Lo que se oye en los clips, a mano para cambiarlo sin salir de aquí.
fn heard(app: &mut App, ui: &mut Ui, skin: &Skin) {
    /// Más no caben con holgura; el resto está en el menú.
    const SHOWN: usize = 4;
    let ctx = ui.ctx().clone();
    let before = app.profile().clone();
    let mut profile = before.clone();
    let audio = &mut profile.audio;
    let tips = [T::HomeHeardOn.s(), T::HomeHeardOff.s()];
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(2.0, 2.0);
        let label = ui.painter().layout_no_wrap(T::HomeHeard.s().into(), body(14.5), skin.dim);
        let place = vec2(label.size().x + 6.0, widgets::HEIGHT);
        let (place, _) = ui.allocate_exact_size(place, Sense::hover());
        let at = pos2(place.left(), place.center().y - label.size().y / 2.0);
        ui.painter().galley(at, label, skin.dim);

        let whole = audio.game == GameAudio::System;
        let name = if whole { T::HomeHeardAll } else { T::HomeHeardGame };
        let mut on = audio.game != GameAudio::Off;
        if widgets::sun(ui, name.s(), &mut on, tips) {
            if on {
                audio.game = app.home.unmuted;
            } else {
                app.home.unmuted = std::mem::replace(&mut audio.game, GameAudio::Off);
            }
        }
        widgets::sun(ui, T::HomeHeardMic.s(), &mut audio.mic, tips);
        if whole {
            // Los programas ya van dentro.
            return;
        }
        for sound in audio.apps.iter_mut().take(SHOWN) {
            ui.push_id(&sound.exe, |ui| widgets::sun(ui, &sound.name, &mut sound.on, tips));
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
                    if !audio.apps.iter().any(|s| s.exe == program.exe)
                        && widgets::entry(ui, &program.name, false).clicked()
                    {
                        audio.apps.push(AppSound::new(&program.exe, &program.name));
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
