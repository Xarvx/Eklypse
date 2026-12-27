//! Los juegos encontrados y lo que se quiere distinto en cada uno.
//!
//! La ficha está siempre puesta y la rejilla no se recoloca al elegir: lo único
//! que se mueve es la carátula elegida, que va de su sitio a la ficha.

use std::path::PathBuf;

use egui::{
    Color32, Context, CursorIcon, Id, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    pos2, vec2,
};
use eklypse_core::Game;
use eklypse_core::clip::duration;
use eklypse_core::game::Origin;
use eklypse_core::i18n::T;
use eklypse_core::profile::MotionKind;
use eklypse_core::protocol::Request;
use eklypse_core::settings::GamePrefs;

use crate::app::App;
use crate::shelf::Picture;
use crate::skin::{Once, Skin, body, color, display, mix, settle, strong};
use crate::widgets::{self, Tone, button, clipped, text};

/// Ancho de la ficha y lo que la separa de la rejilla.
const SIDE: f32 = 310.0;
const APART: f32 = 34.0;
/// Sitio alrededor de la rejilla para el contorno de lo elegido.
const EDGE: f32 = 4.0;

#[derive(Default)]
pub struct State {
    /// El que se ha pulsado. Sin ninguno, la ficha es la del que esté abierto.
    pub chosen: Option<String>,
    /// La carátula recién elegida, de camino a la ficha, y de dónde sale.
    flight: Option<(Once, Rect)>,
    search: String,
    /// Nombre a medio escribir y a qué juego pertenece.
    name: (String, String),
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let skin = Skin::of(ui);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.set_height(40.0);
        let id = Id::unique("buscar-juego");
        widgets::field(ui, id, &mut app.games.search, 260.0, T::GamesSearch.s());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if button(ui, T::GamesAdd.s(), Tone::Plain).clicked() {
                add(app);
            }
            if button(ui, T::GamesRescan.s(), Tone::Quiet).clicked() {
                app.send(Request::Rescan);
            }
        });
    });
    ui.add_space(10.0);

    let area = ui.available_rect_before_wrap();
    let grid = Rect::from_min_max(area.min, pos2(area.right() - SIDE - APART, area.bottom()));
    let mut games = app.model.games.clone();
    games.sort_by_key(|g| g.name.to_lowercase());
    let running = app.model.status.game.as_ref().map(|g| &g.id);
    let shown = [app.games.chosen.as_ref(), running]
        .into_iter()
        .flatten()
        .find_map(|id| games.iter().find(|g| g.id == *id))
        .or(games.first())
        .cloned();
    let needle = app.games.search.to_lowercase();
    games.retain(|g| needle.is_empty() || g.name.to_lowercase().contains(&needle));

    let mut list = ui.new_child(UiBuilder::new().id_salt("rejilla").max_rect(grid.expand(EDGE)));
    if games.is_empty() {
        let (title, hint) = if app.model.games.is_empty() {
            (T::GamesEmpty, T::GamesEmptyHint)
        } else {
            (T::GamesNoMatch, T::GamesNoMatchHint)
        };
        list.add_space(40.0);
        text(&mut list, title.s(), strong(19.0), skin.text);
        text(&mut list, hint.s(), body(14.5), skin.dim);
    } else {
        covers(app, &mut list, &games, shown.as_ref().map(|g| g.id.as_str()));
    }
    let Some(game) = shown else { return };
    let place = Rect::from_min_max(pos2(area.right() - SIDE, area.top()), area.max);
    let mut side = ui.new_child(UiBuilder::new().id_salt("lateral").max_rect(place));
    details(app, &mut side, &game);
}

fn covers(app: &mut App, ui: &mut Ui, games: &[Game], shown: Option<&str>) {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let gap = 18.0;
    let room = ui.available_width() - EDGE * 2.0;
    let columns = ((room + gap) / (138.0 + gap)).floor().max(1.0) as usize;
    let wide = (room - gap * (columns - 1) as f32) / columns as f32;
    let tall = wide * 1.5 + 28.0;
    let rows = games.len().div_ceil(columns);
    ui.spacing_mut().item_spacing.y = 14.0;
    let list = ScrollArea::vertical().auto_shrink(false).content_margin(EDGE);
    list.show_rows(ui, tall, rows, |ui, seen| {
        for row in seen {
            let (line, _) = ui.allocate_exact_size(vec2(room, tall), Sense::hover());
            for (i, game) in games.iter().skip(row * columns).take(columns).enumerate() {
                let x = line.left() + (wide + gap) * i as f32;
                let rect = Rect::from_min_size(pos2(x, line.top()), vec2(wide, tall));
                let response = ui.interact(rect, Id::unique(("juego", &game.id)), Sense::click());
                let near = ctx.animate_bool_with_time(response.id, response.hovered(), skin.quick);
                let art = Rect::from_min_size(rect.min, vec2(wide, wide * 1.5));
                let off = app.model.settings.prefs(&game.id).capture == Some(false);
                cover(app, ui, art, game, if off { 0.35 } else { 1.0 });
                let current = shown == Some(&game.id);
                let on = ctx.animate_bool_with_time(response.id.with("on"), current, skin.quick);
                let near = near.max(if response.has_focus() { 1.0 } else { 0.0 });
                if on > 0.0 || near > 0.0 {
                    let ink = mix(skin.dim.gamma_multiply(near), skin.accent, on);
                    let stroke = Stroke::new(2.0, ink);
                    ui.painter().rect_stroke(art.expand(3.0), 6, stroke, StrokeKind::Inside);
                }
                let below = Rect::from_min_max(pos2(rect.left(), art.bottom() + 6.0), rect.max);
                let mut words = ui.new_child(UiBuilder::new().max_rect(below));
                let ink = mix(skin.dim, skin.text, near.max(on));
                clipped(&mut words, &game.name, body(13.5), if off { skin.faint } else { ink });
                if response.on_hover_cursor(CursorIcon::PointingHand).clicked() && !current {
                    app.games.choose(&ctx, game, art, app.air.seconds(MotionKind::Interface, 0.32));
                }
            }
        }
    });
}

