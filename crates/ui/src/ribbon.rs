//! Lo que Eklypse cuenta sin que se le pregunte: una versión nueva, un consejo y las
//! novedades. Los dos primeros van en una franja que aparta el contenido en lugar de
//! taparlo, y se quitan con un clic.

use egui::{
    Align, Align2, Area, Color32, Context, Id, Key, Layout, Order, Rect, Sense, Stroke, Ui,
    UiBuilder, pos2, vec2,
};
use eklypse_core::clip::size;
use eklypse_core::i18n::{Lang, T};
use eklypse_core::news::{NEWS, Tip, VERSION};
use eklypse_core::paths::Paths;
use eklypse_core::profile::MotionKind;

use crate::app::{App, Page};
use crate::pages::settings::Tab;
use crate::skin::{Skin, body, display, strong};
use crate::update::{Release, Stage};
use crate::widgets::{self, Tone, button, clipped};

const TALL: f32 = 62.0;

enum Said {
    Found(Release),
    Getting(f32),
    Wait,
    Failed(Release),
    Tip(Tip),
}

/// Pinta la franja, si hay algo que contar, y devuelve lo que ocupa.
pub fn show(app: &mut App, ui: &mut Ui, top: Rect) -> f32 {
    let ctx = ui.ctx().clone();
    let now = what(app);
    let lasts = app.air.seconds(MotionKind::Interface, 0.2);
    let t = ctx.animate_bool_with_time(Id::unique("franja"), now.is_some(), lasts);
    let Some((title, detail, said)) = now else { return TALL * t };
    let skin = Skin::of(ui);
    let place = Rect::from_min_size(
        pos2(top.left() + 44.0, top.top() + 2.0 - TALL * (1.0 - t)),
        vec2(top.width() - 88.0, TALL - 6.0),
    );
    let mut ui = ui.new_child(UiBuilder::new().id_salt("franja").max_rect(place));
    ui.set_clip_rect(Rect::from_min_size(top.min, vec2(top.width(), TALL)));
    ui.set_opacity(t);
    ui.painter().rect_filled(place, 6, skin.raised);
    let orb = pos2(place.left() + 24.0, place.center().y);
    ui.painter().circle_filled(orb, 7.0, skin.accent);
    if matches!(said, Said::Tip(_)) {
        // La luna empieza a taparlo: no es una noticia, solo un apunte.
        ui.painter().circle_filled(orb + vec2(3.2, -2.4), 5.6, skin.raised);
    }

    let builder = UiBuilder::new()
        .max_rect(place.shrink2(vec2(12.0, 0.0)))
        .layout(Layout::right_to_left(Align::Center));
    let mut side = ui.new_child(builder);
    side.spacing_mut().item_spacing.x = 4.0;
    match &said {
        Said::Found(release) | Said::Failed(release) => {
            if button(&mut side, T::UpdateGet.s(), Tone::Plain).clicked() {
                if app.model.status.buffer.recording.is_some() {
                    app.updater.stage = Stage::Failed(release.clone(), T::UpdateBusy);
                } else {
                    let target = app.paths.update();
                    app.updater.get(&ctx, release.clone(), target);
                }
            }
            if button(&mut side, T::UpdateLater.s(), Tone::Quiet).clicked() {
                app.updater.later = true;
            }
        }
        Said::Getting(done) => {
            widgets::text(&mut side, &widgets::percent(*done), strong(17.0), skin.text);
            let bar = Rect::from_min_max(
                pos2(place.left() + 46.0, place.bottom() - 14.0),
                pos2(side.min_rect().left() - 18.0, place.bottom() - 14.0),
            );
            let end = egui::lerp(bar.x_range(), *done);
            ui.painter().hline(bar.x_range(), bar.top(), Stroke::new(4.0, skin.line));
            ui.painter().hline(bar.left()..=end, bar.top(), Stroke::new(4.0, skin.accent));
        }
        Said::Wait => {}
        Said::Tip(tip) => {
            if button(&mut side, T::TipsOff.s(), Tone::Quiet).clicked() {
                app.tip = None;
                let mut settings = app.model.settings.clone();
                settings.tips = false;
                app.put_settings(settings);
            }
            let read = button(&mut side, T::NewsClose.s(), Tone::Quiet).clicked();
            let (.., action) = tip.words();
            let go = button(&mut side, action.s(), Tone::Plain).clicked();
            if read || go {
                app.tip = None;
                let mut settings = app.model.settings.clone();
                settings.tips_seen.push(tip.id().into());
                app.put_settings(settings);
            }
            if go {
                follow(app, &ctx, *tip);
            }
        }
    }
    let right = side.min_rect().left() - 16.0;
    let inner = Rect::from_min_max(
        pos2(place.left() + 46.0, place.top() + 9.0),
        pos2(right, place.bottom()),
    );
    let mut words = ui.new_child(UiBuilder::new().id_salt("texto").max_rect(inner));
    words.spacing_mut().item_spacing.y = 1.0;
    clipped(&mut words, &title, strong(14.5), skin.text);
    if !detail.is_empty() {
        clipped(&mut words, &detail, body(13.5), skin.dim).on_hover_text(&detail);
    }
    TALL * t
}

