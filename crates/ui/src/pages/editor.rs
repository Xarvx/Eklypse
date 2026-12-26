//! Ver un clip y quedarse con el trozo bueno.
//!
//! Recortar no vuelve a comprimir: se copian los datos tal cual, así que es
//! instantáneo y no pierde calidad. A cambio, el inicio se ajusta al medio
//! segundo más cercano, que es donde hay una imagen completa.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use egui::{
    Color32, Context, CursorIcon, Id, Key, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui,
    UiBuilder, Vec2, pos2, vec2,
};
use eklypse_core::clip::{decimal, duration, free_path, size, when};
use eklypse_core::i18n::{Lang, T};
use eklypse_mp4::Movie;

use crate::app::App;
use crate::icons::{self, Icon};
use crate::pages::clips;
use crate::player::Player;
use crate::shelf::{Clip, Picture};
use crate::skin::{Skin, body, mix, strong};
use crate::widgets::{self, Tone, button, icon_button, icon_button_tinted, text};
use crate::{strip, sys};

/// Lo más corto que se puede dejar.
const SHORTEST: f32 = 0.5;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Grip {
    From,
    To,
    Head,
}

pub struct Editor {
    pub clip: Clip,
    name: String,
    /// Instantes en los que puede empezar un recorte.
    keys: Vec<f32>,
    from: f32,
    to: f32,
    head: f32,
    player: Option<Player>,
    /// No se puede reproducir aquí.
    mute: bool,
    screen: Option<TextureHandle>,
    grip: Option<Grip>,
    cutting: Option<Receiver<io::Result<PathBuf>>>,
}

impl Editor {
    pub fn open(ctx: &Context, clip: Clip) -> Self {
        let keys = File::open(&clip.path)
            .and_then(|f| Movie::read(&mut BufReader::new(f)))
            .map(|m| m.keys().iter().map(|k| *k as f32).collect())
            .unwrap_or_default();
        let player = clip.path.is_file().then(|| Player::open(&clip.path, ctx));
        let mute = matches!(player, Some(Err(_)));
        if let Some(Err(e)) = &player {
            log::warn!("no se pudo abrir el reproductor: {e}");
        }
        Self {
            name: clip.name(),
            keys,
            from: 0.0,
            to: clip.seconds,
            head: 0.0,
            player: player.and_then(Result::ok),
            mute,
            screen: None,
            grip: None,
            cutting: None,
            clip,
        }
    }

    /// Uno a medio recortar y sin archivo detrás, para la demostración.
    pub fn staged(ctx: &Context, clip: Clip) -> Self {
        let (from, to, head) = (clip.seconds * 0.24, clip.seconds * 0.63, clip.seconds * 0.41);
        Self { from, to, head, ..Self::open(ctx, clip) }
    }

    fn trimmed(&self) -> bool {
        self.from > 0.02 || self.to < self.clip.seconds - 0.02
    }

    fn seek(&mut self, time: f32) {
        self.head = time.clamp(0.0, self.clip.seconds);
        if let Some(player) = &self.player {
            player.seek(self.head);
        }
    }

    fn play(&mut self) {
        let Some(player) = &self.player else { return };
        if player.playing() {
            player.pause();
            return;
        }
        // Desde el principio del tramo si ya se había llegado al final.
        if self.head >= self.to - 0.05 || self.head < self.from - 0.05 {
            self.seek(self.from);
        }
        if let Some(player) = &self.player {
            player.play();
        }
    }

    /// Fotograma clave más cercano que deje sitio para algo de clip.
    fn snap(&self, time: f32) -> f32 {
        self.keys
            .iter()
            .copied()
            .filter(|k| *k <= self.to - SHORTEST)
            .min_by(|a, b| (a - time).abs().total_cmp(&(b - time).abs()))
            .unwrap_or(0.0)
    }

    fn move_grip(&mut self, grip: Grip, time: f32) {
        match grip {
            Grip::From => {
                self.from = self.snap(time);
                self.seek(self.from);
            }
            Grip::To => {
                self.to = time.clamp(self.from + SHORTEST, self.clip.seconds);
                self.seek(self.to);
            }
            Grip::Head => self.seek(time),
        }
    }