impl State {
    /// Pasa a la ficha de otro juego, con su carátula saliendo de `from`.
    pub fn choose(&mut self, ctx: &Context, game: &Game, from: Rect, lasts: f32) {
        self.chosen = Some(game.id.clone());
        self.flight = (lasts > 0.0).then(|| (Once::start(ctx, lasts), from));
    }
}

/// Carátula, o el nombre sobre el color del juego si no hay ninguna.
fn cover(app: &mut App, ui: &Ui, rect: Rect, game: &Game, fade: f32) {
    let skin = Skin::of(ui);
    let base = game.colors.map_or(skin.raised, |c| color(c.ground));
    ui.painter().rect_filled(rect, 4, base.gamma_multiply(fade));
    let picture = game.cover.clone().map(Picture::Cover);
    if let Some((texture, _)) = picture.and_then(|p| app.shelf.picture(ui.ctx(), &p)) {
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let tint = Color32::WHITE.gamma_multiply(fade);
        let shape = egui::epaint::RectShape::filled(rect, 4, tint).with_texture(texture, whole);
        ui.painter().add(shape);
    } else if game.cover.is_none() {
        let job = egui::text::LayoutJob::simple(
            game.name.clone(),
            strong(15.0),
            skin.text.gamma_multiply(fade),
            rect.width() - 20.0,
        );
        let galley = ui.painter().layout_job(job);
        let at = pos2(rect.left() + 10.0, rect.bottom() - galley.size().y - 10.0);
        ui.painter_at(rect).galley(at, galley, skin.text);
    }
}

