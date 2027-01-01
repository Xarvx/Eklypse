//! La biblioteca de clips.

use std::collections::BTreeSet;
use std::io;

use chrono::{DateTime, Datelike, Days, Local};
use egui::{
    Align, Align2, Color32, Context, CursorIcon, DragAndDrop, Id, Key, Layout, Modifiers, Popup,
    Rect, Response, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder, pos2, vec2,
};
use eklypse_core::clip::{duration, fold, size, when};
use eklypse_core::i18n::{Lang, T};
use eklypse_core::profile::MotionKind;

use crate::app::{App, Page};
use crate::icons::{self, Icon};
use crate::shelf::{Clip, Picture};
use crate::skin::{Once, Skin, body, mix, settle, strong};
use crate::widgets::{self, Tone, button, clipped, text};
use crate::{strip, sys};

/// Alto de la tira de volumen bajo cada miniatura.
pub const STRIP: f32 = 20.0;
/// Entre una fila de clips y la siguiente.
const BETWEEN: f32 = 16.0;

/// De dónde son los clips que se ven.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    All,
    Favorites,
    Folder(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    All,
    Video,
    Shot,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Span {
    #[default]
    Always,
    Today,
    Week,
    Month,
    Year,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Recent,
    Oldest,
    Longest,
    Heaviest,
    Title,
}

/// Lo que se busca.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Wanted {
    pub place: Place,
    /// Solo los de este juego.
    pub game: Option<String>,
    pub kind: Kind,
    pub span: Span,
    pub sort: Sort,
    pub words: String,
}

impl Span {
    fn holds(self, date: DateTime<Local>, now: DateTime<Local>) -> bool {
        let days = |n| now.date_naive().checked_sub_days(Days::new(n)).unwrap_or_default();
        match self {
            Self::Always => true,
            Self::Today => date.date_naive() == now.date_naive(),
            Self::Week => date.date_naive() > days(7),
            Self::Month => date.date_naive() > days(30),
            Self::Year => date.year() == now.year(),
        }
    }
}

impl Wanted {
    /// Hay algo puesto, además de la carpeta.
    fn narrows(&self) -> bool {
        self.game.is_some()
            || self.kind != Kind::All
            || self.span != Span::Always
            || !self.words.trim().is_empty()
    }

    fn clear(&mut self) {
        *self = Self { place: self.place.clone(), sort: self.sort, ..Self::default() };
    }

    /// Los clips que encajan, en orden, por su sitio en la lista. `about` dice si es
    /// favorito y en qué carpeta está.
    fn pick<'a>(
        &self,
        clips: &[Clip],
        about: impl Fn(&Clip) -> (bool, Option<&'a str>),
        now: DateTime<Local>,
    ) -> Vec<usize> {
        let words = fold(&self.words);
        let words: Vec<&str> = words.split_whitespace().collect();
        let fits = |clip: &Clip| {
            let (favorite, folder) = about(clip);
            let place = match &self.place {
                Place::All => true,
                Place::Favorites => favorite,
                Place::Folder(name) => folder == Some(name),
            };
            let kind = match self.kind {
                Kind::All => true,
                Kind::Video => !clip.shot,
                Kind::Shot => clip.shot,
            };
            let game = self.game.as_ref().is_none_or(|g| *g == clip.game);
            if !(place && kind && game && self.span.holds(clip.date(), now)) {
                return false;
            }
            // Cada palabra puede estar en un sitio distinto.
            words.is_empty() || {
                let all = [&clip.title, &clip.game, folder.unwrap_or_default()].map(fold);
                words.iter().all(|w| all.iter().any(|text| text.contains(w)))
            }
        };
        let mut found: Vec<usize> = (0..clips.len()).filter(|i| fits(&clips[*i])).collect();
        // Ya vienen del más nuevo al más viejo.
        match self.sort {
            Sort::Recent => {}
            Sort::Oldest => found.reverse(),
            Sort::Longest => {
                found.sort_by(|a, b| clips[*b].seconds.total_cmp(&clips[*a].seconds));
            }
            Sort::Heaviest => found.sort_by_key(|i| std::cmp::Reverse(clips[*i].bytes)),
            Sort::Title => found.sort_by_cached_key(|i| fold(clips[*i].label())),
        }
        found
    }
}

/// Una carpeta a la que se le está poniendo nombre.
struct Naming {
    /// `None` si es nueva.
    old: Option<String>,
    text: String,
    /// Clips que irán dentro.
    ids: Vec<String>,
    fresh: bool,
}

/// Un clip al que se le está poniendo título en su tarjeta.
struct Titling {
    id: String,
    text: String,
    fresh: bool,
}

#[derive(Default)]
pub struct State {
    pub wanted: Wanted,
    picked: BTreeSet<String>,
    naming: Option<Naming>,
    titling: Option<Titling>,
    /// Hay que ir al último visto.
    jump: bool,
    /// El viaje de la lista hasta él.
    travel: Option<(Once, f32, f32)>,
    /// El destello al llegar.
    glow: Once,
    /// Por dónde va la lista y cuánto enseña.
    view: (f32, f32),
}

