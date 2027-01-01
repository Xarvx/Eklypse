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
    Align, Align2, Color32, Context, CursorIcon, Id, Key, Layout, Popup, Rect, Sense, Stroke,
    TextureHandle, TextureId, TextureOptions, Ui, UiBuilder, Vec2, ViewportCommand, pos2, vec2,
};
use eklypse_core::clip::{decimal, duration, free_path, size, when};
use eklypse_core::i18n::{Lang, T};
use eklypse_mp4::Movie;

use crate::app::{App, Page};
use crate::icons::{self, Icon};
use crate::pages::clips;
use crate::player::Player;
use crate::shelf::{Clip, Picture};
use crate::skin::{Skin, body, mix, strong};
use crate::widgets::{self, Tone, button, icon_button, icon_button_tinted, text};
use crate::{strip, sys};

/// Lo más corto que se puede dejar.
const SHORTEST: f32 = 0.5;
/// Lo que se reserva a cada lado de la imagen para ir al clip de al lado.
const SIDE: f32 = 56.0;
/// Lo que tardan en irse los mandos a pantalla completa.
const LINGER: f64 = 2.2;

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
    /// Momento al que hay que ir en cuanto el reproductor acabe con el anterior.
    wanted: Option<f32>,
    /// Dónde se para solo.
    stop: f32,
    /// No se puede reproducir aquí.
    mute: bool,
    screen: Option<TextureHandle>,
    grip: Option<Grip>,
    /// Se estaba reproduciendo antes de coger la línea.
    resume: bool,
    /// A pantalla completa.
    pub full: bool,
    /// Cuándo se movió el ratón por última vez.
    stirred: f64,
    cutting: Option<Receiver<io::Result<PathBuf>>>,
}

