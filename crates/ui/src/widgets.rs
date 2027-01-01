//! Los controles de Eklypse. Rectos y discretos: el círculo es solo para lo que
//! está vivo.

use std::ops::RangeInclusive;

use egui::text::LayoutJob;
use egui::{
    Align, Color32, CursorIcon, FontId, Frame, Id, Key, Layout, Margin, Popup, PopupCloseBehavior,
    Rect, Response, ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextFormat, Ui, UiBuilder,
    Vec2, pos2, vec2,
};

use crate::icons::{self, Icon};
use crate::skin::{Skin, body, mix, strong};

pub const HEIGHT: f32 = 34.0;
const ROUND: u8 = 4;

pub fn text(ui: &mut Ui, words: &str, font: FontId, color: Color32) -> Response {
    let job = LayoutJob::single_section(words.into(), TextFormat::simple(font, color));
    ui.add(egui::Label::new(job).selectable(false))
}

/// Un renglón que se recorta con puntos suspensivos si no cabe.
pub fn clipped(ui: &mut Ui, words: &str, font: FontId, color: Color32) -> Response {
    let job = LayoutJob::single_section(words.into(), TextFormat::simple(font, color));
    ui.add(egui::Label::new(job).selectable(false).truncate())
}

fn hover(ui: &Ui, response: &Response) -> f32 {
    let on = response.hovered() || response.has_focus();
    ui.ctx().animate_bool_with_time(response.id.with("hover"), on, Skin::of(ui).quick)
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect) {
    if response.has_focus() {
        let stroke = Stroke::new(1.5, Skin::of(ui).accent);
        ui.painter().rect_stroke(rect.expand(2.5), ROUND + 2, stroke, StrokeKind::Outside);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// La acción de la pantalla: una como mucho.
    Main,
    Plain,
    /// Solo texto hasta que se pasa por encima.
    Quiet,
    Danger,
}

pub fn button(ui: &mut Ui, words: &str, tone: Tone) -> Response {
    button_with(ui, words, "", tone)
}

/// Botón con una nota a la derecha, normalmente su atajo.
pub fn button_with(ui: &mut Ui, words: &str, note: &str, tone: Tone) -> Response {
    press(ui, None, words, note, tone)
}

/// Botón con un icono delante, si lo hay.
pub fn button_icon(ui: &mut Ui, words: &str, icon: Option<Icon>, tone: Tone) -> Response {
    press(ui, icon, words, "", tone)
}

fn press(ui: &mut Ui, icon: Option<Icon>, words: &str, note: &str, tone: Tone) -> Response {
    let skin = Skin::of(ui);
    let main = tone == Tone::Main;
    let (size, pad) = if main { (16.0, 18.0) } else { (14.5, 12.0) };
    let painter = ui.painter().clone();
    let label = painter.layout_no_wrap(words.into(), strong(size), Color32::PLACEHOLDER);
    let note = painter.layout_no_wrap(note.into(), body(size - 2.0), Color32::PLACEHOLDER);
    let gap = if note.size().x > 0.0 { 12.0 } else { 0.0 };
    let height = if main { 44.0 } else { HEIGHT };
    let lead = if icon.is_some() { 21.0 } else { 0.0 };
    let size = vec2(lead + label.size().x + gap + note.size().x + pad * 2.0, height);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let near = if enabled { hover(ui, &response) } else { 0.0 };
    let (fill, ink) = match tone {
        Tone::Main => (mix(skin.accent, skin.corona, near * 0.35), skin.on_accent),
        Tone::Plain => (mix(skin.raised, skin.hover, near), skin.text),
        Tone::Quiet => (skin.hover.gamma_multiply(near), mix(skin.dim, skin.text, near)),
        Tone::Danger => (skin.danger.gamma_multiply(near * 0.22), skin.danger),
    };
    let fade = if enabled { 1.0 } else { 0.4 };
    let press = if response.is_pointer_button_down_on() { 1.0 } else { 0.0 };
    painter.rect_filled(rect.shrink(press), ROUND, fill.gamma_multiply(fade));
    let ink = ink.gamma_multiply(fade);
    if let Some(icon) = icon {
        let at = pos2(rect.left() + pad + 7.0, rect.center().y);
        icons::paint(&painter, Rect::from_center_size(at, Vec2::splat(15.0)), icon, ink);
    }
    let left = pos2(rect.left() + pad + lead, rect.center().y - label.size().y / 2.0);
    let right = pos2(rect.right() - pad - note.size().x, rect.center().y - note.size().y / 2.0);
    painter.galley(left, label, ink);
    painter.galley(right, note, ink.gamma_multiply(0.72));
    focus_ring(ui, &response, rect);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

pub fn icon_button(ui: &mut Ui, icon: Icon, tip: &str) -> Response {
    let color = Skin::of(ui).dim;
    icon_button_tinted(ui, icon, tip, color)
}

pub fn icon_button_tinted(ui: &mut Ui, icon: Icon, tip: &str, color: Color32) -> Response {
    let skin = Skin::of(ui);
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(HEIGHT), Sense::click());
    let near = hover(ui, &response);
    ui.painter().rect_filled(rect, ROUND, skin.hover.gamma_multiply(near));
    let ink = mix(color, skin.text, near);
    let ink = if ui.is_enabled() { ink } else { ink.gamma_multiply(0.4) };
    icons::paint(ui.painter(), rect.shrink(8.5), icon, ink);
    focus_ring(ui, &response, rect);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    if tip.is_empty() { response } else { response.on_hover_text(tip) }
}

/// Palabra que se puede elegir: navegación y filtros. La elegida lleva debajo un
/// trazo corto.
pub fn word(ui: &mut Ui, words: &str, chosen: bool, size: f32) -> Response {
    let skin = Skin::of(ui);
    let galley = ui.painter().layout_no_wrap(words.into(), strong(size), Color32::PLACEHOLDER);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(16.0, 14.0), Sense::click());
    let near = hover(ui, &response);
    let on = ui.ctx().animate_bool_with_time(response.id.with("on"), chosen, skin.quick);
    let ink = mix(mix(skin.dim, skin.text, near), skin.text, on);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley.clone(), ink);
    if on > 0.0 {
        let half = galley.size().x / 2.0 * on;
        let y = rect.bottom() - 3.0;
        let x = rect.center().x;
        ui.painter().hline(x - half..=x + half, y, Stroke::new(2.0, skin.accent));
    }
    focus_ring(ui, &response, rect);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Interruptor. Encendido es el sol a la vista; apagado, la luna lo tapa.