impl State {
    /// Algunos elegidos, para la demostración.
    pub fn pick_first(&mut self, count: usize) {
        self.picked = (0..count).map(|i| format!("demo-{i}")).collect();
    }
}

/// Clips que se llevan con el ratón.
struct Moving(Vec<String>);

pub enum Act {
    Open,
    Star,
    Copy,
    Reveal,
    Trash,
    /// Añadirlo a los elegidos, o quitarlo.
    Pick,
    Title,
    /// Meterlo en una carpeta; vacía es ninguna.
    Put(String),
    /// Meterlo en una por crear.
    PutNew,
}

pub fn card_height(width: f32) -> f32 {
    width * 9.0 / 16.0 + STRIP + 50.0
}

/// Los clips en el orden en que se ven, por su sitio en la biblioteca.
pub fn order(app: &App) -> Vec<usize> {
    let library = &app.shelf.library;
    let about = |c: &Clip| (library.is_favorite(&c.id), library.folder(&c.id));
    app.clips.wanted.pick(&app.shelf.clips, about, Local::now())
}

/// Un clip: su imagen y, debajo, su sonido de principio a fin.
pub fn card(app: &mut App, ui: &mut Ui, rect: Rect, clip: &Clip, listed: bool) -> Option<Act> {
    let ctx = ui.ctx().clone();
    let skin = Skin::of(ui);
    let id = ui.scope_id().with(&clip.path);
    let sense = if listed { Sense::click_and_drag() } else { Sense::click() };
    let response = ui.interact(rect, id, sense);
    let over = response.contains_pointer() || response.has_focus();
    let near = ctx.animate_bool_with_time(id.with("cerca"), over, skin.quick);
    let mut picture = Rect::from_min_size(rect.min, vec2(rect.width(), rect.width() * 9.0 / 16.0));
    let track = Rect::from_min_size(picture.left_bottom(), vec2(rect.width(), STRIP));
    let painter = ui.painter_at(rect.expand(3.0));
    if clip.shot {
        // No tiene sonido que enseñar.
        picture.max.y = track.bottom();
    }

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
    if !clip.shot {
        let tone = app.game(&clip.game_id).and_then(|g| g.colors).map_or(skin.accent, |c| {
            let theme = eklypse_core::theme::Theme::derive(&c, Default::default(), 1.0);
            crate::skin::color(theme.accent)
        });
        let quiet = mix(skin.line, tone, 0.35);
        strip::paint(&painter, track, &clip.wave, 0.0..1.0, mix(quiet, tone, near), skin.line);
    }

    let words = Rect::from_min_max(pos2(rect.left(), track.bottom() + 6.0), rect.max);
    let side = if clip.shot { String::new() } else { duration(clip.seconds) };
    let side = painter.layout_no_wrap(side, body(13.5), skin.dim);
    let aside = side.size().x;
    let mut lines = ui.new_child(UiBuilder::new().id_salt(id.with("datos")).max_rect(
        Rect::from_min_max(words.min, pos2(words.right() - aside - 10.0, words.bottom())),
    ));
    lines.spacing_mut().item_spacing.y = 1.0;
    if app.clips.titling.as_ref().is_some_and(|t| t.id == clip.id) {
        retitle(app, &mut lines, clip);
    } else {
        clipped(&mut lines, clip.label(), strong(14.5), skin.text);
        let mut detail = when(clip.date(), Local::now(), Lang::current());
        if !clip.title.is_empty() {
            detail = format!("{}, {detail}", clip.game);
        }
        if clip.controls {
            detail = format!("{detail} ({})", T::ClipWithControls.s());
        }
        clipped(&mut lines, &detail, body(13.0), skin.dim);
    }
    painter.galley(pos2(words.right() - aside, words.top() + 1.0), side, skin.dim);
    if clip.shot {
        let mark = Rect::from_min_size(words.right_top() + vec2(-16.0, 2.0), vec2(15.0, 15.0));
        icons::paint(&painter, mark, Icon::Camera, skin.dim);
    }

    // El último visto se reconoce siempre; al ir a buscarlo, además, destella.
    if app.shelf.library.last == clip.id {
        let words = painter.layout_no_wrap(T::ClipLast.s().into(), body(12.5), Color32::WHITE);
        let room = words.size() + vec2(14.0, 8.0);
        let tag = Rect::from_min_size(
            picture.left_bottom() + vec2(5.0, -room.y - if clip.shot { 5.0 } else { 3.0 }),
            room,
        );
        painter.rect_filled(tag, 3, Color32::from_black_alpha(190));
        painter.galley(tag.min + vec2(7.0, 4.0), words, Color32::WHITE);
        let glow = app.clips.glow.progress(&ctx);
        if listed && glow < 1.0 {
            let ink = skin.accent.gamma_multiply(1.0 - glow.powi(3));
            painter.rect_stroke(rect.expand(2.0), 5, Stroke::new(3.0, ink), StrokeKind::Inside);
        }
    }

    let mut act = None;
    let picked = listed && app.clips.picked.contains(&clip.id);
    if picked {
        let stroke = Stroke::new(2.5, skin.accent);
        painter.rect_stroke(picture, 4, stroke, StrokeKind::Inside);
    }
    if listed && (near > 0.0 || picked || !app.clips.picked.is_empty()) {
        let spot = Rect::from_min_size(picture.min + vec2(7.0, 7.0), vec2(24.0, 24.0));
        let fade = if picked || !app.clips.picked.is_empty() { 1.0 } else { near };
        let mark = ui.interact(spot, id.with("elegir"), Sense::click());
        let fill = if picked { skin.accent } else { Color32::from_black_alpha(175) };
        painter.circle(
            spot.center(),
            10.0,
            fill.gamma_multiply(fade),
            Stroke::new(1.5, Color32::from_gray(225).gamma_multiply(fade)),
        );
        if picked {
            icons::paint(&painter, spot.shrink(6.0), Icon::Check, skin.on_accent);
        }
        if mark.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            act = Some(Act::Pick);
        }
    }

    let starred = app.shelf.is_favorite(clip);
    if near > 0.0 || starred {
        let tools: &[(Icon, T)] = if near > 0.0 {
            &[
                (Icon::Trash, T::ClipTrash),
                (Icon::Outside, T::ClipReveal),
                (Icon::Copy, T::ClipCopy),
                (Icon::Folder, T::ClipMove),
            ]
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
            let tool = tool.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip.s());
            if icon == Icon::Folder {
                let menu = Popup::menu(&tool).width(220.0).frame(widgets::menu_frame(&skin));
                if let Some(shown) = menu.show(|ui| folders_menu(app, ui, clip)) {
                    act = shown.inner.or(act);
                }
            } else if tool.clicked() {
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
    let menu = Popup::context_menu(&response).width(230.0).frame(widgets::menu_frame(&skin));
    if let Some(shown) = menu.show(|ui| menu_of(app, ui, clip)) {
        act = shown.inner.or(act);
    }
    if response.has_focus() {
        let stroke = Stroke::new(1.5, skin.accent);
        painter.rect_stroke(rect.expand(2.0), 5, stroke, StrokeKind::Outside);
    }
    if response.drag_started() {
        response.dnd_set_drag_payload(Moving(chosen(app, clip)));
    }
    if act.is_none() && response.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        // Con algo elegido, un clic sigue eligiendo.
        let more = ctx.input(|i| i.modifiers.command) || !app.clips.picked.is_empty();
        act = Some(if listed && more { Act::Pick } else { Act::Open });
    }
    act
}