impl Editor {
    pub fn open(ctx: &Context, clip: Clip) -> Self {
        let keys = File::open(&clip.path)
            .and_then(|f| Movie::read(&mut BufReader::new(f)))
            .map(|m| m.keys().iter().map(|k| *k as f32).collect())
            .unwrap_or_default();
        let plays = !clip.shot && clip.path.is_file();
        let player = plays.then(|| Player::open(&clip.path, ctx));
        let mute = matches!(player, Some(Err(_)));
        if let Some(Err(e)) = &player {
            log::warn!("no se pudo abrir el reproductor: {e}");
        }
        Self {
            name: clip.title.clone(),
            keys,
            from: 0.0,
            to: clip.seconds,
            head: 0.0,
            player: player.and_then(Result::ok),
            wanted: None,
            stop: clip.seconds,
            mute,
            screen: None,
            grip: None,
            resume: false,
            full: false,
            stirred: ctx.input(|i| i.time),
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

    fn playing(&self) -> bool {
        self.player.as_ref().is_some_and(Player::playing)
    }

    fn seek(&mut self, time: f32) {
        let time = time.clamp(0.0, self.clip.seconds);
        // Volver a pedir el mismo momento haría dar tirones a la imagen.
        if (time - self.head).abs() > 0.001 {
            self.head = time;
            self.wanted = Some(time);
            self.chase();
        }
    }

    /// Pide el último momento elegido. De uno en uno: amontonarlos atasca la imagen.
    fn chase(&mut self) {
        if let (Some(time), Some(player)) = (self.wanted, &self.player)
            && !player.seeking()
        {
            player.seek(time);
            self.wanted = None;
        }
    }

    fn play(&mut self) {
        if self.playing() {
            self.pause();
            return;
        }
        // Desde el principio del tramo si ya se había llegado al final.
        let over = |end: f32| (self.head - end).abs() < 0.05;
        if over(self.to) || over(self.clip.seconds) {
            self.seek(self.from);
        }
        self.stop = if self.head < self.to { self.to } else { self.clip.seconds };
        if let Some(player) = &self.player {
            if let Some(time) = self.wanted.take() {
                player.seek(time);
            }
            player.play();
        }
    }

    fn pause(&self) {
        if let Some(player) = &self.player {
            player.pause();
        }
    }

    /// Mientras se reproduce, la aguja va con la imagen.
    fn follow(&mut self, ctx: &Context) {
        self.chase();
        let Some(player) = &self.player else { return };
        if !player.playing() {
            return;
        }
        if self.grip.is_none() && self.wanted.is_none() && !player.seeking() {
            self.head = player.time().min(self.clip.seconds);
            if self.head >= self.stop {
                player.pause();
                self.head = self.stop;
            }
        }
        ctx.request_repaint();
    }

    /// Coge la aguja o un extremo. La imagen se para hasta que se suelte: si siguiera, se
    /// pelearía con el ratón por el momento que toca enseñar.
    fn hold(&mut self, grip: Grip) {
        if self.grip.is_none() {
            self.resume = grip == Grip::Head && self.playing();
            self.pause();
        }
        self.grip = Some(grip);
    }

    fn release(&mut self) {
        if self.grip.take().is_some() && std::mem::take(&mut self.resume) {
            self.play();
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

    fn set_full(&mut self, ctx: &Context, on: bool) {
        if self.full != on {
            self.full = on;
            self.stirred = ctx.input(|i| i.time);
            ctx.send_viewport_cmd(ViewportCommand::Fullscreen(on));
        }
    }
}

/// Lo que se ha pedido mientras se dibujaba.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Stay,
    Leave,
    /// Otro clip, por su sitio en la biblioteca.
    Go(usize),
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let Some(mut editor) = app.editor.take() else { return };
    let ctx = ui.ctx().clone();
    finish_cut(app, &ctx, &mut editor);

    let [before, after] = neighbours(app, &editor.clip);
    let mut next = Next::Stay;
    if !ctx.text_edit_focused() && !Popup::is_any_open(&ctx) {
        next = keys(&mut editor, &ctx, before, after);
    }
    editor.follow(&ctx);
    if !ctx.input(|i| i.pointer.any_down()) {
        editor.release();
    }

    let asked = if editor.full {
        full(app, ui, &mut editor, before, after)
    } else {
        windowed(app, ui, &mut editor, before, after)
    };
    if asked != Next::Stay {
        next = asked;
    }
    match next {
        Next::Stay => app.editor = Some(editor),
        Next::Leave => {
            editor.set_full(&ctx, false);
            ctx.request_repaint();
        }
        Next::Go(at) => {
            let Some(clip) = app.shelf.clips.get(at).cloned() else { return };
            let (full, playing) = (editor.full, editor.playing());
            // Antes de abrir otro: dos reproductores a la vez no hacen falta.
            drop(editor);
            app.watch_clip(&ctx, clip);
            if let Some(editor) = &mut app.editor {
                editor.full = full;
                if playing {
                    editor.play();
                }
            }
            ctx.request_repaint();
        }
    }
}

fn finish_cut(app: &mut App, ctx: &Context, editor: &mut Editor) {
    let Some(result) = editor.cutting.as_ref().and_then(|c| c.try_recv().ok()) else { return };
    editor.cutting = None;
    match result {
        Ok(path) => {
            if let Ok(clip) = Clip::read(&path) {
                app.shelf.inherit(&editor.clip.id, &clip);
            }
            app.shelf.rescan();
            if let Ok(clip) = app.shelf.read(&path) {
                let full = editor.full;
                app.shelf.library.last.clone_from(&clip.id);
                *editor = Editor::open(ctx, clip);
                editor.full = full;
                app.tell(T::EditorSaved.s(), T::EditorSavedHint.s());
            }
        }
        Err(e) if e.kind() == io::ErrorKind::StorageFull => {
            let (what, fix) = eklypse_core::protocol::Problem::DiskFull.explain();
            app.say(what, fix);
        }
        Err(e) => app.say(T::EditorFailed.s(), e.to_string()),
    }
}

/// El de antes y el de después, en el orden en que estaban en la lista.
fn neighbours(app: &App, clip: &Clip) -> [Option<usize>; 2] {
    let is = |at: &usize| app.shelf.clips[*at].path == clip.path;
    let mut order = clips::order(app);
    // Abierto desde Inicio, o fuera de lo que dejan ver los filtros: cuentan todos.
    if app.page == Page::Home || !order.iter().any(is) {
        order = (0..app.shelf.clips.len()).collect();
    }
    let Some(at) = order.iter().position(is) else { return [None, None] };
    [at.checked_sub(1).map(|i| order[i]), order.get(at + 1).copied()]
}

fn keys(editor: &mut Editor, ctx: &Context, before: Option<usize>, after: Option<usize>) -> Next {
    let pressed = |key| ctx.input(|i| i.key_pressed(key));
    if pressed(Key::Escape) {
        if !editor.full {
            return Next::Leave;
        }
        editor.set_full(ctx, false);
    }
    if pressed(Key::F) || pressed(Key::F11) {
        editor.set_full(ctx, !editor.full);
    }
    for (key, other) in [(Key::PageUp, before), (Key::PageDown, after)] {
        if let Some(at) = other.filter(|_| pressed(key)) {
            return Next::Go(at);
        }
    }
    if editor.clip.shot {
        // En una imagen no hay tiempo por el que moverse: las flechas pasan de una a otra.
        for (key, other) in [(Key::ArrowLeft, before), (Key::ArrowRight, after)] {
            if let Some(at) = other.filter(|_| pressed(key)) {
                return Next::Go(at);
            }
        }
        return Next::Stay;
    }
    if pressed(Key::Space) {
        editor.play();
    }
    if pressed(Key::I) {
        editor.from = editor.snap(editor.head);
    }
    if pressed(Key::O) {
        editor.to = editor.head.clamp(editor.from + SHORTEST, editor.clip.seconds);
    }
    let steps = ctx.input(|i| {
        let steps = i.num_presses(Key::ArrowRight) as f32 - i.num_presses(Key::ArrowLeft) as f32;
        steps * if i.modifiers.shift { 0.1 } else { 1.0 }
    });
    if steps != 0.0 {
        editor.seek(editor.head + steps);
    }
    Next::Stay
}

fn windowed(
    app: &mut App,
    ui: &mut Ui,
    editor: &mut Editor,
    before: Option<usize>,
    after: Option<usize>,
) -> Next {
    let area = ui.max_rect();
    if !header(app, ui, editor) {
        return Next::Leave;
    }
    let foot = if editor.clip.shot { 62.0 } else { 186.0 };
    let middle = Rect::from_min_max(
        pos2(area.left(), area.top() + 58.0),
        pos2(area.right(), area.bottom() - foot),
    );
    let stage = middle.shrink2(vec2(SIDE, 0.0));
    let place = screen(app, ui, editor, stage);
    let skin = Skin::of(ui);
    let go = sides(ui, middle, place, before, after, [skin.dim, skin.text, skin.hover], 1.0);

    let bar = Rect::from_min_size(
        pos2(area.left(), middle.bottom() + 10.0),
        vec2(area.width(), widgets::HEIGHT),
    );
    let inks = [skin.line, skin.corona, skin.corona];
    transport(ui, editor, bar, [skin.text, skin.dim], inks);
    if editor.clip.shot {
        return go;
    }
    let track =
        Rect::from_min_size(pos2(area.left(), bar.bottom() + 16.0), vec2(area.width(), 52.0));
    timeline(ui, editor, track);
    let builder = UiBuilder::new()
        .id_salt("mandos")
        .max_rect(Rect::from_min_max(pos2(area.left(), track.bottom() + 12.0), area.max));
    controls(&mut ui.new_child(builder), editor);
    go
}

/// Solo la imagen. Los mandos salen al mover el ratón y se van solos.
fn full(
    app: &mut App,
    ui: &mut Ui,
    editor: &mut Editor,
    before: Option<usize>,
    after: Option<usize>,
) -> Next {
    let ctx = ui.ctx().clone();
    let area = ui.max_rect();
    ui.painter().rect_filled(area, 0, Color32::BLACK);
    screen(app, ui, editor, area);

    let now = ctx.input(|i| i.time);
    if ctx.input(|i| i.pointer.delta() != Vec2::ZERO || i.pointer.any_down()) {
        editor.stirred = now;
    }
    let left = editor.stirred + LINGER - now;
    let on = left > 0.0 || (!editor.playing() && !editor.clip.shot);
    if left > 0.0 {
        ctx.request_repaint_after_secs(left as f32);
    }
    let quick = Skin::of(ui).quick.max(0.01) * 1.6;
    let seen = ctx.animate_bool_with_time(Id::unique("mandos-completa"), on, quick);
    if left <= 0.0 {
        ctx.set_cursor_icon(CursorIcon::None);
    }
    if seen <= 0.0 {
        return Next::Stay;
    }
    let white = Color32::WHITE.gamma_multiply(seen);
    let gray = Color32::from_gray(190).gamma_multiply(seen);
    let shade = Color32::from_black_alpha((150.0 * seen) as u8);
    let go = sides(ui, area, area, before, after, [gray, white, shade], seen);

    let foot = Rect::from_min_max(pos2(area.left(), area.bottom() - 84.0), area.max);
    // Se oscurece poco a poco, para que se lea sobre cualquier imagen.
    let mut shadow = egui::Mesh::default();
    for (at, ink) in [
        (foot.left_top() - vec2(0.0, 40.0), Color32::TRANSPARENT),
        (foot.right_top() - vec2(0.0, 40.0), Color32::TRANSPARENT),
        (foot.right_bottom(), Color32::from_black_alpha((215.0 * seen) as u8)),
        (foot.left_bottom(), Color32::from_black_alpha((215.0 * seen) as u8)),
    ] {
        shadow.colored_vertex(at, ink);
    }
    shadow.add_triangle(0, 1, 2);
    shadow.add_triangle(0, 2, 3);
    ui.painter().add(shadow);
    let name = editor.clip.label().to_owned();
    let at = pos2(foot.left() + 34.0, foot.top() + 4.0);
    ui.painter().text(at, Align2::LEFT_CENTER, name, strong(16.0), white);
    let bar = Rect::from_min_size(
        pos2(foot.left() + 28.0, foot.top() + 26.0),
        vec2(foot.width() - 56.0, widgets::HEIGHT),
    );
    let unlit = Color32::from_white_alpha((70.0 * seen) as u8);
    transport(ui, editor, bar, [white, gray], [unlit, white, white]);
    go
}

/// Las flechas a los lados, para pasar al clip de al lado.
fn sides(
    ui: &mut Ui,
    area: Rect,
    place: Rect,
    before: Option<usize>,
    after: Option<usize>,
    [quiet, lively, under]: [Color32; 3],
    seen: f32,
) -> Next {
    let skin = Skin::of(ui);
    let mut next = Next::Stay;
    let tall = (area.height() * 0.5).clamp(80.0, 180.0);
    // Junto a la imagen, aunque sea más estrecha que el hueco.
    let inside = place == area;
    let lean = if inside { 12.0 + 22.0 } else { -(SIDE / 2.0) };
    for (other, icon, tip, x) in [
        (before, Icon::Back, T::ViewerBefore, place.left() + lean),
        (after, Icon::Next, T::ViewerAfter, place.right() - lean),
    ] {
        let Some(at) = other else { continue };
        let rect = Rect::from_center_size(pos2(x, area.center().y), vec2(44.0, tall));
        let button = ui.interact(rect, Id::unique("lado").with(tip as u16), Sense::click());
        let near = ui.ctx().animate_bool_with_time(button.id, button.hovered(), skin.quick);
        let fill = if inside { under } else { under.gamma_multiply(near * seen) };
        ui.painter().rect_filled(rect, 4, fill);
        let place = Rect::from_center_size(rect.center(), Vec2::splat(24.0));
        icons::paint(ui.painter(), place, icon, mix(quiet, lively, near));
        let button = button.on_hover_cursor(CursorIcon::PointingHand);
        if button.on_hover_text(tip.s()).clicked() {
            next = Next::Go(at);
        }
    }
    next
}

/// Reproducir, moverse por el clip y ponerlo a pantalla completa. Nada de aquí recorta.
fn transport(
    ui: &mut Ui,
    editor: &mut Editor,
    bar: Rect,
    [main, quiet]: [Color32; 2],
    inks: [Color32; 3],
) {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let side = vec2(widgets::HEIGHT, widgets::HEIGHT);
    let tool = |ui: &mut Ui, place: Rect, icon: Icon, tip: T| {
        let button = ui.interact(place, Id::unique("mando").with(tip as u16), Sense::click());
        let near = ctx.animate_bool_with_time(button.id, button.hovered(), skin.quick);
        icons::paint(ui.painter(), place.shrink(8.0), icon, mix(quiet, main, near));
        button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip.s()).clicked()
    };
    let place = Rect::from_min_size(pos2(bar.right() - side.x, bar.top()), side);
    let (icon, tip) =
        if editor.full { (Icon::FullExit, T::ViewerFullExit) } else { (Icon::Full, T::ViewerFull) };
    if tool(ui, place, icon, tip) {
        editor.set_full(&ctx, !editor.full);
    }
    let lang = Lang::current();
    let clip = &editor.clip;
    if clip.shot {
        if !editor.full {
            let date = when(clip.date(), chrono::Local::now(), lang);
            let line = T::EditorFacts.with(&[
                &format!("{}, {date}", clip.game),
                &clip.size.0,
                &clip.size.1,
                &size(clip.bytes, lang),
            ]);
            ui.painter().text(bar.left_center(), Align2::LEFT_CENTER, line, body(13.5), quiet);
        }
        return;
    }
    if !editor.mute {
        let icon = if editor.playing() { Icon::Pause } else { Icon::Play };
        if tool(ui, Rect::from_min_size(bar.min, side), icon, T::EditorPlayTip) {
            editor.play();
        }
    }
    let total = editor.clip.seconds.max(0.1);
    let time = format!("{} / {}", duration(editor.head), duration(total));
    let time = ui.painter().layout_no_wrap(time, strong(14.0), main);
    // Hueco fijo: si no, la línea cambiaría de largo con cada cifra.
    let room = ui
        .painter()
        .layout_no_wrap(format!("{0} / {0}", duration(total)), strong(14.0), main)
        .size()
        .x
        .max(time.size().x);
    let right = place.left() - 12.0;
    let at = pos2(right - time.size().x, bar.center().y - time.size().y / 2.0);
    ui.painter().galley(at, time, main);
    let line = Rect::from_min_max(
        pos2(bar.left() + side.x + 12.0, bar.top()),
        pos2(right - room - 18.0, bar.bottom()),
    );
    let id = Id::unique("paseo");
    if let Some(t) = widgets::scrubber(ui, id, line, editor.head / total, inks) {
        editor.hold(Grip::Head);
        editor.move_grip(Grip::Head, t * total);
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
        let width = (ui.available_width() * 0.45).clamp(160.0, 480.0);
        let edit = widgets::field(ui, id, &mut editor.name, width, T::ClipTitle.s());
        if edit.lost_focus() && editor.name.trim() != editor.clip.title {
            rename(app, &ctx, editor);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, Icon::Trash, T::ClipTrash.s()).clicked() {
                editor.player = None;
                keep = !clips::trash(app, &editor.clip);
            }
            if icon_button(ui, Icon::Outside, T::ClipReveal.s()).clicked() {
                sys::reveal(&editor.clip.path);
            }
            if icon_button(ui, Icon::Copy, T::ClipCopy.s()).clicked() {
                clips::copy(app, std::slice::from_ref(&editor.clip));
            }
            let folder = app.shelf.library.folder(&editor.clip.id).map(str::to_owned);
            let inside = folder.as_deref().unwrap_or(T::ClipMove.s());
            let ink = if folder.is_some() { skin.accent } else { skin.dim };
            let button = icon_button_tinted(ui, Icon::Folder, inside, ink);
            let menu = Popup::menu(&button).width(220.0).frame(widgets::menu_frame(&skin));
            if let Some(done) = menu.show(|ui| clips::folders_menu(app, ui, &editor.clip)) {
                // Para ponerle nombre a una nueva se vuelve al listado.
                keep &= !matches!(done.inner, Some(clips::Act::PutNew));
                clips::act(app, &ctx, &editor.clip, done.inner);
            }
            let starred = app.shelf.is_favorite(&editor.clip);
            let (icon, ink) =
                if starred { (Icon::StarFull, skin.corona) } else { (Icon::Star, skin.dim) };
            if icon_button_tinted(ui, icon, T::ClipStar.s(), ink).clicked() {
                clips::act(app, &ctx, &editor.clip, Some(clips::Act::Star));
            }
            ui.add_space(8.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.add_space(8.0);
                widgets::clipped(ui, &editor.clip.game, body(14.5), skin.dim);
            });
        });
    });
    keep
}

