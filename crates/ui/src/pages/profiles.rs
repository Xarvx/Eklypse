//! Perfiles locales: quién eres y cómo te gusta que se guarde.

use std::f32::consts::TAU;

use egui::{CursorIcon, Id, Rect, ScrollArea, Sense, Ui, UiBuilder, pos2, vec2};
use eklypse_core::Profile;
use eklypse_core::i18n::T;
use eklypse_core::profile::Emblem;
use eklypse_core::protocol::Request;
use eklypse_core::store::Store;

use crate::app::{App, Page};
use crate::shelf::Picture;
use crate::skin::{Skin, body, mix, strong};
use crate::widgets::{self, Tone, button, clipped, text};

#[derive(Default)]
pub struct State {
    /// El que se está mirando; sin valor, el que está en uso.
    chosen: Option<String>,
    /// Segunda pulsación pendiente para eliminar.
    sure: bool,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let skin = Skin::of(ui);
    let active = app.profile().id.clone();
    let id = app.profiles.chosen.clone().unwrap_or_else(|| active.clone());
    let current = app.model.profiles.iter().find(|p| p.id == id).unwrap_or(app.profile()).clone();

    let area = ui.max_rect();
    let list =
        Rect::from_min_max(area.min + vec2(0.0, 18.0), pos2(area.left() + 250.0, area.bottom()));
    let mut side = ui.new_child(UiBuilder::new().id_salt("lista").max_rect(list));
    side.spacing_mut().item_spacing.y = 4.0;
    for profile in app.model.profiles.clone() {
        let (rect, row) = side.allocate_exact_size(vec2(250.0, 58.0), Sense::click());
        let chosen = profile.id == current.id;
        let near = side.ctx().animate_bool_with_time(row.id, row.hovered() || chosen, skin.quick);
        side.painter().rect_filled(rect, 4, skin.raised.gamma_multiply(near));
        app.paint_emblem(&side, &profile, pos2(rect.left() + 32.0, rect.center().y), 19.0);
        let words = Rect::from_min_max(rect.min + vec2(62.0, 10.0), rect.max - vec2(8.0, 4.0));
        let mut words = side.new_child(UiBuilder::new().max_rect(words));
        words.spacing_mut().item_spacing.y = 0.0;
        clipped(&mut words, &profile.name, strong(15.0), skin.text);
        if profile.id == active {
            text(&mut words, T::ProfileInUse.s(), body(12.5), skin.accent);
        } else {
            let line = T::ProfileFacts.with(&[
                &eklypse_core::clip::duration(profile.capture.seconds as f32),
                &profile.capture.fps,
            ]);
            text(&mut words, &line, body(12.5), skin.dim);
        }
        if row.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            app.profiles.chosen = Some(profile.id.clone());
            app.profiles.sure = false;
        }
    }
    side.add_space(8.0);
    if button(&mut side, T::ProfileNew.s(), Tone::Plain).clicked() {
        create(app, &Profile { name: T::ProfileNewName.s().into(), ..Profile::default() });
    }

    let place = Rect::from_min_max(pos2(list.right() + 50.0, area.top() + 8.0), area.max);
    let mut page = ui.new_child(UiBuilder::new().id_salt("perfil").max_rect(place));
    ScrollArea::vertical().auto_shrink(false).show(&mut page, |ui| {
        ui.set_max_width(ui.available_width().min(632.0) - 12.0);
        let mut profile = current.clone();
        identity(app, ui, &mut profile, profile_is(&active, &current));
        if profile != current {
            app.put_profile(&ui.ctx().clone(), profile);
        }
    });
}

fn profile_is(active: &str, profile: &Profile) -> bool {
    active == profile.id
}

fn create(app: &mut App, model: &Profile) {
    let id = Store::free_id(&model.name, &app.model.profiles);
    let profile = Profile { id: id.clone(), ..model.clone() };
    app.model.profiles.push(profile.clone());
    app.send(Request::PutProfile(Box::new(profile)));
    app.profiles.chosen = Some(id);
}

