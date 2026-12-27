//! La biblioteca de clips.

use chrono::Local;
use egui::{
    Align2, Color32, Context, CursorIcon, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2,
};
use eklypse_core::clip::{duration, size, when};
use eklypse_core::i18n::{Lang, T};

use crate::app::App;
use crate::icons::{self, Icon};
use crate::pages::editor::Editor;
use crate::shelf::{Clip, Picture};
use crate::skin::{Skin, body, mix, strong};
use crate::widgets::{self, Tone, button, clipped, text};
use crate::{strip, sys};

/// Alto de la tira de volumen bajo cada miniatura.
pub const STRIP: f32 = 20.0;

#[derive(Default)]
pub struct State {
    /// Solo los de este juego.
    pub game: Option<String>,
    pub favorites: bool,
}

pub enum Act {
    Open,
    Star,
    Copy,
    Reveal,
    Trash,
}

pub fn card_height(width: f32) -> f32 {
    width * 9.0 / 16.0 + STRIP + 50.0
}

/// Un clip: su imagen y, debajo, su sonido de principio a fin.
pub fn card(app: &mut App, ui: &mut Ui, rect: Rect, clip: &Clip) -> Option<Act> {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let id = ui.scope_id().with(&clip.path);
    let response = ui.interact(rect, id, Sense::click());
    let over = response.contains_pointer() || response.has_focus();
    let near = ctx.animate_bool_with_time(id.with("cerca"), over, skin.quick);
    let picture = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width() * 9.0 / 16.0));
    let painter = ui.painter_at(rect.expand(3.0));

    painter.rect_filled(picture, 4, skin.moon);
    if let Some((texture, real)) = app.shelf.picture(&ctx, &Picture::Frame(clip.path.clone())) {
        let seen = ctx.animate_bool_with_time(id.with("imagen"), true, skin.quick * 1.6);
        // Entera y centrada: recortar un juego a otra proporción esconde cosas.
        let scale = (picture.width() / real.x).min(picture.height() / real.y);
        let place = Rect::from_center_size(picture.center(), real * scale);
        let shape = egui::epaint::RectShape::filled(place, 4, Color32::WHITE.gamma_multiply(seen))
            .with_texture(texture, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)));
        painter.add(shape);
    }
    let tone = app.game(&clip.game_id).and_then(|g| g.colors).map_or(skin.accent, |c| {
        crate::skin::color(eklypse_core::theme::Theme::derive(&c, Default::default(), 1.0).accent)
    });
    let track = Rect::from_min_size(picture.left_bottom(), vec2(rect.width(), STRIP));
    let quiet = mix(skin.line, tone, 0.35);
    strip::paint(&painter, track, &clip.wave, 0.0..1.0, mix(quiet, tone, near), skin.line);

    let words = Rect::from_min_max(pos2(rect.left(), track.bottom() + 6.0), rect.max);
    let long = painter.layout_no_wrap(duration(clip.seconds), body(13.5), skin.dim);
    let mut lines = ui.new_child(UiBuilder::new().max_rect(Rect::from_min_max(
        words.min,
        pos2(words.right() - long.size().x - 10.0, words.bottom()),
    )));
    lines.spacing_mut().item_spacing.y = 1.0;
    clipped(&mut lines, &clip.game, strong(14.5), skin.text);
    let mut detail = when(clip.date(), Local::now(), Lang::current());
    if clip.controls {
        detail = format!("{detail} ({})", T::ClipWithControls.s());
    }
    clipped(&mut lines, &detail, body(13.0), skin.dim);
    painter.galley(pos2(words.right() - long.size().x, words.top() + 1.0), long, skin.dim);

    let mut act = None;
    let starred = app.shelf.is_favorite(clip);
    if near > 0.0 || starred {
        let tools: &[(Icon, T)] = if near > 0.0 {
            &[(Icon::Trash, T::ClipTrash), (Icon::Folder, T::ClipReveal), (Icon::Copy, T::ClipCopy)]
        } else {
            &[]
        };
        let star = if starred { Icon::StarFull } else { Icon::Star };
        let mut spot =
            Rect::from_min_size(picture.right_top() + vec2(-35.0, 5.0), vec2(30.0, 30.0));
        for (icon, tip) in tools.iter().copied().chain([(star, T::ClipStar)]) {
            let fade = if icon == Icon::StarFull { 1.0 } else { near };
            let tool = ui.interact(spot, id.with(tip as u16), Sense::click());
            let ink = if icon == Icon::StarFull { skin.corona } else { Color32::from_gray(225) };
            let ink = if tool.hovered() { Color32::WHITE } else { ink };
            painter.rect_filled(spot, 3, Color32::from_black_alpha(175).gamma_multiply(fade));
            icons::paint(&painter, spot.shrink(7.5), icon, ink.gamma_multiply(fade));
            if tool.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip.s()).clicked() {
                act = Some(match tip {
                    T::ClipTrash => Act::Trash,
                    T::ClipReveal => Act::Reveal,
                    T::ClipCopy => Act::Copy,
                    _ => Act::Star,
                });
            }
            spot = spot.translate(vec2(-32.0, 0.0));
        }
    }
    if response.has_focus() {
        let stroke = egui::Stroke::new(1.5, skin.accent);
        painter.rect_stroke(rect.expand(2.0), 5, stroke, egui::StrokeKind::Outside);
    }
    if act.is_none() && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        act = Some(Act::Open);
    }
    act
}