/// El clip, o todos los elegidos si es uno de ellos.
fn chosen(app: &App, clip: &Clip) -> Vec<String> {
    if app.clips.picked.contains(&clip.id) {
        app.clips.picked.iter().cloned().collect()
    } else {
        vec![clip.id.clone()]
    }
}

fn menu_of(app: &App, ui: &mut Ui, clip: &Clip) -> Option<Act> {
    ui.spacing_mut().item_spacing.y = 1.0;
    let mut act = None;
    let star = if app.shelf.is_favorite(clip) { T::ClipUnstar } else { T::ClipStar };
    for (words, what) in [
        (T::ClipOpen, Act::Open),
        (T::ClipTitleDo, Act::Title),
        (star, Act::Star),
        (T::ClipCopy, Act::Copy),
        (T::ClipReveal, Act::Reveal),
        (T::ClipTrash, Act::Trash),
    ] {
        if widgets::entry(ui, words.s(), false).clicked() {
            act = Some(what);
            ui.close();
        }
    }
    ui.separator();
    folders_menu(app, ui, clip).or(act)
}

/// En qué carpeta meterlo.
pub fn folders_menu(app: &App, ui: &mut Ui, clip: &Clip) -> Option<Act> {
    ui.spacing_mut().item_spacing.y = 1.0;
    let mut act = None;
    let current = app.shelf.library.folder(&clip.id);
    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
        for name in &app.shelf.library.folders {
            if widgets::entry(ui, name, current == Some(name)).clicked() {
                act = Some(Act::Put(name.clone()));
                ui.close();
            }
        }
    });
    if current.is_some() && widgets::entry(ui, T::FolderNone.s(), false).clicked() {
        act = Some(Act::Put(String::new()));
        ui.close();
    }
    if widgets::entry(ui, T::FolderNew.s(), false).clicked() {
        act = Some(Act::PutNew);
        ui.close();
    }
    act
}

/// La caja para cambiar el título en la propia tarjeta.
fn retitle(app: &mut App, ui: &mut Ui, clip: &Clip) {
    let Some(mut titling) = app.clips.titling.take() else { return };
    let id = Id::unique("titulo-tarjeta");
    let width = ui.available_width();
    let edit = widgets::field(ui, id, &mut titling.text, width, T::ClipTitle.s());
    if std::mem::take(&mut titling.fresh) {
        edit.request_focus();
    } else if edit.lost_focus() {
        if !ui.input(|i| i.key_pressed(Key::Escape)) {
            let done = app.shelf.set_title(clip, &titling.text);
            noted(app, done.map(|_| ()));
        }
        return;
    }
    app.clips.titling = Some(titling);
}

/// Cuenta que algo de la biblioteca no se ha podido guardar.
fn noted(app: &mut App, done: io::Result<()>) {
    if let Err(e) = done {
        app.say(T::LibraryFailed.s(), e.to_string());
    }
}

