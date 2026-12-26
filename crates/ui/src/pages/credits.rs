//! Quién ha hecho esto y sobre qué hombros se apoya.

use egui::{Align2, Rect, ScrollArea, Ui, UiBuilder, pos2, vec2};
use eklypse_core::i18n::T;

use crate::app::App;
use crate::dial::Dial;
use crate::skin::{Skin, body, display, strong};
use crate::sys;
use crate::widgets::{self, Tone, button, text};

pub const SOURCE: &str = "https://github.com/Xarvx/Eklypse";

/// Nombre, para qué se usa y licencia.
const PIECES: &[(&str, T, &str)] = &[
    ("egui, eframe", T::UseWindow, "MIT / Apache 2.0"),
    ("winit", T::UseWindow, "Apache 2.0"),
    ("windows-rs", T::UseWindows, "MIT / Apache 2.0"),
    ("image", T::UseImages, "MIT / Apache 2.0"),
    ("rfd", T::UseDialogs, "MIT"),
    ("serde, serde_json", T::UseData, "MIT / Apache 2.0"),
    ("toml", T::UseData, "MIT / Apache 2.0"),
    ("chrono", T::UseDates, "MIT / Apache 2.0"),
    ("dirs", T::UseFolders, "MIT / Apache 2.0"),
    ("log, anyhow", T::UseErrors, "MIT / Apache 2.0"),
    ("winresource", T::UseIcon, "MIT"),
];

pub fn show(_: &mut App, ui: &mut Ui) {
    let skin = Skin::of(ui);
    let area = ui.max_rect();
    let center = pos2(area.left() + 150.0, area.top() + 190.0);
    let levels = eklypse_core::raster::MARK_RAYS.map(|r| (r * 255.0) as u8);
    let dial = Dial {
        center,
        sun: 88.0,
        cover: None,
        empty: false,
        levels: &levels,
        capacity: 30,
        head: 30,
        phase: 0.0,
        angle: 0.0,
        bloom: 1.0,
    };
    dial.paint(ui.painter(), &skin);

    let place = Rect::from_min_max(pos2(area.left() + 350.0, area.top()), area.max);
    let mut page = ui.new_child(UiBuilder::new().max_rect(place));
    ScrollArea::vertical().auto_shrink(false).show(&mut page, |ui| {
        ui.set_max_width(ui.available_width().min(572.0) - 12.0);
        ui.add_space(56.0);
        text(ui, "Eklypse", display(52.0), skin.text);
        text(ui, T::CreditsBy.s(), body(17.0), skin.text);
        let version = T::CreditsVersion.with(&[&env!("CARGO_PKG_VERSION")]);
        text(ui, &version, body(14.5), skin.dim);
        ui.add_space(14.0);
        ui.horizontal(|ui| {
            if button(ui, T::CreditsSource.s(), Tone::Plain).clicked() {
                sys::open(SOURCE.as_ref());
            }
            if button(ui, T::CreditsLicenses.s(), Tone::Quiet).clicked() {
                sys::open(format!("{SOURCE}/blob/main/CREDITS.md").as_ref());
            }
        });

        widgets::heading(ui, T::CreditsPieces.s());
        for (name, purpose, license) in PIECES {
            let (rect, _) =
                ui.allocate_exact_size(vec2(ui.available_width(), 26.0), egui::Sense::hover());
            let y = rect.center().y;
            let painter = ui.painter();
            let left = Align2::LEFT_CENTER;
            painter.text(pos2(rect.left(), y), left, name, strong(14.5), skin.text);
            painter.text(pos2(rect.left() + 170.0, y), left, purpose.s(), body(14.0), skin.dim);
            let right = Align2::RIGHT_CENTER;
            painter.text(pos2(rect.right(), y), right, license, body(13.0), skin.faint);
        }
        ui.add_space(14.0);
        text(ui, T::CreditsRest.s(), body(13.5), skin.dim);
        widgets::heading(ui, T::CreditsAssets.s());
        text(ui, T::CreditsFont.s(), body(14.0), skin.dim);
        text(ui, T::CreditsCovers.s(), body(14.0), skin.dim);
        ui.add_space(40.0);
    });
}