pub fn act(app: &mut App, ctx: &Context, clip: &Clip, act: Option<Act>) {
    match act {
        Some(Act::Open) => app.editor = Some(Editor::open(ctx, clip.clone())),
        Some(Act::Star) => {
            let on = !app.shelf.is_favorite(clip);
            app.shelf.set_favorite(&clip.path, on);
        }
        Some(Act::Copy) => copy(app, clip),
        Some(Act::Reveal) => sys::reveal(&clip.path),
        Some(Act::Trash) => {
            trash(app, clip);
        }
        None => {}
    }
}

pub fn copy(app: &mut App, clip: &Clip) {
    match sys::copy(&clip.path) {
        Ok(()) => app.tell(T::ClipCopied.s(), T::ClipCopiedHint.s()),
        Err(e) => app.say(T::ClipCopyFailed.s(), e.to_string()),
    }
}

/// Va a la papelera, así que no hace falta preguntar.
pub fn trash(app: &mut App, clip: &Clip) -> bool {
    match sys::trash(&clip.path) {
        Ok(()) => {
            app.shelf.clips.retain(|c| c.path != clip.path);
            app.shelf.set_favorite(&clip.path, false);
            app.shelf.rescan();
            true
        }
        Err(e) => {
            app.say(T::ClipTrashFailed.s(), e.to_string());
            false
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let mut names: Vec<String> = app.shelf.clips.iter().map(|c| c.game.clone()).collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup();
    if app.clips.game.as_ref().is_some_and(|g| !names.contains(g)) {
        app.clips.game = None;
    }

    ui.add_space(10.0);
    // Las palabras llevan margen propio: así el texto cae en la línea del resto.
    let bar = ui.available_rect_before_wrap();
    let bar = Rect::from_min_max(bar.min - vec2(8.0, 0.0), pos2(bar.right(), bar.top() + 40.0));
    ui.new_child(UiBuilder::new().id_salt("filtros").max_rect(bar)).horizontal(|ui| {
        ui.set_height(40.0);
        if widgets::word(ui, T::ClipsAll.s(), !app.clips.favorites, 17.0).clicked() {
            app.clips.favorites = false;
        }
        if widgets::word(ui, T::ClipsFavorites.s(), app.clips.favorites, 17.0).clicked() {
            app.clips.favorites = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if button(ui, T::ClipsFolder.s(), Tone::Quiet).clicked() {
                let folder = app.profile().storage.folder.clone();
                let folder = folder.unwrap_or_else(eklypse_core::paths::Paths::default_clips);
                if folder.is_dir() {
                    sys::open(&folder);
                } else {
                    app.say(T::ClipsNoFolder.s(), T::ClipsNoFolderHint.s());
                }
            }
            if names.len() > 1 {
                let options: Vec<(Option<String>, String)> =
                    std::iter::once((None, T::ClipsEveryGame.s().to_owned()))
                        .chain(names.iter().map(|n| (Some(n.clone()), n.clone())))
                        .collect();
                let current = app.clips.game.clone();
                let shown = current.clone().unwrap_or_else(|| T::ClipsEveryGame.s().into());
                if let Some(game) = widgets::pick(ui, &shown, &current, &options) {
                    app.clips.game = game;
                }
            }
        });
    });

    ui.add_space(46.0);

    let clips: Vec<Clip> = app
        .shelf
        .clips
        .iter()
        .filter(|c| app.clips.game.as_ref().is_none_or(|g| *g == c.game))
        .filter(|c| !app.clips.favorites || app.shelf.is_favorite(c))
        .cloned()
        .collect();
    if clips.is_empty() {
        if app.shelf.loaded {
            empty(app, ui, &skin);
        }
        return;
    }
    let bytes: u64 = clips.iter().map(|c| c.bytes).sum();
    let count = if clips.len() == 1 { T::ClipsCountOne } else { T::ClipsCount };
    let line = count.with(&[&clips.len(), &size(bytes, Lang::current())]);
    text(ui, &line, body(13.5), skin.dim);
    ui.add_space(8.0);

    let gap = 20.0;
    // Hueco para el contorno del clip que tenga el foco del teclado.
    let edge = 4.0;
    let area = ui.available_rect_before_wrap().expand2(vec2(edge, 0.0));
    let mut ui = ui.new_child(UiBuilder::new().max_rect(area));
    let room = area.width() - edge * 2.0;
    let columns = ((room + gap) / (250.0 + gap)).floor().max(1.0) as usize;
    let wide = (room - gap * (columns - 1) as f32) / columns as f32;
    let tall = card_height(wide);
    let rows = clips.len().div_ceil(columns);
    ui.spacing_mut().item_spacing.y = 16.0;
    // Solo se tocan las filas a la vista: da igual tener diez clips que mil.
    let list = ScrollArea::vertical().auto_shrink(false).content_margin(edge);
    list.show_rows(&mut ui, tall, rows, |ui, seen| {
        for row in seen {
            let (line, _) = ui.allocate_exact_size(vec2(room, tall), Sense::hover());
            for (i, clip) in clips.iter().skip(row * columns).take(columns).enumerate() {
                let x = line.left() + (wide + gap) * i as f32;
                let rect = Rect::from_min_size(pos2(x, line.top()), vec2(wide, tall));
                let done = card(app, ui, rect, clip);
                act(app, &ctx, clip, done);
            }
        }
    });
}

fn empty(app: &App, ui: &mut Ui, skin: &Skin) {
    let area = ui.available_rect_before_wrap();
    let center = area.center() - vec2(0.0, 40.0);
    let (title, detail) = if app.shelf.clips.is_empty() {
        let hint = match app.profile().hotkeys.save {
            Some(key) => T::HomeEmpty.with(&[&key]),
            None => T::HomeEmptyNoKey.s().into(),
        };
        (T::ClipsEmpty.s(), hint)
    } else {
        (T::ClipsNoMatch.s(), T::ClipsNoMatchHint.s().into())
    };
    // Una tira en silencio: el sitio donde irá el primer clip.
    let line = Rect::from_center_size(center - vec2(0.0, 38.0), vec2(260.0, 24.0));
    strip::paint(ui.painter(), line, &[], 0.0..0.0, skin.line, skin.line);
    let painter = ui.painter();
    painter.text(center, Align2::CENTER_CENTER, title, strong(20.0), skin.text);
    painter.text(center + vec2(0.0, 28.0), Align2::CENTER_CENTER, detail, body(14.5), skin.dim);
}