pub fn act(app: &mut App, ctx: &Context, clip: &Clip, act: Option<Act>) {
    match act {
        Some(Act::Open) => app.watch_clip(ctx, clip.clone()),
        Some(Act::Star) => {
            let on = !app.shelf.is_favorite(clip);
            let done = app.shelf.library.set_favorite([clip.id.as_str()], on);
            noted(app, done);
        }
        Some(Act::Copy) => copy(app, std::slice::from_ref(clip)),
        Some(Act::Reveal) => sys::reveal(&clip.path),
        Some(Act::Trash) => {
            trash(app, clip);
        }
        Some(Act::Pick) => {
            if !app.clips.picked.remove(&clip.id) {
                app.clips.picked.insert(clip.id.clone());
            }
        }
        Some(Act::Title) => {
            let (id, text) = (clip.id.clone(), clip.title.clone());
            app.clips.titling = Some(Titling { id, text, fresh: true });
        }
        Some(Act::Put(folder)) => {
            let ids = chosen(app, clip);
            put(app, &ids, &folder);
        }
        Some(Act::PutNew) => {
            let ids = chosen(app, clip);
            app.clips.naming = Some(Naming { old: None, text: String::new(), ids, fresh: true });
            app.go(ctx, Page::Clips);
        }
        None => {}
    }
}

fn put(app: &mut App, ids: &[String], folder: &str) {
    let done = app.shelf.library.put(ids.iter().map(String::as_str), folder);
    app.clips.picked.clear();
    noted(app, done);
}

pub fn copy(app: &mut App, clips: &[Clip]) {
    let paths: Vec<_> = clips.iter().map(|c| c.path.as_path()).collect();
    match sys::copy(&paths) {
        Ok(()) => app.tell(T::ClipCopied.s(), T::ClipCopiedHint.s()),
        Err(e) => app.say(T::ClipCopyFailed.s(), e.to_string()),
    }
}