fn identity(app: &mut App, ui: &mut Ui, profile: &mut Profile, active: bool) {
    let skin = Skin::of(ui);
    ui.horizontal_top(|ui| {
        let side = 220.0;
        let (rect, moon) = ui.allocate_exact_size(vec2(side, side), Sense::drag());
        app.paint_emblem(ui, profile, rect.center(), side * 0.46);
        if !profile.emblem.image {
            // La luna se mueve con la mano: el ángulo y lo que tapa, de una vez.
            if let Some(at) = moon.interact_pointer_pos() {
                let sun = side * 0.46 * if profile.emblem.rays > 0 { 0.72 } else { 1.0 };
                let away = at - rect.center();
                profile.emblem.phase = (away.length() / (sun * 2.04)).min(1.0);
                profile.emblem.angle = (away.angle() / TAU * 360.0).rem_euclid(360.0).round();
            }
            moon.on_hover_cursor(CursorIcon::Grab).on_hover_text(T::EmblemDrag.s());
        }
        ui.add_space(24.0);
        ui.vertical(|ui| {
            ui.add_space(30.0);
            let width = ui.available_width().min(330.0);
            let id = Id::unique(("nombre-perfil", &profile.id));
            let mut name = profile.name.clone();
            if widgets::field(ui, id, &mut name, width, T::ProfileName.s()).changed()
                && !name.trim().is_empty()
            {
                profile.name = name.chars().take(40).collect();
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if active {
                    if button(ui, T::ProfileTune.s(), Tone::Plain).clicked() {
                        app.go(&ui.ctx().clone(), Page::Settings);
                    }
                } else if button(ui, T::ProfileUse.s(), Tone::Plain).clicked() {
                    app.model.settings.active_profile.clone_from(&profile.id);
                    app.send(Request::ActivateProfile(profile.id.clone()));
                }
                if button(ui, T::ProfileDuplicate.s(), Tone::Quiet).clicked() {
                    let name = T::ProfileCopyName.with(&[&profile.name]);
                    let copy = Profile {
                        name,
                        emblem: Emblem { image: false, ..profile.emblem.clone() },
                        ..profile.clone()
                    };
                    create(app, &copy);
                }
            });
            if app.model.profiles.len() > 1 {
                let words = if app.profiles.sure { T::ProfileDeleteSure } else { T::ProfileDelete };
                let gone = button(ui, words.s(), Tone::Danger);
                if gone.clicked() {
                    if app.profiles.sure {
                        app.send(Request::DeleteProfile(profile.id.clone()));
                        app.model.profiles.retain(|p| p.id != profile.id);
                        app.profiles = State::default();
                    } else {
                        app.profiles.sure = true;
                    }
                } else if gone.clicked_elsewhere() {
                    app.profiles.sure = false;
                }
            }
        });
    });

    widgets::heading(ui, T::Emblem.s());
    widgets::row(ui, T::EmblemImage.s(), T::EmblemImageHint.s(), |ui| {
        if button(ui, T::EmblemPick.s(), Tone::Plain).clicked() {
            pick_image(app, profile);
        }
        if profile.emblem.image {
            widgets::toggle(ui, &mut profile.emblem.image);
        }
    });
    if profile.emblem.image {
        return;
    }
    widgets::row(ui, T::EmblemColor.s(), "", |ui| {
        widgets::swatch(ui, &mut profile.emblem.color);
        ui.spacing_mut().item_spacing.x = 5.0;
        for preset in eklypse_core::theme::PRESETS.iter().rev() {
            let (rect, dot) = ui.allocate_exact_size(vec2(20.0, 28.0), Sense::click());
            let near = ui.ctx().animate_bool_with_time(dot.id, dot.hovered(), skin.quick);
            let fill = mix(crate::skin::color(preset.accent), skin.text, near * 0.25);
            ui.painter().circle_filled(rect.center(), 8.0 + near, fill);
            if dot.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                profile.emblem.color = preset.accent;
            }
        }
    });
    widgets::row(ui, T::EmblemRays.s(), T::EmblemRaysHint.s(), |ui| {
        let mut rays = f32::from(profile.emblem.rays);
        let most = f32::from(Emblem::MAX_RAYS);
        if widgets::slider(ui, &mut rays, 0.0..=most, 1.0, |v| format!("{v:.0}")) {
            profile.emblem.rays = rays as u8;
        }
    });
    widgets::row(ui, T::EmblemMoon.s(), T::EmblemMoonHint.s(), |ui| {
        widgets::slider(ui, &mut profile.emblem.phase, 0.0..=1.0, 0.01, widgets::percent);
    });
}

/// Recorta la imagen al centro y la guarda pequeña, sin datos de la cámara.
fn pick_image(app: &mut App, profile: &mut Profile) {
    let picked = rfd::FileDialog::new()
        .set_title(T::EmblemPick.s())
        .add_filter(T::Images.s(), &["jpg", "jpeg", "png", "webp"])
        .pick_file();
    let Some(picked) = picked else { return };
    let target = Store::new(&app.paths.config).emblem_path(&profile.id);
    let saved = image::open(&picked).ok().and_then(|image| {
        let small = image.resize_to_fill(320, 320, image::imageops::FilterType::Lanczos3);
        std::fs::create_dir_all(target.parent()?).ok()?;
        small.to_rgba8().save(&target).ok()
    });
    if saved.is_some() {
        app.shelf.forget(&Picture::Cover(target));
        profile.emblem.image = true;
    } else {
        app.say(T::GameCoverFailed.s(), T::GameCoverFailedHint.s());
    }
}