fn rename(app: &mut App, ctx: &Context, editor: &mut Editor) {
    // Windows no deja renombrar un archivo abierto.
    editor.player = None;
    match app.shelf.set_title(&editor.clip, &editor.name) {
        Ok(path) => {
            editor.clip.path = path;
            editor.clip.title = editor.name.trim().to_owned();
        }
        Err(e) => app.say(T::EditorRenameFailed.s(), e.to_string()),
    }
    let (head, from, to, stop) = (editor.head, editor.from, editor.to, editor.stop);
    *editor = Editor { from, to, stop, ..Editor::open(ctx, editor.clip.clone()) };
    editor.seek(head);
}

/// La imagen, lo más grande que quepa. Devuelve dónde ha quedado.
fn screen(app: &mut App, ui: &mut Ui, editor: &mut Editor, stage: Rect) -> Rect {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let (w, h) = editor.clip.size;
    let real = vec2(w.max(1) as f32, h.max(1) as f32);
    let scale = (stage.width() / real.x).min(stage.height() / real.y);
    let place = Rect::from_center_size(stage.center(), real * scale);
    let round = if editor.full { 0 } else { 4 };
    ui.painter().rect_filled(place, round, Color32::BLACK);

    if let Some(texture) = image(app, &ctx, editor, place.size()) {
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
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
        return place;
    }
    let response = ui.interact(place, Id::unique("video"), Sense::click());
    if response.double_clicked() {
        // El primer clic ya la había parado o puesto en marcha.
        if !editor.clip.shot {
            editor.play();
        }
        editor.set_full(&ctx, !editor.full);
        return place;
    }
    if editor.clip.shot {
        return place;
    }
    let rest = !editor.playing() && editor.grip.is_none();
    let rest = ctx.animate_bool_with_time(response.id, rest, skin.quick);
    if rest > 0.0 {
        let disc = place.center();
        ui.painter().circle_filled(disc, 30.0, Color32::from_black_alpha((170.0 * rest) as u8));
        let ink = Color32::WHITE.gamma_multiply(rest);
        let icon = Rect::from_center_size(disc + vec2(1.5, 0.0), Vec2::splat(26.0));
        icons::paint(ui.painter(), icon, Icon::Play, ink);
    }
    let response =
        if editor.full { response } else { response.on_hover_cursor(CursorIcon::PointingHand) };
    if response.clicked() {
        editor.play();
    }
    place
}