/// Va a la papelera, así que no hace falta preguntar. Lo apuntado se conserva, por si se
/// recupera.
pub fn trash(app: &mut App, clip: &Clip) -> bool {
    match sys::trash(&clip.path) {
        Ok(()) => {
            app.shelf.clips.retain(|c| c.path != clip.path);
            app.clips.picked.remove(&clip.id);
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
    if let Place::Folder(name) = &app.clips.wanted.place
        && !app.shelf.library.folders.contains(name)
    {
        app.clips.wanted.place = Place::All;
    }
    if !ctx.text_edit_focused() {
        keys(app, &ctx);
    }

    ui.add_space(10.0);
    let top = ui.available_rect_before_wrap();
    // Las palabras llevan margen propio: así el texto cae en la línea del resto.
    let bar = Rect::from_min_max(top.min - vec2(8.0, 0.0), pos2(top.right(), top.top() + 40.0));
    places(app, &mut ui.new_child(UiBuilder::new().id_salt("carpetas").max_rect(bar)), &skin);
    let bar = Rect::from_min_size(pos2(top.left(), bar.bottom() + 8.0), vec2(top.width(), 34.0));
    filters(app, &mut ui.new_child(UiBuilder::new().id_salt("filtros").max_rect(bar)));
    ui.add_space(bar.bottom() - top.top() + 10.0);

    let found = order(app);
    if found.is_empty() {
        if app.shelf.loaded {
            empty(app, ui, &skin);
        }
        return;
    }
    let bar = Rect::from_min_size(ui.cursor().min, vec2(top.width(), 34.0));
    let mut line = ui.new_child(UiBuilder::new().id_salt("cuenta").max_rect(bar));
    ui.add_space(42.0);

    let gap = 20.0;
    // Hueco para el contorno del clip que tenga el foco del teclado.
    let edge = 4.0;
    let area = ui.available_rect_before_wrap().expand2(vec2(edge, 0.0));
    let room = area.width() - edge * 2.0;
    let columns = ((room + gap) / (250.0 + gap)).floor().max(1.0) as usize;
    let wide = (room - gap * (columns - 1) as f32) / columns as f32;
    let tall = card_height(wide);
    let rows = found.len().div_ceil(columns);

    // Dónde cae el último visto, y hacia qué lado.
    let last = &app.shelf.library.last;
    let row = found.iter().position(|i| app.shelf.clips[*i].id == *last).map(|at| at / columns);
    let (offset, height) = app.clips.view;
    let way = row.map(|row| {
        let (top, bottom) = (row as f32 * (tall + BETWEEN), row as f32 * (tall + BETWEEN) + tall);
        match () {
            () if top < offset - 1.0 => Way::Up,
            () if bottom > offset + height + 1.0 => Way::Down,
            () => Way::Here,
        }
    });
    count(app, &mut line, &skin, &found, way);
    if std::mem::take(&mut app.clips.jump)
        && let Some(row) = row
    {
        let most = (rows as f32 * (tall + BETWEEN) - BETWEEN + edge * 2.0 - height).max(0.0);
        let to = (row as f32 * (tall + BETWEEN) - (height - tall) / 2.0).clamp(0.0, most);
        let lasts = app.air.seconds(MotionKind::Interface, 0.35);
        app.clips.travel = Some((Once::start(&ctx, lasts), offset, to));
        app.clips.glow = Once::start(&ctx, 2.2);
    }

    let mut ui = ui.new_child(UiBuilder::new().max_rect(area));
    ui.spacing_mut().item_spacing.y = BETWEEN;
    let mut list = ScrollArea::vertical().auto_shrink(false).content_margin(edge);
    if let Some((trip, from, to)) = &app.clips.travel {
        let t = trip.progress(&ctx);
        list = list.vertical_scroll_offset(egui::lerp(*from..=*to, settle(t)));
        if t >= 1.0 {
            app.clips.travel = None;
        }
    }
    // Solo se tocan las filas a la vista: da igual tener diez clips que mil.
    let shown = list.show_rows(&mut ui, tall, rows, |ui, seen| {
        for row in seen {
            let (line, _) = ui.allocate_exact_size(vec2(room, tall), Sense::hover());
            for (i, at) in found.iter().skip(row * columns).take(columns).enumerate() {
                let x = line.left() + (wide + gap) * i as f32;
                let rect = Rect::from_min_size(pos2(x, line.top()), vec2(wide, tall));
                let Some(clip) = app.shelf.clips.get(*at).cloned() else { continue };
                let done = card(app, ui, rect, &clip, true);
                act(app, &ctx, &clip, done);
            }
        }
    });
    app.clips.view = (shown.state.clamped_offset().y, shown.inner_rect.height());
    carried(&ctx, &skin);
}

/// Hacia dónde queda el último visto.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Up,
    Down,
    Here,
}

fn keys(app: &mut App, ctx: &Context) {
    let (last, all, none, search) = ctx.input_mut(|i| {
        (
            i.consume_key(Modifiers::NONE, Key::Home),
            i.consume_key(Modifiers::COMMAND, Key::A),
            i.key_pressed(Key::Escape),
            i.consume_key(Modifiers::COMMAND, Key::F),
        )
    });
    if last {
        to_last(app);
    }
    if all {
        app.clips.picked = order(app).iter().map(|i| app.shelf.clips[*i].id.clone()).collect();
    }
    if none {
        app.clips.picked.clear();
    }
    if search {
        ctx.memory_mut(|m| m.request_focus(Id::unique("buscar-clips")));
    }
}

/// Va al último visto, quitando los filtros si lo esconden.
fn to_last(app: &mut App) {
    let last = app.shelf.library.last.clone();
    let Some(clip) = app.shelf.clips.iter().find(|c| c.id == last) else { return };
    let path = clip.path.clone();
    if !order(app).iter().any(|i| app.shelf.clips[*i].path == path) {
        let sort = app.clips.wanted.sort;
        app.clips.wanted = Wanted { sort, ..Wanted::default() };
    }
    app.clips.jump = true;
}

/// Todos, los favoritos y las carpetas. También es donde se sueltan los clips.
fn places(app: &mut App, ui: &mut Ui, skin: &Skin) {
    let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    let (left, right) = line.split_left_right_at_x(line.right() - 130.0);
    let mut inner = ui.new_child(UiBuilder::new().id_salt("sitios").max_rect(left));
    ScrollArea::horizontal()
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .show(&mut inner, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(40.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                for (place, words) in
                    [(Place::All, T::ClipsAll), (Place::Favorites, T::ClipsFavorites)]
                {
                    let on = app.clips.wanted.place == place;
                    let word = widgets::word(ui, words.s(), on, 17.0);
                    if place == Place::Favorites
                        && let Some(ids) = dropped(ui, skin, &word)
                    {
                        let ids = ids.iter().map(String::as_str);
                        let done = app.shelf.library.set_favorite(ids, true);
                        noted(app, done);
                    }
                    if word.clicked() {
                        app.clips.wanted.place = place;
                    }
                }
                for name in app.shelf.library.folders.clone() {
                    folder(app, ui, skin, &name);
                }
                let new = app.clips.naming.as_ref().is_some_and(|n| n.old.is_none());
                if new {
                    naming(app, ui);
                } else {
                    let plus = widgets::icon_button(ui, Icon::Plus, T::FolderNew.s());
                    let ids = dropped(ui, skin, &plus);
                    if plus.clicked() || ids.is_some() {
                        let ids = ids.unwrap_or_default();
                        let text = String::new();
                        app.clips.naming = Some(Naming { old: None, text, ids, fresh: true });
                    }
                }
            });
        });
    let layout = Layout::right_to_left(Align::Center);
    let mut side = ui.new_child(UiBuilder::new().id_salt("abrir").max_rect(right).layout(layout));
    if button(&mut side, T::ClipsFolder.s(), Tone::Quiet).clicked() {
        let folder = app.profile().storage.folder.clone();
        let folder = folder.unwrap_or_else(eklypse_core::paths::Paths::default_clips);
        if folder.is_dir() {
            sys::open(&folder);
        } else {
            app.say(T::ClipsNoFolder.s(), T::ClipsNoFolderHint.s());
        }
    }
    ui.add_space(6.0);
}