fn details(app: &mut App, ui: &mut Ui, game: &Game) {
    let skin = Skin::of(ui);
    let before = app.model.settings.prefs(&game.id);
    let mut prefs = before.clone();
    let trip = app.games.flight.map_or(1.0, |(trip, _)| trip.progress(ui.ctx()));
    let above = ui.painter().clone();
    ScrollArea::vertical().id_salt(("ficha", &game.id)).auto_shrink(false).show(ui, |ui| {
        ui.set_width(SIDE - 10.0);
        // Lo escrito espera a que la carátula esté llegando.
        let ready = ((trip - 0.25) / 0.75).max(0.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            let (art, _) = ui.allocate_exact_size(vec2(92.0, 138.0), Sense::hover());
            match app.games.flight {
                Some((_, from)) if trip < 1.0 => {
                    // Por encima de la rejilla y de la propia ficha.
                    let mut over = ui.new_child(UiBuilder::new().max_rect(art));
                    over.set_clip_rect(above.ctx().content_rect());
                    let place = from.lerp_towards(&art, settle(trip));
                    cover(app, &over, place, game, 1.0);
                }
                _ => {
                    app.games.flight = None;
                    cover(app, ui, art, game, 1.0);
                }
            }
            ui.set_opacity(ready);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                let job = egui::text::LayoutJob::simple(
                    game.name.clone(),
                    display(24.0),
                    skin.text,
                    ui.available_width(),
                );
                ui.add(egui::Label::new(job));
                text(ui, game.origin.label(), body(13.5), skin.dim);
            });
        });
        ui.set_opacity(ready);
        widgets::heading(ui, T::GameName.s());
        if app.games.name.0 != game.id {
            app.games.name = (game.id.clone(), game.name.clone());
        }
        let id = Id::unique("nombre-juego");
        let edit = widgets::field(ui, id, &mut app.games.name.1, SIDE - 10.0, "");
        if edit.lost_focus() {
            let typed = app.games.name.1.trim().to_owned();
            if typed != game.name {
                prefs.name = (!typed.is_empty()).then_some(typed);
                app.games.name.0.clear();
            }
        }

        widgets::heading(ui, T::GameCapture.s());
        let mut capture = prefs.capture;
        let options =
            [(None, T::GameAsProfile.s()), (Some(true), T::Yes.s()), (Some(false), T::No.s())];
        if widgets::choice(ui, &mut capture, &options) {
            prefs.capture = capture;
        }

        widgets::heading(ui, T::GameLength.s());
        let normal = app.profile().capture.seconds;
        let lengths: Vec<(Option<u32>, String)> =
            std::iter::once((None, T::GameLengthProfile.with(&[&duration(normal as f32)])))
                .chain([15, 30, 60, 120, 300, 600].map(|s| (Some(s), duration(s as f32))))
                .collect();
        let shown = lengths.iter().find(|l| l.0 == prefs.seconds).map(|l| l.1.clone());
        let shown = shown.unwrap_or_else(|| duration(prefs.seconds.unwrap_or(normal) as f32));
        if let Some(seconds) = widgets::pick(ui, &shown, &prefs.seconds, &lengths) {
            prefs.seconds = seconds;
        }

        widgets::heading(ui, T::GameProfile.s());
        let profiles: Vec<(Option<String>, String)> =
            std::iter::once((None, T::GameProfileNone.s().to_owned()))
                .chain(app.model.profiles.iter().map(|p| (Some(p.id.clone()), p.name.clone())))
                .collect();
        let shown = profiles.iter().find(|p| p.0 == prefs.profile).map_or("", |p| &p.1).to_owned();
        if let Some(profile) = widgets::pick(ui, &shown, &prefs.profile, &profiles) {
            prefs.profile = profile;
        }

        widgets::heading(ui, T::GameLook.s());
        if let Some(mut colors) = game.colors {
            ui.horizontal(|ui| {
                let mut changed = widgets::swatch(ui, &mut colors.ground);
                changed |= widgets::swatch(ui, &mut colors.accent);
                changed |= widgets::swatch(ui, &mut colors.second);
                if changed {
                    prefs.colors = Some(colors);
                }
            });
            ui.add_space(4.0);
        }
        ui.horizontal(|ui| {
            if button(ui, T::GameCover.s(), Tone::Plain).clicked() {
                choose_cover(app, game, &mut prefs);
            }
            let custom = prefs.colors.is_some() || prefs.cover.is_some();
            if custom && button(ui, T::GameLookReset.s(), Tone::Quiet).clicked() {
                (prefs.cover, prefs.colors) = (None, None);
            }
        });
        if game.origin == Origin::Manual {
            ui.add_space(18.0);
            if button(ui, T::GameRemove.s(), Tone::Danger).clicked() {
                let mut settings = app.model.settings.clone();
                settings.manual.retain(|g| g.id != game.id);
                settings.set_prefs(&game.id, GamePrefs::default());
                app.model.games.retain(|g| g.id != game.id);
                app.games.chosen = None;
                app.put_settings(settings);
                prefs = before.clone();
            }
        }
        ui.add_space(24.0);
    });
    if prefs != before {
        let mut settings = app.model.settings.clone();
        settings.set_prefs(&game.id, prefs);
        // Se ve al momento, sin esperar a la vuelta del proceso central.
        if let Some(slot) = app.model.games.iter_mut().find(|g| g.id == game.id) {
            settings.apply(slot);
        }
        app.put_settings(settings);
    }
}

fn choose_cover(app: &mut App, game: &Game, prefs: &mut GamePrefs) {
    let picture = rfd::FileDialog::new()
        .set_title(T::GameCover.s())
        .add_filter(T::Images.s(), &["jpg", "jpeg", "png", "webp"])
        .pick_file();
    let Some(picture) = picture else { return };
    // Con otro nombre, para que se pueda volver a la original.
    let mut copy = Game { id: format!("{}-propia", game.id), ..game.clone() };
    if eklypse_games::import(&mut copy, &picture, &app.paths.covers()) {
        if let Some(path) = &copy.cover {
            app.shelf.forget(&Picture::Cover(path.clone()));
        }
        (prefs.cover, prefs.colors) = (copy.cover, copy.colors);
    } else {
        app.say(T::GameCoverFailed.s(), T::GameCoverFailedHint.s());
    }
}

/// Añade a mano un programa que no se ha reconocido.
fn add(app: &mut App) {
    let mut dialog = rfd::FileDialog::new().set_title(T::GamesAdd.s());
    if cfg!(windows) {
        dialog = dialog.add_filter(T::Programs.s(), &["exe"]);
    }
    let Some(exe) = dialog.pick_file() else { return };
    if let Some(known) =
        app.model.games.iter().find(|g| g.exe.as_ref().is_some_and(|e| same(e, &exe)))
    {
        app.games.chosen = Some(known.id.clone());
        return;
    }
    let name = exe.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let mut game = Game::new(Origin::Manual, &name, name.clone());
    let base = game.id.clone();
    let mut n = 2;
    while app.game(&game.id).is_some() {
        game.id = format!("{base}-{n}");
        n += 1;
    }
    game.exe = Some(exe);
    let mut settings = app.model.settings.clone();
    settings.manual.push(game.clone());
    app.games.chosen = Some(game.id.clone());
    app.model.games.push(game);
    app.put_settings(settings);
}

fn same(a: &PathBuf, b: &PathBuf) -> bool {
    a == b || a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}