pub fn toggle(ui: &mut Ui, on: &mut bool) -> Response {
    let skin = Skin::of(ui);
    let (rect, mut response) = ui.allocate_exact_size(vec2(42.0, 24.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time(response.id.with("on"), *on, skin.quick);
    let fade = if ui.is_enabled() { 1.0 } else { 0.4 };
    let track = mix(skin.line, skin.accent, t).gamma_multiply(fade);
    ui.painter().rect_filled(rect, 12, track);
    let x = egui::lerp(rect.left() + 12.0..=rect.right() - 12.0, t);
    let knob = mix(skin.dim, skin.on_accent, t).gamma_multiply(fade);
    ui.painter().circle_filled(pos2(x, rect.center().y), 7.5, knob);
    focus_ring(ui, &response, rect);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Algo que se oye o no. Como el interruptor: el sol a la vista, o detrás de la
/// luna. Con una explicación para cuando está encendido y otra para apagado.
/// Devuelve si ha cambiado.
pub fn sun(ui: &mut Ui, words: &str, on: &mut bool, tips: [&str; 2]) -> bool {
    let clicked = lit(ui, words, *on).on_hover_text(tips[usize::from(!*on)]).clicked();
    *on ^= clicked;
    clicked
}

/// Un nombre con su sol, que luce o está tapado.
pub fn lit(ui: &mut Ui, words: &str, on: bool) -> Response {
    let skin = Skin::of(ui);
    let galley = ui.painter().layout_no_wrap(words.into(), body(14.5), Color32::PLACEHOLDER);
    let size = vec2(galley.size().x + 35.0, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let near = hover(ui, &response);
    let t = ui.ctx().animate_bool_with_time(response.id.with("on"), on, skin.quick * 1.6);
    let ground = mix(skin.ground, skin.hover, near);
    let painter = ui.painter();
    painter.rect_filled(rect, ROUND, ground);
    let center = pos2(rect.left() + 15.0, rect.center().y);
    painter.circle_filled(center, 5.2, mix(skin.faint, skin.accent, t));
    if t < 1.0 {
        // Se aparta hacia fuera, sin pasar por encima del nombre.
        let away = egui::lerp(2.7..=11.0, t);
        painter.circle_filled(center - vec2(0.8, 0.6) * away, 5.0, ground);
    }
    let ink = mix(mix(skin.dim, skin.text, near), skin.text, t);
    let at = pos2(rect.left() + 26.0, rect.center().y - galley.size().y / 2.0);
    painter.galley(at, galley, ink);
    focus_ring(ui, &response, rect);
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Nivel de un sonido, con una marca donde empieza a oírse bien. De 0 a 1.
pub fn meter(ui: &mut Ui, level: f32, good: f32) {
    let skin = Skin::of(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(180.0, HEIGHT - 4.0), Sense::hover());
    let y = rect.center().y;
    let at = |t: f32| egui::lerp(rect.x_range(), t.clamp(0.0, 1.0));
    let painter = ui.painter();
    painter.hline(rect.x_range(), y, Stroke::new(4.0, skin.line));
    let ink = mix(skin.dim, skin.accent, (level / good).clamp(0.0, 1.0).powi(3));
    painter.hline(rect.left()..=at(level), y, Stroke::new(4.0, ink));
    painter.vline(at(good), y - 7.0..=y + 7.0, Stroke::new(1.5, skin.dim));
}

/// Opciones cortas en fila, para cuando se ven todas de un vistazo.
pub fn choice<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let skin = Skin::of(ui);
    let mut changed = false;
    let pad = 11.0;
    let galleys: Vec<_> = options
        .iter()
        .map(|(_, w)| ui.painter().layout_no_wrap((*w).into(), body(14.0), Color32::PLACEHOLDER))
        .collect();
    let width: f32 = galleys.iter().map(|g| g.size().x + pad * 2.0).sum();
    let (rect, _) = ui.allocate_exact_size(vec2(width, HEIGHT - 2.0), Sense::hover());
    let id = ui.next_auto_id();
    ui.skip_ahead_auto_ids(1);
    ui.painter().rect_filled(rect, ROUND, skin.raised);
    let mut x = rect.left();
    for (i, ((option, _), galley)) in options.iter().zip(galleys).enumerate() {
        let cell = Rect::from_min_size(
            pos2(x, rect.top()),
            vec2(galley.size().x + pad * 2.0, rect.height()),
        );
        x = cell.right();
        let response = ui.interact(cell, id.with(i), Sense::click());
        if response.clicked() && *value != *option {
            *value = *option;
            changed = true;
        }
        let near = hover(ui, &response);
        let on = ui.ctx().animate_bool_with_time(id.with((i, "on")), *value == *option, skin.quick);
        ui.painter().rect_filled(cell, ROUND, skin.accent.gamma_multiply(on));
        let ink = mix(mix(skin.dim, skin.text, near), skin.on_accent, on);
        ui.painter().galley(cell.center() - galley.size() / 2.0, galley, ink);
        focus_ring(ui, &response, cell.shrink(3.0));
        response.on_hover_cursor(CursorIcon::PointingHand);
    }
    changed
}

/// Una línea con una marca: el valor se lee a la derecha. Devuelve si cambió.
pub fn slider(
    ui: &mut Ui,
    value: &mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    show: impl Fn(f32) -> String,
) -> bool {
    let skin = Skin::of(ui);
    let before = *value;
    let (low, high) = (*range.start(), *range.end());
    let (rect, response) =
        ui.allocate_exact_size(vec2(250.0, HEIGHT - 4.0), Sense::click_and_drag());
    let line = Rect::from_min_max(rect.min, pos2(rect.right() - 66.0, rect.bottom()));
    if let Some(at) = response.interact_pointer_pos() {
        let t = ((at.x - line.left()) / line.width()).clamp(0.0, 1.0);
        *value = low + (high - low) * t;
    }
    if response.has_focus() {
        let moved = ui.input(|i| {
            i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32
        });
        *value += moved * step;
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter { horizontal_arrows: true, ..Default::default() },
            );
        });
    }
    *value = (((*value - low) / step).round() * step + low).clamp(low, high);
    let near = hover(ui, &response);
    let t = (*value - low) / (high - low);
    let (x, y) = (line.left() + line.width() * t, line.center().y);
    let painter = ui.painter();
    painter.hline(line.x_range(), y, Stroke::new(2.0, skin.line));
    painter.hline(line.left()..=x, y, Stroke::new(2.0, skin.accent));
    let knob = Rect::from_center_size(pos2(x, y), vec2(4.0 + near, 16.0 + near * 2.0));
    painter.rect_filled(knob, 1.5, skin.text);
    let galley = painter.layout_no_wrap(show(*value), body(14.0), skin.text);
    let at = pos2(rect.right() - galley.size().x, y - galley.size().y / 2.0);
    painter.galley(at, galley, skin.text);
    focus_ring(ui, &response, rect);
    response.on_hover_cursor(CursorIcon::ResizeHorizontal);
    *value != before
}

/// Lista desplegable. Devuelve lo elegido solo cuando cambia.
pub fn pick<T: PartialEq + Clone>(
    ui: &mut Ui,
    shown: &str,
    current: &T,
    options: &[(T, String)],
) -> Option<T> {
    pick_in(ui, 250.0, shown, current, options)
}

/// Como [`pick`], con otra anchura.
pub fn pick_in<T: PartialEq + Clone>(
    ui: &mut Ui,
    width: f32,
    shown: &str,
    current: &T,
    options: &[(T, String)],
) -> Option<T> {
    let skin = Skin::of(ui);
    let width = width.min(ui.available_width());
    let (rect, response) = ui.allocate_exact_size(vec2(width, HEIGHT), Sense::click());
    let near = hover(ui, &response);
    ui.painter().rect_filled(rect, ROUND, mix(skin.raised, skin.hover, near));
    let inner = rect.shrink2(vec2(11.0, 0.0));
    let mut job =
        LayoutJob::single_section(shown.into(), TextFormat::simple(body(14.0), skin.text));
    job.wrap = egui::text::TextWrapping::truncate_at_width(inner.width() - 20.0);
    let galley = ui.painter().layout_job(job);
    let at = pos2(inner.left(), rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, skin.text);
    let arrow =
        Rect::from_center_size(pos2(inner.right() - 6.0, rect.center().y), Vec2::splat(13.0));
    icons::paint(ui.painter(), arrow, Icon::Down, skin.dim);
    focus_ring(ui, &response, rect);
    let response = response.on_hover_cursor(CursorIcon::PointingHand);

    let mut chosen = None;
    Popup::menu(&response).width(width.max(190.0)).gap(4.0).frame(menu_frame(&skin)).show(|ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        ScrollArea::vertical().max_height(280.0).show(ui, |ui| {
            for (value, label) in options {
                if entry(ui, label, value == current).clicked() {
                    if value != current {
                        chosen = Some(value.clone());
                    }
                    ui.close();
                }
            }
        });
    });
    chosen
}