/// Una carpeta. La que se está viendo lleva al lado su menú.
fn folder(app: &mut App, ui: &mut Ui, skin: &Skin, name: &str) {
    if app.clips.naming.as_ref().is_some_and(|n| n.old.as_deref() == Some(name)) {
        naming(app, ui);
        return;
    }
    let on = app.clips.wanted.place == Place::Folder(name.into());
    let word = ui.push_id(name, |ui| widgets::word(ui, name, on, 17.0)).inner;
    if let Some(ids) = dropped(ui, skin, &word) {
        put(app, &ids, name);
    }
    if word.clicked() {
        app.clips.wanted.place = Place::Folder(name.into());
    }
    let menu = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        let rename = widgets::entry(ui, T::FolderRename.s(), false).clicked();
        let remove = widgets::entry(ui, T::FolderRemove.s(), false).clicked();
        if rename || remove {
            ui.close();
        }
        (rename, remove)
    };
    let frame = widgets::menu_frame(skin);
    let mut done = Popup::context_menu(&word).width(210.0).frame(frame).show(menu);
    if on {
        let more = widgets::icon_button(ui, Icon::Edit, T::FolderRename.s());
        done = done.or(Popup::menu(&more).width(210.0).frame(frame).show(menu));
    }
    match done.map(|d| d.inner) {
        Some((true, _)) => {
            let (old, text) = (Some(name.to_owned()), name.to_owned());
            app.clips.naming = Some(Naming { old, text, ids: Vec::new(), fresh: true });
        }
        Some((_, true)) => {
            let done = app.shelf.library.remove_folder(name);
            app.tell(T::FolderRemoved.s(), T::FolderRemovedHint.s());
            noted(app, done);
        }
        _ => {}
    }
}

/// La caja con el nombre de una carpeta.
fn naming(app: &mut App, ui: &mut Ui) {
    let Some(mut naming) = app.clips.naming.take() else { return };
    let id = Id::unique("nombre-carpeta");
    let edit = widgets::field(ui, id, &mut naming.text, 190.0, T::FolderName.s());
    if std::mem::take(&mut naming.fresh) {
        edit.request_focus();
        edit.scroll_to_me(None);
    } else if edit.lost_focus() {
        if ui.input(|i| i.key_pressed(Key::Escape)) {
            return;
        }
        let library = &mut app.shelf.library;
        let done = match &naming.old {
            Some(old) => library.rename_folder(old, &naming.text),
            None => library.add_folder(&naming.text),
        };
        match done {
            Ok(name) if name.is_empty() => {}
            Ok(name) => {
                if !naming.ids.is_empty() {
                    put(app, &naming.ids, &name);
                }
                app.clips.wanted.place = Place::Folder(name);
            }
            Err(e) => noted(app, Err(e)),
        }
        return;
    }
    app.clips.naming = Some(naming);
}

/// Los clips que se acaban de soltar aquí. Mientras se llevan encima, lo señala.
fn dropped(ui: &Ui, skin: &Skin, place: &Response) -> Option<Vec<String>> {
    if place.dnd_hover_payload::<Moving>().is_some() {
        let stroke = Stroke::new(2.0, skin.accent);
        ui.painter().rect_stroke(place.rect, 4, stroke, StrokeKind::Inside);
    }
    place.dnd_release_payload::<Moving>().map(|m| m.0.clone())
}

/// Lo que se lleva con el ratón, junto al puntero.
fn carried(ctx: &Context, skin: &Skin) {
    let Some(moving) = DragAndDrop::payload::<Moving>(ctx) else { return };
    let Some(at) = ctx.pointer_latest_pos() else { return };
    let layer = egui::LayerId::new(egui::Order::Tooltip, Id::unique("llevados"));
    let painter = ctx.layer_painter(layer);
    let words = picked_words(moving.0.len());
    let words = painter.layout_no_wrap(words, strong(13.5), skin.on_accent);
    let tag = Rect::from_min_size(at + vec2(14.0, 10.0), words.size() + vec2(20.0, 12.0));
    painter.rect_filled(tag, 4, skin.accent);
    painter.galley(tag.min + vec2(10.0, 6.0), words, skin.on_accent);
    ctx.set_cursor_icon(CursorIcon::Grabbing);
}

fn picked_words(count: usize) -> String {
    if count == 1 { T::PickedOne } else { T::PickedMany }.with(&[&count])
}