    fn cut(&mut self, ctx: &Context) {
        let (input, from, to) = (self.clip.path.clone(), self.from, self.to);
        let folder = input.parent().map(PathBuf::from).unwrap_or_default();
        let stem = format!("{} {}", self.clip.name(), T::EditorSuffix.s());
        let output = free_path(&folder, &stem, "mp4");
        let (done, result) = channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let cut = eklypse_mp4::trim(&input, &output, f64::from(from), f64::from(to));
            let _ = done.send(cut.map(|_| output));
            ctx.request_repaint();
        });
        self.cutting = Some(result);
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let Some(mut editor) = app.editor.take() else { return };
    let ctx = ui.ctx().clone();
    let mut keep = true;

    if let Some(result) = editor.cutting.as_ref().and_then(|c| c.try_recv().ok()) {
        editor.cutting = None;
        match result {
            Ok(path) => {
                app.shelf.rescan();
                if let Ok(clip) = Clip::read(&path) {
                    editor = Editor::open(&ctx, clip);
                    app.tell(T::EditorSaved.s(), T::EditorSavedHint.s());
                }
            }
            Err(e) => {
                let (what, fix) = eklypse_core::protocol::Problem::DiskFull.explain();
                if e.kind() == io::ErrorKind::StorageFull {
                    app.say(what, fix);
                } else {
                    app.say(T::EditorFailed.s(), e.to_string());
                }
            }
        }
    }

    let typing = ctx.text_edit_focused();
    if !typing {
        keys(&mut editor, &ctx);
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            keep = false;
        }
    }
    if let Some(player) = &editor.player
        && player.playing()
    {
        editor.head = player.time();
        if editor.head >= editor.to {
            player.pause();
            editor.head = editor.to;
        }
        ctx.request_repaint();
    }

    let area = ui.max_rect();
    keep &= header(app, ui, &mut editor);
    let foot = 150.0;
    let stage = Rect::from_min_max(
        pos2(area.left(), area.top() + 58.0),
        pos2(area.right(), area.bottom() - foot),
    );
    screen(app, ui, &mut editor, stage);
    let track =
        Rect::from_min_size(pos2(area.left(), stage.bottom() + 18.0), vec2(area.width(), 58.0));
    timeline(ui, &mut editor, track);
    let builder = UiBuilder::new()
        .id_salt("mandos")
        .max_rect(Rect::from_min_max(pos2(area.left(), track.bottom() + 12.0), area.max));
    controls(&mut ui.new_child(builder), &mut editor);
    if keep {
        app.editor = Some(editor);
    } else {
        ctx.request_repaint();
    }
}

fn keys(editor: &mut Editor, ctx: &Context) {
    let (space, from, to, steps) = ctx.input(|i| {
        let steps = i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32;
        let fine = if i.modifiers.shift { 0.1 } else { 1.0 };
        (i.key_pressed(Key::Space), i.key_pressed(Key::I), i.key_pressed(Key::O), steps * fine)
    });
    if space {
        editor.play();
    }
    if from {
        editor.from = editor.snap(editor.head);
    }
    if to {
        editor.to = editor.head.clamp(editor.from + SHORTEST, editor.clip.seconds);
    }
    if steps != 0.0 {
        editor.seek(editor.head + steps);
    }
}