/// Una línea por la que se pasa de un momento a otro. Devuelve a dónde se lleva, de 0 a 1,
/// mientras se tiene cogida.
pub fn scrubber(ui: &mut Ui, id: Id, rect: Rect, place: f32, ink: [Color32; 3]) -> Option<f32> {
    let [unlit, lit, knob] = ink;
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let held = response.is_pointer_button_down_on();
    let near = ui.ctx().animate_bool_with_time(
        id.with("cerca"),
        held || response.hovered(),
        Skin::of(ui).quick,
    );
    let moved = held
        .then(|| response.interact_pointer_pos())
        .flatten()
        .map(|p| ((p.x - rect.left()) / rect.width()).clamp(0.0, 1.0));
    let place = moved.unwrap_or(place).clamp(0.0, 1.0);
    let (x, y) = (egui::lerp(rect.x_range(), place), rect.center().y);
    let painter = ui.painter();
    let thick = 3.0 + near;
    painter.hline(rect.x_range(), y, Stroke::new(thick, unlit));
    painter.hline(rect.left()..=x, y, Stroke::new(thick, lit));
    painter.circle_filled(pos2(x, y), 6.0 + near * 1.5, knob);
    response.on_hover_cursor(CursorIcon::PointingHand);
    moved
}

pub fn menu_frame(skin: &Skin) -> Frame {
    Frame::new()
        .fill(skin.raised)
        .stroke(Stroke::new(1.0, skin.line))
        .corner_radius(6)
        .inner_margin(Margin::same(5))
        .shadow(egui::Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(70),
        })
}