fn filters(app: &mut App, ui: &mut Ui) {
    let skin = Skin::of(ui);
    let mut names: Vec<&str> = app.shelf.clips.iter().map(|c| c.game.as_str()).collect();
    names.sort_by_key(|n| fold(n));
    names.dedup();
    let names: Vec<(Option<String>, String)> =
        std::iter::once((None, T::ClipsEveryGame.s().into()))
            .chain(names.into_iter().map(|n| (Some(n.to_owned()), n.to_owned())))
            .collect();
    let wanted = &mut app.clips.wanted;
    if !names.iter().any(|(game, _)| *game == wanted.game) {
        wanted.game = None;
    }
    ui.horizontal(|ui| {
        let gap = 8.0;
        ui.spacing_mut().item_spacing.x = gap;
        let wide = ui.available_width();
        let search = (wide * 0.27).clamp(190.0, 320.0);
        let each = ((wide - search) / 4.0 - gap).min(210.0);
        let id = Id::unique("buscar-clips");
        let edit = widgets::field(ui, id, &mut wanted.words, search, T::ClipsSearch.s());
        let side = Rect::from_center_size(
            pos2(edit.rect.right() - 16.0, edit.rect.center().y),
            vec2(20.0, 20.0),
        );
        if wanted.words.is_empty() {
            icons::paint(ui.painter(), side.shrink(3.0), Icon::Search, skin.faint);
        } else {
            let clear = ui.interact(side, id.with("vaciar"), Sense::click());
            icons::paint(ui.painter(), side.shrink(4.0), Icon::Close, skin.dim);
            if clear.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                wanted.words.clear();
            }
        }
        let shown = wanted.game.clone().unwrap_or_else(|| T::ClipsEveryGame.s().into());
        if let Some(game) = widgets::pick_in(ui, each, &shown, &wanted.game, &names) {
            wanted.game = game;
        }
        let options = [
            (Kind::All, T::ClipsKindAll),
            (Kind::Video, T::ClipsKindVideo),
            (Kind::Shot, T::ClipsKindShot),
        ];
        one_of(ui, each, &mut wanted.kind, &options);
        let options = [
            (Span::Always, T::ClipsAnyDate),
            (Span::Today, T::ClipsToday),
            (Span::Week, T::ClipsWeek),
            (Span::Month, T::ClipsMonth),
            (Span::Year, T::ClipsYear),
        ];
        one_of(ui, each, &mut wanted.span, &options);
        let options = [
            (Sort::Recent, T::SortRecent),
            (Sort::Oldest, T::SortOldest),
            (Sort::Longest, T::SortLongest),
            (Sort::Heaviest, T::SortHeaviest),
            (Sort::Title, T::SortTitle),
        ];
        one_of(ui, each, &mut wanted.sort, &options);
    });
}

fn one_of<V: PartialEq + Copy>(ui: &mut Ui, width: f32, value: &mut V, options: &[(V, T)]) {
    let names: Vec<(V, String)> = options.iter().map(|(v, t)| (*v, t.s().to_owned())).collect();
    let shown = names.iter().find(|o| o.0 == *value).map_or("", |o| &o.1);
    if let Some(chosen) = widgets::pick_in(ui, width, shown, value, &names) {
        *value = chosen;
    }
}

/// Cuántos hay, qué hacer con los elegidos y por dónde queda el último visto.
fn count(app: &mut App, ui: &mut Ui, skin: &Skin, found: &[usize], way: Option<Way>) {
    let clips = &app.shelf.clips;
    // Los que ya no están no cuentan como elegidos.
    app.clips.picked.retain(|id| clips.iter().any(|c| c.id == *id));
    ui.horizontal(|ui| {
        ui.set_height(34.0);
        ui.spacing_mut().item_spacing.x = 4.0;
        if app.clips.picked.is_empty() {
            let bytes: u64 = found.iter().map(|i| app.shelf.clips[*i].bytes).sum();
            let count = if found.len() == 1 { T::ClipsCountOne } else { T::ClipsCount };
            let line = count.with(&[&found.len(), &size(bytes, Lang::current())]);
            text(ui, &line, body(13.5), skin.dim);
            ui.add_space(8.0);
            if app.clips.wanted.narrows() && button(ui, T::ClipsClear.s(), Tone::Quiet).clicked() {
                app.clips.wanted.clear();
            }
        } else {
            with_picked(app, ui, skin);
        }
        // Vale aunque lo escondan los filtros: se quitan al ir.
        if !app.shelf.clips.iter().any(|c| c.id == app.shelf.library.last) {
            return;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let icon = match way {
                Some(Way::Up) => Some(Icon::Up),
                Some(Way::Down) => Some(Icon::DownArrow),
                _ => None,
            };
            let last = widgets::button_icon(ui, T::ClipLast.s(), icon, Tone::Quiet);
            if last.on_hover_text(T::ClipsLast.s()).clicked() {
                to_last(app);
            }
        });
    });
}

fn with_picked(app: &mut App, ui: &mut Ui, skin: &Skin) {
    let clips: Vec<Clip> =
        app.shelf.clips.iter().filter(|c| app.clips.picked.contains(&c.id)).cloned().collect();
    let Some(first) = clips.first() else { return };
    text(ui, &picked_words(clips.len()), strong(14.0), skin.text);
    ui.add_space(6.0);
    let more = button(ui, T::ClipMove.s(), Tone::Plain);
    let menu = Popup::menu(&more).width(220.0).frame(widgets::menu_frame(skin));
    if let Some(done) = menu.show(|ui| folders_menu(app, ui, first)) {
        act(app, &ui.ctx().clone(), first, done.inner);
    }
    let starred = clips.iter().all(|c| app.shelf.is_favorite(c));
    let star = if starred { Icon::StarFull } else { Icon::Star };
    if widgets::icon_button(ui, star, T::ClipStar.s()).clicked() {
        let ids = clips.iter().map(|c| c.id.as_str());
        let done = app.shelf.library.set_favorite(ids, !starred);
        noted(app, done);
    }
    if widgets::icon_button(ui, Icon::Copy, T::ClipCopy.s()).clicked() {
        copy(app, &clips);
    }
    if widgets::icon_button(ui, Icon::Trash, T::ClipTrash.s()).clicked() {
        for clip in &clips {
            if !trash(app, clip) {
                break;
            }
        }
    }
    if button(ui, T::PickedDone.s(), Tone::Quiet).clicked() {
        app.clips.picked.clear();
    }
}