fn what(app: &App) -> Option<(String, String, Said)> {
    let lang = Lang::current();
    let updater = &app.updater;
    let said = match &updater.stage {
        Stage::Found(release) if !updater.later => Some((
            T::UpdateFound.with(&[&release.version]),
            T::UpdateFoundHint.with(&[&size(release.bytes, lang)]),
            Said::Found(release.clone()),
        )),
        Stage::Failed(release, why) if !updater.later => {
            Some((T::UpdateFailed.s().into(), why.s().into(), Said::Failed(release.clone())))
        }
        Stage::Getting(release, done) => {
            Some((T::UpdateGetting.with(&[&release.version]), String::new(), Said::Getting(*done)))
        }
        Stage::Checking => Some((T::UpdateChecking.s().into(), String::new(), Said::Wait)),
        Stage::Placing => Some((T::UpdatePlacing.s().into(), String::new(), Said::Wait)),
        _ => None,
    };
    said.or_else(|| {
        let tip = app.tip.filter(|_| !app.news)?;
        let (title, text, _) = tip.words();
        let text = match tip {
            Tip::Folder => text.with(&[&folder(app).display()]),
            Tip::Shots => text.with(&[&app.profile().hotkeys.shot?]),
            _ => text.s().into(),
        };
        Some((title.s().into(), text, Said::Tip(tip)))
    })
}

fn folder(app: &App) -> std::path::PathBuf {
    app.profile().storage.folder.clone().unwrap_or_else(Paths::default_clips)
}

/// Lleva a donde se hace lo que cuenta el consejo.
fn follow(app: &mut App, ctx: &Context, tip: Tip) {
    let (page, tab) = match tip {
        Tip::Folder => {
            app.add_folder();
            (Page::Clips, None)
        }
        Tip::Folders | Tip::Viewer => (Page::Clips, None),
        Tip::Sound => (Page::Settings, Some(Tab::Sound)),
        Tip::Shots => (Page::Settings, Some(Tab::Keys)),
        Tip::Colors => (Page::Settings, Some(Tab::Look)),
        Tip::Desktop => (Page::Home, None),
    };
    if let Some(tab) = tab {
        app.settings.tab = tab;
    }
    app.go(ctx, page);
}

/// Lo que trae la versión recién puesta.
pub fn news(app: &mut App, ui: &mut Ui, full: Rect) {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let lasts = app.air.seconds(MotionKind::Interface, 0.25);
    let t = ctx.animate_bool_with_time(Id::unique("novedades-entrada"), true, lasts);
    let card = vec2(580.0, 132.0 + NEWS.len() as f32 * 34.0 + 62.0);
    let card = Rect::from_center_size(full.center() + vec2(0.0, 10.0 + 10.0 * (1.0 - t)), card);
    let mut close = ctx.input(|i| i.key_pressed(Key::Escape));
    Area::new(Id::unique("novedades")).fixed_pos(full.min).order(Order::Foreground).show(
        &ctx,
        |ui| {
            ui.set_opacity(t);
            let behind = ui.allocate_rect(full, Sense::click());
            ui.painter().rect_filled(full, 0, Color32::from_black_alpha(150));
            ui.painter().rect_filled(card, 8, skin.raised);
            // El eclipse asoma por la esquina.
            let painter = ui.painter_at(card);
            let sun = card.right_top() + vec2(-58.0, 52.0);
            painter.circle_filled(sun, 30.0, skin.accent);
            painter.circle_filled(sun + vec2(-5.0, 4.0), 26.0, skin.raised);
            let left = card.left() + 34.0;
            let title = T::NewsTitle.with(&[&VERSION]);
            let at = pos2(left, card.top() + 54.0);
            ui.painter().text(at, Align2::LEFT_CENTER, title, display(27.0), skin.text);
            let mut list =
                ui.new_child(UiBuilder::new().id_salt("lista").max_rect(Rect::from_min_max(
                    pos2(left, card.top() + 100.0),
                    pos2(card.right() - 30.0, card.bottom()),
                )));
            list.spacing_mut().item_spacing.y = 0.0;
            for item in NEWS {
                let (row, _) =
                    list.allocate_exact_size(vec2(list.available_width(), 34.0), Sense::hover());
                let dot = pos2(row.left() + 4.0, row.center().y);
                list.painter().circle_filled(dot, 3.5, skin.accent);
                let words = Rect::from_min_max(row.min + vec2(20.0, 7.0), row.max);
                let mut line = list.new_child(UiBuilder::new().max_rect(words));
                clipped(&mut line, item.s(), body(14.5), skin.text);
            }
            let foot = Rect::from_min_max(
                pos2(left, card.bottom() - 74.0),
                pos2(card.right() - 30.0, card.bottom() - 26.0),
            );
            let builder =
                UiBuilder::new().max_rect(foot).layout(Layout::right_to_left(Align::Center));
            let button = button(&mut ui.new_child(builder), T::NewsClose.s(), Tone::Main);
            let outside = behind.clicked()
                && behind.interact_pointer_pos().is_some_and(|p| !card.contains(p));
            close |= button.clicked() || outside;
        },
    );
    if close {
        app.news = false;
        if app.model.settings.news {
            let mut settings = app.model.settings.clone();
            settings.news = false;
            app.put_settings(settings);
            // Recién actualizado es cuando más falta hace el primero.
            app.tip = Tip::next(&app.model.settings);
        }
    }
}