/// `false` si hay que volver a la lista.
fn header(app: &mut App, ui: &mut Ui, editor: &mut Editor) -> bool {
    let skin = Skin::of(ui);
    let ctx = ui.ctx().clone();
    let mut keep = true;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if icon_button(ui, Icon::Back, T::EditorBack.s()).clicked() {
            keep = false;
        }
        let id = Id::unique("nombre-clip");
        let width = (ui.available_width() - 200.0).clamp(160.0, 480.0);
        let edit = widgets::field(ui, id, &mut editor.name, width, "");
        if edit.lost_focus() && editor.name.trim() != editor.clip.name() {
            // Windows no deja renombrar un archivo abierto.
            editor.player = None;
            match app.shelf.rename(&editor.clip.path.clone(), &editor.name) {
                Ok(path) => {
                    let head = editor.head;
                    editor.clip.path = path;
                    let (from, to) = (editor.from, editor.to);
                    *editor = Editor::open(&ctx, editor.clip.clone());
                    (editor.from, editor.to) = (from, to);
                    editor.seek(head);
                }
                Err(e) => {
                    app.say(T::EditorRenameFailed.s(), e.to_string());
                    *editor = Editor::open(&ctx, editor.clip.clone());
                }
            }
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, Icon::Trash, T::ClipTrash.s()).clicked() {
                editor.player = None;
                keep = !clips::trash(app, &editor.clip);
            }
            if icon_button(ui, Icon::Folder, T::ClipReveal.s()).clicked() {
                sys::reveal(&editor.clip.path);
            }
            if icon_button(ui, Icon::Copy, T::ClipCopy.s()).clicked() {
                clips::copy(app, &editor.clip);
            }
            let starred = app.shelf.is_favorite(&editor.clip);
            let (icon, ink) =
                if starred { (Icon::StarFull, skin.corona) } else { (Icon::Star, skin.dim) };
            if icon_button_tinted(ui, icon, T::ClipStar.s(), ink).clicked() {
                app.shelf.set_favorite(&editor.clip.path, !starred);
            }
        });
    });
    keep
}

fn screen(app: &mut App, ui: &mut Ui, editor: &mut Editor, stage: Rect) {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let (w, h) = editor.clip.size;
    let real = vec2(w.max(1) as f32, h.max(1) as f32);
    let scale = (stage.width() / real.x).min(stage.height() / real.y);
    let place = Rect::from_center_size(stage.center(), real * scale);
    ui.painter().rect_filled(place, 4, Color32::BLACK);

    let density = ctx.pixels_per_point();
    let pixels = (place.size() * density).min(real);
    if let Some(player) = &mut editor.player {
        if let Some(image) = player.frame((pixels.x as u32, pixels.y as u32)) {
            match &mut editor.screen {
                Some(texture) => texture.set(image, TextureOptions::LINEAR),
                None => {
                    let options = TextureOptions::LINEAR;
                    editor.screen = Some(ctx.load_texture("video", image, options));
                }
            }
        }
        editor.mute |= player.failed();
    }
    let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let still = Picture::Frame(editor.clip.path.clone());
    let shown = match &editor.screen {
        Some(texture) => Some(texture.id()),
        None => app.shelf.picture(&ctx, &still).map(|p| p.0),
    };
    if let Some(texture) = shown {
        ui.painter().image(texture, place, whole, Color32::WHITE);
    }
    if editor.mute {
        let width = 420.0_f32.min(place.width() - 40.0);
        let card = Rect::from_center_size(place.center(), vec2(width, 124.0));
        ui.painter().rect_filled(card, 6, Color32::from_black_alpha(215));
        let mut ui = ui.new_child(UiBuilder::new().max_rect(card.shrink(18.0)));
        let words = if editor.clip.hevc { T::EditorNoHevc } else { T::EditorNoPlay };
        text(&mut ui, words.s(), body(14.0), Color32::from_gray(225));
        ui.add_space(6.0);
        if button(&mut ui, T::EditorOutside.s(), Tone::Plain).clicked() {
            sys::open(&editor.clip.path);
        }
        return;
    }
    let response = ui.interact(place, Id::unique("video"), Sense::click());
    let playing = editor.player.as_ref().is_some_and(Player::playing);
    let rest = ctx.animate_bool_with_time(response.id, !playing, skin.quick);
    if rest > 0.0 {
        let disc = place.center();
        ui.painter().circle_filled(disc, 30.0, Color32::from_black_alpha((170.0 * rest) as u8));
        let ink = Color32::WHITE.gamma_multiply(rest);
        let icon = Rect::from_center_size(disc + vec2(1.5, 0.0), Vec2::splat(26.0));
        icons::paint(ui.painter(), icon, Icon::Play, ink);
    }
    if response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        editor.play();
    }
}