fn empty(app: &mut App, ui: &mut Ui, skin: &Skin) {
    let area = ui.available_rect_before_wrap();
    let center = area.center() - vec2(0.0, 40.0);
    let narrows = app.clips.wanted.narrows();
    let (title, detail) = if app.shelf.clips.is_empty() {
        let hint = match app.profile().hotkeys.save {
            Some(key) => T::HomeEmpty.with(&[&key]),
            None => T::HomeEmptyNoKey.s().into(),
        };
        (T::ClipsEmpty.s(), hint)
    } else if !narrows && matches!(app.clips.wanted.place, Place::Folder(_)) {
        (T::ClipsFolderEmpty.s(), T::ClipsFolderEmptyHint.s().into())
    } else {
        (T::ClipsNoMatch.s(), T::ClipsNoMatchHint.s().into())
    };
    // Una tira en silencio: el sitio donde irá el primer clip.
    let line = Rect::from_center_size(center - vec2(0.0, 38.0), vec2(260.0, 24.0));
    strip::paint(ui.painter(), line, &[], 0.0..0.0, skin.line, skin.line);
    let painter = ui.painter();
    painter.text(center, Align2::CENTER_CENTER, title, strong(20.0), skin.text);
    painter.text(center + vec2(0.0, 28.0), Align2::CENTER_CENTER, detail, body(14.5), skin.dim);
    if narrows && !app.shelf.clips.is_empty() {
        let place = Rect::from_center_size(center + vec2(0.0, 70.0), vec2(160.0, 34.0));
        let builder = UiBuilder::new()
            .id_salt("vaciar")
            .max_rect(place)
            .layout(Layout::centered_and_justified(egui::Direction::TopDown));
        if button(&mut ui.new_child(builder), T::ClipsClear.s(), Tone::Plain).clicked() {
            app.clips.wanted.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn clip(id: &str, game: &str, title: &str, days: i64, seconds: f32, shot: bool) -> Clip {
        let now = Local.with_ymd_and_hms(2026, 12, 31, 20, 0, 0).unwrap();
        Clip {
            id: id.into(),
            path: format!("{id}.mp4").into(),
            game: game.into(),
            game_id: game.into(),
            when: now.timestamp() - days * 86_400,
            modified: 0,
            seconds,
            bytes: (seconds * 100.0) as u64,
            size: (1, 1),
            hevc: false,
            controls: false,
            shot,
            wave: Vec::new(),
            title: title.into(),
        }
    }

    #[test]
    fn filtrar_y_ordenar() {
        let now = Local.with_ymd_and_hms(2026, 12, 31, 21, 0, 0).unwrap();
        let clips = [
            clip("a", "Ciudad Brasa", "", 0, 30.0, false),
            clip("b", "Jardín de Óxido", "El susto", 3, 90.0, false),
            clip("c", "Ciudad Brasa", "Remontada", 20, 15.0, false),
            clip("d", "Ciudad Brasa", "", 400, 0.0, true),
        ];
        let about = |c: &Clip| (c.id == "c", (c.id == "b").then_some("Risas"));
        let find = |wanted: Wanted| -> String {
            let found = wanted.pick(&clips, about, now);
            found.iter().map(|i| clips[*i].id.as_str()).collect()
        };
        let some = Wanted::default;
        assert_eq!(find(some()), "abcd");
        assert_eq!(find(Wanted { place: Place::Favorites, ..some() }), "c");
        assert_eq!(find(Wanted { place: Place::Folder("Risas".into()), ..some() }), "b");
        assert_eq!(find(Wanted { game: Some("Ciudad Brasa".into()), ..some() }), "acd");
        assert_eq!(find(Wanted { kind: Kind::Shot, ..some() }), "d");
        assert_eq!(find(Wanted { span: Span::Today, ..some() }), "a");
        assert_eq!(find(Wanted { span: Span::Week, ..some() }), "ab");
        assert_eq!(find(Wanted { span: Span::Year, ..some() }), "abc");
        // Con título se sigue encontrando por el juego, y por las dos cosas a la vez.
        assert_eq!(find(Wanted { words: "jardin".into(), ..some() }), "b");
        assert_eq!(find(Wanted { words: "BRASA remon".into(), ..some() }), "c");
        assert_eq!(find(Wanted { words: "risas".into(), ..some() }), "b");
        assert_eq!(find(Wanted { sort: Sort::Longest, ..some() }), "bacd");
        assert_eq!(find(Wanted { sort: Sort::Oldest, ..some() }), "dcba");
        assert_eq!(find(Wanted { sort: Sort::Title, ..some() }), "adbc");
    }
}