/// Renglón de un menú.
pub fn entry(ui: &mut Ui, words: &str, chosen: bool) -> Response {
    let skin = Skin::of(ui);
    let size = vec2(ui.available_width(), 30.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let near = hover(ui, &response);
    ui.painter().rect_filled(rect, ROUND, skin.hover.gamma_multiply(near));
    let mut job =
        LayoutJob::single_section(words.into(), TextFormat::simple(body(14.0), skin.text));
    job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 36.0);
    let galley = ui.painter().layout_job(job);
    let at = pos2(rect.left() + 9.0, rect.center().y - galley.size().y / 2.0);
    ui.painter().galley(at, galley, skin.text);
    if chosen {
        let mark =
            Rect::from_center_size(pos2(rect.right() - 15.0, rect.center().y), Vec2::splat(13.0));
        icons::paint(ui.painter(), mark, Icon::Check, skin.accent);
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// Caja de texto de un renglón.
pub fn field(ui: &mut Ui, id: Id, value: &mut String, width: f32, hint: &str) -> Response {
    let skin = Skin::of(ui);
    let focused = ui.memory(|m| m.has_focus(id));
    let line = if focused { skin.accent } else { skin.raised };
    let frame = Frame::new()
        .fill(skin.raised)
        .stroke(Stroke::new(1.0, line))
        .corner_radius(ROUND)
        .inner_margin(Margin::symmetric(10, 7));
    let edit = TextEdit::singleline(value)
        .id(id)
        .font(body(14.5))
        .hint_text(egui::RichText::new(hint).color(skin.faint))
        .desired_width(width - 20.0)
        .frame(frame);
    ui.add(edit)
}

/// Fila de ajuste: qué es a la izquierda, el control a la derecha.
pub fn row<R>(ui: &mut Ui, title: &str, detail: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    let skin = Skin::of(ui);
    let width = ui.available_width();
    let top = ui.cursor().min;
    let side = 300.0_f32.min(width * 0.5);
    let above = if detail.is_empty() { 16.0 } else { 11.0 };
    let left = Rect::from_min_size(top + vec2(0.0, above), vec2(width - side - 24.0, 0.0));
    let mut words = ui.new_child(
        UiBuilder::new().max_rect(Rect::from_min_size(left.min, vec2(left.width(), f32::INFINITY))),
    );
    words.spacing_mut().item_spacing.y = 2.0;
    text(&mut words, title, body(15.0), skin.text);
    if !detail.is_empty() {
        text(&mut words, detail, body(13.0), skin.dim);
    }
    let height = (words.min_rect().height() + above * 2.0).max(54.0);
    let rect = Rect::from_min_size(top, vec2(width, height));
    let place = Rect::from_min_max(pos2(rect.right() - side, rect.top()), rect.max);
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt(title)
            .max_rect(place)
            .layout(Layout::right_to_left(Align::Center)),
    );
    let out = control(&mut child);
    ui.allocate_rect(rect, Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0, skin.line.gamma_multiply(0.55)),
    );
    out
}