/// Lo que toca enseñar: el vídeo, la captura entera o, mientras llegan, la miniatura.
fn image(app: &mut App, ctx: &Context, editor: &mut Editor, room: Vec2) -> Option<TextureId> {
    let (w, h) = editor.clip.size;
    let pixels = (room * ctx.pixels_per_point()).min(vec2(w as f32, h as f32));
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
    if let Some(texture) = &editor.screen {
        return Some(texture.id());
    }
    let path = &editor.clip.path;
    let whole = match editor.clip.shot {
        true => app.shelf.picture(ctx, &Picture::Whole(path.clone())),
        false => None,
    };
    whole.or_else(|| app.shelf.picture(ctx, &Picture::Frame(path.clone()))).map(|p| p.0)
}

/// La línea de tiempo: aquí sí se recorta, tirando de los extremos.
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
    if response.is_pointer_button_down_on() {
        if let Some(grip) = editor.grip.or(nearest) {
            editor.hold(grip);
        }
        if let (Some(grip), Some(p)) = (editor.grip, response.interact_pointer_pos()) {
            editor.move_grip(grip, (p.x - track.left()) / track.width() * total);
        }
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
        let clip = &editor.clip;
        let line = T::EditorFacts.with(&[
            &when(clip.date(), chrono::Local::now(), lang),
            &clip.size.0,
            &clip.size.1,
            &size(clip.bytes, lang),
        ]);
        text(ui, &line, body(13.5), mix(skin.faint, skin.dim, 0.5));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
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