fn timeline(ui: &mut Ui, editor: &mut Editor, track: Rect) {
    let skin = Skin::of(ui);
    let total = editor.clip.seconds.max(0.1);
    let at = |time: f32| track.left() + track.width() * (time / total).clamp(0.0, 1.0);
    let response =
        ui.interact(track.expand2(vec2(8.0, 6.0)), Id::unique("linea"), Sense::click_and_drag());
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    let nearest = pointer.map(|p| {
        // Los extremos se agarran de cerca; el resto mueve la aguja.
        let (a, b) = ((p.x - at(editor.from)).abs(), (p.x - at(editor.to)).abs());
        if a.min(b) > 9.0 {
            Grip::Head
        } else if a < b {
            Grip::From
        } else {
            Grip::To
        }
    });
    if response.is_pointer_button_down_on() && editor.grip.is_none() {
        editor.grip = nearest;
    }
    if let (Some(grip), Some(p)) = (editor.grip, response.interact_pointer_pos()) {
        let time = (p.x - track.left()) / track.width() * total;
        editor.move_grip(grip, time);
    }
    if !ui.ctx().input(|i| i.pointer.any_down()) {
        editor.grip = None;
    }
    if matches!(editor.grip.or(nearest), Some(Grip::From | Grip::To)) && response.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
    }

    let painter = ui.painter();
    let (x0, x1) = (at(editor.from), at(editor.to));
    let kept = Rect::from_min_max(pos2(x0, track.top()), pos2(x1, track.bottom()));
    painter.rect_filled(kept, 2, skin.accent_soft);
    let lit = editor.from / total..editor.to / total + 0.0001;
    let inside = track.shrink2(vec2(0.0, 4.0));
    strip::paint(painter, inside, &editor.clip.wave, lit, skin.accent, skin.line);
    for (x, grip) in [(x0, Grip::From), (x1, Grip::To)] {
        let hot = editor.grip.or(nearest) == Some(grip);
        let wide = if hot { 5.0 } else { 3.0 };
        let bar =
            Rect::from_center_size(pos2(x, track.center().y), vec2(wide, track.height() + 8.0));
        painter.rect_filled(bar, 1.5, skin.text);
    }
    let x = at(editor.head);
    let line = [pos2(x, track.top() - 6.0), pos2(x, track.bottom() + 6.0)];
    painter.line_segment(line, Stroke::new(1.5, skin.corona));
    painter.circle_filled(line[0], 3.5, skin.corona);
}

fn controls(ui: &mut Ui, editor: &mut Editor) {
    let skin = Skin::of(ui);
    let ctx = ui.ctx().clone();
    let lang = Lang::current();
    ui.horizontal(|ui| {
        let playing = editor.player.as_ref().is_some_and(Player::playing);
        let icon = if playing { Icon::Pause } else { Icon::Play };
        ui.add_enabled_ui(!editor.mute, |ui| {
            if icon_button_tinted(ui, icon, T::EditorPlayTip.s(), skin.text).clicked() {
                editor.play();
            }
        });
        let time = format!("{} / {}", duration(editor.head), duration(editor.clip.seconds));
        text(ui, &time, strong(14.5), skin.text);
        ui.add_space(10.0);
        let clip = &editor.clip;
        let line = T::EditorFacts.with(&[
            &when(clip.date(), chrono::Local::now(), lang),
            &clip.size.0,
            &clip.size.1,
            &size(clip.bytes, lang),
        ]);
        text(ui, &line, body(13.5), mix(skin.faint, skin.dim, 0.5));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let busy = editor.cutting.is_some();
            ui.add_enabled_ui(editor.trimmed() && !busy, |ui| {
                let words = if busy { T::EditorCutting } else { T::EditorCut };
                if button(ui, words.s(), Tone::Main).clicked() {
                    editor.cut(&ctx);
                }
            });
            if editor.trimmed() {
                let left = decimal(f64::from(editor.to - editor.from), 1, lang);
                text(ui, &T::EditorKeeps.with(&[&left]), body(14.0), skin.dim);
            } else {
                text(ui, T::EditorHint.s(), body(13.5), skin.faint);
            }
        });
    });
}