pub fn heading(ui: &mut Ui, words: &str) {
    let color = Skin::of(ui).text;
    ui.add_space(22.0);
    text(ui, words, strong(17.0), color);
    ui.add_space(4.0);
}

/// Muestra de color que abre un selector con su código.
pub fn swatch(ui: &mut Ui, value: &mut eklypse_core::Rgb) -> bool {
    let skin = Skin::of(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(56.0, HEIGHT - 6.0), Sense::click());
    ui.painter().rect_filled(rect, ROUND, crate::skin::color(*value));
    ui.painter().rect_stroke(rect, ROUND, Stroke::new(1.0, skin.line), StrokeKind::Inside);
    focus_ring(ui, &response, rect);
    let id = response.id;
    let response = response.on_hover_cursor(CursorIcon::PointingHand);
    let mut changed = false;
    Popup::menu(&response)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(menu_frame(&skin).inner_margin(Margin::same(12)))
        .show(|ui| {
            let mut color = crate::skin::color(*value);
            ui.spacing_mut().slider_width = 200.0;
            if egui::color_picker::color_picker_color32(
                ui,
                &mut color,
                egui::color_picker::Alpha::Opaque,
            ) {
                *value = eklypse_core::Rgb(color.r(), color.g(), color.b());
                changed = true;
            }
            let hex = id.with("hex");
            let mut typed = ui
                .data(|d| d.get_temp::<String>(hex))
                .filter(|_| ui.memory(|m| m.has_focus(hex)))
                .unwrap_or_else(|| value.to_string());
            if field(ui, hex, &mut typed, 200.0, "#RRGGBB").changed()
                && let Some(parsed) = eklypse_core::Rgb::from_hex(&typed)
            {
                *value = parsed;
                changed = true;
            }
            ui.data_mut(|d| d.insert_temp(hex, typed));
        });
    changed
}

/// Porcentaje sin decimales.
pub fn percent(value: f32) -> String {
    format!("{:.0} %", value * 100.0)
}
