//! Ver un clip y quedarse con el trozo bueno.
//!
//! Recortar no vuelve a comprimir: se copian los datos tal cual, así que es
//! instantáneo y no pierde calidad. A cambio, el inicio se ajusta al medio
//! segundo más cercano, que es donde hay una imagen completa. Si se cambia el
//! volumen, solo se rehace el sonido.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::thread;

use egui::{
    Align, Align2, Color32, Context, CursorIcon, Id, Key, Layout, Popup, PopupCloseBehavior, Rect,
    Response, Sense, Stroke, TextureHandle, TextureId, TextureOptions, Ui, UiBuilder, Vec2,
    ViewportCommand, pos2, vec2,
};
use eklypse_core::clip::{Levels, decimal, duration, free_path, size, when};
use eklypse_core::i18n::{Lang, T};
use eklypse_core::library::Origin;
use eklypse_core::recovery::{Full, rename as move_file};
use eklypse_mp4::Movie;

use crate::app::{App, Page};
use crate::icons::{self, Icon};
use crate::pages::clips;
use crate::player::Player;
use crate::shelf::{Clip, Picture};
use crate::skin::{Skin, body, mix, strong};
use crate::sounds::{Mixer, Sound};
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
    saving: Option<Saving>,
    /// La versión completa de este recorte, si aún se puede recuperar.
    pub full_version: Option<Full>,
    sound: Sound,
    /// Lo que tiene pista propia. `None` si no se puede cambiar cómo suena.
    voices: Option<Vec<String>>,
    levels: Levels,
    /// Lo que suena cuando el reproductor solo no basta.
    mixer: Option<Box<dyn Mixer>>,
}

/// Un guardado en marcha.
struct Saving {
    /// El archivo nuevo y dónde empieza de verdad dentro de este clip.
    done: Receiver<io::Result<(PathBuf, f32)>>,
    /// Va a ocupar el sitio de este clip.
    replace: bool,
}

impl Editor {
    pub fn open(ctx: &Context, clip: Clip, sound: Sound) -> Self {
        let movie = File::open(&clip.path).and_then(|f| Movie::read(&mut BufReader::new(f)));
        let movie = movie.ok().filter(|_| !clip.shot);
        let keys = movie.as_ref().map(|m| m.keys().iter().map(|k| *k as f32).collect());
        let voices = movie.and_then(|m| (sound.voices)(&m.tracks, &m.tags.tool));
        let plays = !clip.shot && clip.path.is_file();
        let player = plays.then(|| Player::open(&clip.path, ctx));
        let mute = matches!(player, Some(Err(_)));
        if let Some(Err(e)) = &player {
            log::warn!("no se pudo abrir el reproductor: {e}");
        }
        Self {
            name: clip.title.clone(),
            keys: keys.unwrap_or_default(),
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
            saving: None,
            full_version: None,
            sound,
            levels: Levels::new(voices.as_ref().map_or(0, Vec::len)),
            voices,
            mixer: None,
            clip,
        }
    }

    /// Uno a medio recortar y sin archivo detrás, para la demostración.
    pub fn staged(ctx: &Context, clip: Clip, sound: Sound) -> Self {
        let (from, to, head) = (clip.seconds * 0.24, clip.seconds * 0.63, clip.seconds * 0.41);
        Self { from, to, head, ..Self::open(ctx, clip, sound) }
    }

    /// Uno que ya se recortó, también para la demostración.
    pub fn cut_before(ctx: &Context, clip: Clip, sound: Sound) -> Self {
        let full = Full {
            id: "demo".into(),
            file: PathBuf::new(),
            name: String::new(),
            by: clip.id.clone(),
            since: chrono::Utc::now().timestamp(),
        };
        Self { full_version: Some(full), ..Self::open(ctx, clip, sound) }
    }

    /// Abre la mesa de mezclas con algo ya movido, para la demostración.
    pub fn show_mixer(&mut self, ctx: &Context) {
        self.voices = (self.sound.voices)(&[], "");
        self.levels = Levels { whole: 1.0, tracks: vec![1.0, 1.4, 0.35] };
        Popup::open_id(ctx, mixer_id());
    }

    pub fn saving(&self) -> bool {
        self.saving.is_some()
    }

    /// Hay algo que guardar.
    fn changed(&self) -> bool {
        self.trimmed() || self.levels.changed()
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

    /// Pone el volumen con el que se oye. Mientras basta con el del reproductor, no hay
    /// nada más en marcha.
    fn tune(&mut self, listen: f32) {
        let Some(player) = &self.player else { return };
        let volume = self.levels.whole * listen;
        if !self.levels.uneven() && volume <= 1.0 {
            self.mixer = None;
            player.set_volume(volume);
            return;
        }
        if self.mixer.is_none() {
            self.mixer = (self.sound.listen)(self.clip.path.clone(), self.levels.clone());
        }
        let Some(mixer) = &self.mixer else { return };
        player.set_volume(0.0);
        mixer.set(&self.levels, listen);
        let going = player.playing() && !player.seeking();
        mixer.follow(going.then(|| f64::from(player.time())));
    }

    /// Guarda lo que se ha dejado, en el sitio de este clip o aparte.
    fn save(&mut self, ctx: &Context, replace: bool) {
        let (input, from, to) = (self.clip.path.clone(), self.from, self.to);
        let output = if replace {
            // Con esta extensión no sale en la biblioteca hasta que ocupe su sitio.
            input.with_extension("nuevo")
        } else {
            let folder = input.parent().unwrap_or(Path::new(""));
            free_path(folder, &format!("{} ({})", self.clip.name(), T::EditorSuffix.s()), "mp4")
        };
        let (outbox, done) = channel();
        let (ctx, remix, levels) = (ctx.clone(), self.sound.remix, self.levels.clone());
        thread::spawn(move || {
            let saved = remix(&input, &output, f64::from(from), f64::from(to), &levels);
            let _ = outbox.send(saved.map(|from| (output, from as f32)));
            ctx.request_repaint();
        });
        self.saving = Some(Saving { done, replace });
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
    finish(app, &ctx, &mut editor);

    let [before, after] = neighbours(app, &editor.clip);
    let mut next = Next::Stay;
    if !ctx.text_edit_focused() && !Popup::is_any_open(&ctx) {
        next = keys(&mut editor, &ctx, before, after);
        volume_keys(app, &ctx);
    }
    editor.follow(&ctx);
    let library = &app.shelf.library;
    editor.tune(if library.hush { 0.0 } else { library.volume });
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
        // Irse a medias dejaría el guardado sin terminar.
        _ if editor.saving() => app.editor = Some(editor),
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

fn finish(app: &mut App, ctx: &Context, editor: &mut Editor) {
    let Some(saving) = &editor.saving else { return };
    let Ok(result) = saving.done.try_recv() else { return };
    let replace = saving.replace;
    editor.saving = None;
    let saved = result.and_then(|(path, from)| {
        if replace {
            swap(app, ctx, editor, &path, from)
        } else {
            copied(app, ctx, editor, &path, from)
        }
    });
    match saved {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::StorageFull => {
            let (what, fix) = eklypse_core::protocol::Problem::DiskFull.explain();
            app.say(what, fix);
        }
        Err(e) => app.say(T::EditorFailed.s(), e.to_string()),
    }
}

/// De qué trozo de qué clip completo sale uno nuevo que empieza ahí dentro del que se ve. Y
/// la versión completa, si está apartada.
fn origin_of(app: &App, old: &Clip, new: &Clip, from: f32) -> (Origin, Option<Full>) {
    let to = from + new.seconds;
    let known = app.shelf.library.origin(&old.id);
    match known.and_then(|o| Some((o, app.recovery().find(&o.id)?))) {
        Some((origin, full)) => (origin.inner(from, to), Some(full)),
        None => (Origin::new(&old.id, from, to), None),
    }
}

/// Se ha guardado aparte: se enseña la copia.
fn copied(
    app: &mut App,
    ctx: &Context,
    editor: &mut Editor,
    path: &Path,
    from: f32,
) -> io::Result<()> {
    let new = Clip::read(path)?;
    let (origin, _) = origin_of(app, &editor.clip, &new, from);
    app.shelf.inherit(&editor.clip.id, &new, origin);
    show_clip(app, ctx, editor, path)?;
    app.tell(T::EditorCopied.s(), T::EditorCopiedHint.s());
    Ok(())
}

/// El archivo nuevo ocupa el sitio del clip, y el clip se aparta.
fn swap(
    app: &mut App,
    ctx: &Context,
    editor: &mut Editor,
    fresh: &Path,
    from: f32,
) -> io::Result<()> {
    let old = editor.clip.clone();
    let place = || -> io::Result<(Clip, Origin)> {
        let new = Clip::read(fresh)?;
        let (origin, full) = origin_of(app, &old, &new, from);
        let (recovery, now) = (app.recovery(), chrono::Utc::now().timestamp());
        if full.is_none() && app.model.settings.recover {
            let full = recovery.keep(&old.path, &old.id, &new.id, now)?;
            if let Err(e) = move_file(fresh, &old.path) {
                // Como si no hubiera pasado nada.
                recovery.restore(&full, &old.path)?;
                return Err(e);
            }
        } else {
            // Lo que se quita ya está entero en la versión completa, o no se quiere guardar.
            replace(&old, fresh, |path| move_file(path, &old.path))?;
            if let Some(full) = full {
                recovery.renew(&full, &new.id, now)?;
            }
        }
        Ok((new, origin))
    };
    // Windows no deja mover un archivo abierto.
    (editor.player, editor.mixer) = (None, None);
    match place() {
        Ok((new, origin)) => {
            if let Err(e) = app.shelf.library.succeed(&old.id, &new.id, Some(origin)) {
                log::warn!("el clip guardado pierde su título: {e}");
            }
            app.shelf.forget(&Picture::Frame(old.path.clone()));
            show_clip(app, ctx, editor, &old.path)?;
            let recover = editor.full_version.is_some();
            let hint = if recover { T::EditorSavedFull } else { T::EditorSavedBin };
            app.tell(T::EditorSaved.s(), hint.s());
            Ok(())
        }
        Err(e) => {
            if old.path.is_file() {
                let _ = std::fs::remove_file(fresh);
            }
            reopen(app, ctx, editor);
            Err(e)
        }
    }
}

#[cfg(not(test))]
use sys::trash;

/// Las pruebas no dejan nada en la papelera de nadie.
#[cfg(test)]
fn trash(file: &Path) -> io::Result<()> {
    std::fs::remove_file(file)
}

/// Aparta un clip, pone otro en su sitio con `put` y, solo si ha ido bien, tira el primero a
/// la papelera de Windows.
fn replace(old: &Clip, fresh: &Path, put: impl Fn(&Path) -> io::Result<()>) -> io::Result<()> {
    let folder = old.path.parent().unwrap_or(Path::new(""));
    let aside = free_path(folder, &format!("{} ({})", old.name(), T::EditorBefore.s()), "mp4");
    move_file(&old.path, &aside)?;
    if let Err(e) = put(fresh) {
        move_file(&aside, &old.path)?;
        return Err(e);
    }
    // Si no se puede tirar, queda como un clip más: nunca se pierde.
    if let Err(e) = trash(&aside) {
        log::warn!("el clip de antes se queda junto al nuevo: {e}");
    }
    Ok(())
}

/// Vuelve a poner la versión completa de un recorte en la biblioteca.
fn recover(app: &mut App, ctx: &Context, editor: &mut Editor, full: &Full) {
    let old = editor.clip.clone();
    let marks = app.shelf.library.origin(&old.id).map(Origin::seconds);
    (editor.player, editor.mixer) = (None, None);
    let recovery = app.recovery();
    let folder = old.path.parent().unwrap_or(Path::new("")).to_owned();
    let replaces = full.by == old.id;
    let back = || -> io::Result<PathBuf> {
        if !replaces {
            // Esto es una copia aparte: no estorba.
            let path = free_path(&folder, &full.name, "mp4");
            return recovery.restore(full, &path).map(|()| path);
        }
        replace(&old, &full.file, |_| recovery.restore(full, &old.path))?;
        Ok(old.path.clone())
    };
    match back() {
        Ok(path) => {
            if replaces {
                if let Err(e) = app.shelf.library.succeed(&old.id, &full.id, None) {
                    log::warn!("el clip recuperado pierde su título: {e}");
                }
                app.shelf.forget(&Picture::Frame(path.clone()));
            }
            if let Err(e) = show_clip(app, ctx, editor, &path) {
                app.say(T::EditorRecoverFailed.s(), e.to_string());
                return;
            }
            if let Some((from, to)) = marks {
                editor.to = to.clamp(SHORTEST, editor.clip.seconds.max(SHORTEST));
                editor.from = editor.snap(from);
                editor.seek(editor.from);
            }
            let hint = if replaces { T::EditorRecoveredHint } else { T::EditorRecoveredCopy };
            app.tell(T::EditorRecovered.s(), hint.s());
        }
        Err(e) => {
            reopen(app, ctx, editor);
            app.say(T::EditorRecoverFailed.s(), e.to_string());
        }
    }
}

/// Pasa a enseñar otro archivo sin salir del visor.
fn show_clip(app: &mut App, ctx: &Context, editor: &mut Editor, path: &Path) -> io::Result<()> {
    app.shelf.rescan();
    let clip = app.shelf.read(path)?;
    app.shelf.library.last.clone_from(&clip.id);
    let full = editor.full;
    *editor = app.edit(ctx, clip);
    editor.full = full;
    Ok(())
}

/// Vuelve a abrir el mismo clip, con todo como estaba.
fn reopen(app: &App, ctx: &Context, editor: &mut Editor) {
    let (head, from, to, stop) = (editor.head, editor.from, editor.to, editor.stop);
    let (levels, full) = (editor.levels.clone(), editor.full);
    let fresh = app.edit(ctx, editor.clip.clone());
    *editor = Editor { from, to, stop, levels, full, ..fresh };
    editor.seek(head);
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

/// El volumen con el que se ven los clips, desde el teclado.
fn volume_keys(app: &mut App, ctx: &Context) {
    let library = &mut app.shelf.library;
    let (steps, mute) = ctx.input(|i| {
        let steps = i.num_presses(Key::ArrowUp) as f32 - i.num_presses(Key::ArrowDown) as f32;
        (steps, i.key_pressed(Key::M))
    });
    library.hush ^= mute;
    if steps != 0.0 {
        library.hush = false;
        library.volume = (library.volume + steps * 0.05).clamp(0.0, 1.0);
    }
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
    transport(app, ui, editor, bar, [skin.text, skin.dim], inks);
    if editor.clip.shot {
        return go;
    }
    let track =
        Rect::from_min_size(pos2(area.left(), bar.bottom() + 16.0), vec2(area.width(), 52.0));
    timeline(ui, editor, track);
    let builder = UiBuilder::new()
        .id_salt("mandos")
        .max_rect(Rect::from_min_max(pos2(area.left(), track.bottom() + 12.0), area.max));
    controls(app, &mut ui.new_child(builder), editor);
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
    transport(app, ui, editor, bar, [white, gray], [unlit, white, white]);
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

/// Largo del deslizador del volumen.
const KNOB: f32 = 76.0;

/// Reproducir, moverse por el clip, el volumen y la pantalla completa.
fn transport(
    app: &mut App,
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
        button.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(tip.s())
    };
    let place = Rect::from_min_size(pos2(bar.right() - side.x, bar.top()), side);
    let (icon, tip) =
        if editor.full { (Icon::FullExit, T::ViewerFullExit) } else { (Icon::Full, T::ViewerFull) };
    if tool(ui, place, icon, tip).clicked() {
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
        if tool(ui, Rect::from_min_size(bar.min, side), icon, T::EditorPlayTip).clicked() {
            editor.play();
        }
    }
    let mut place = place;
    if editor.voices.is_some() && !editor.full {
        place = place.translate(vec2(-side.x, 0.0));
        let button = tool(ui, place, Icon::Mixer, T::VolumeClip);
        if editor.levels.changed() {
            ui.painter().circle_filled(place.right_top() + vec2(-8.0, 9.0), 2.5, skin.corona);
        }
        mixer(app, &button, editor);
    }
    if !editor.mute {
        let library = &mut app.shelf.library;
        let line = Rect::from_min_size(
            pos2(place.left() - KNOB - 12.0, bar.top() + 8.0),
            vec2(KNOB, bar.height() - 16.0),
        );
        let shown = if library.hush { 0.0 } else { library.volume };
        if let Some(volume) = widgets::scrubber(ui, Id::unique("volumen"), line, shown, inks) {
            (library.volume, library.hush) = (volume, false);
        }
        ui.interact(line, Id::unique("volumen-ayuda"), Sense::hover())
            .on_hover_text(T::VolumeListen.s());
        place = Rect::from_min_size(pos2(line.left() - side.x - 4.0, bar.top()), side);
        let icon = if shown > 0.0 { Icon::Speaker } else { Icon::SpeakerOff };
        if tool(ui, place, icon, T::VolumeMute).clicked() {
            library.hush = shown > 0.0;
            if !library.hush && library.volume == 0.0 {
                library.volume = 1.0;
            }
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

fn mixer_id() -> Id {
    Id::unique("mezcla")
}

/// Cómo suena el clip, entero y por pistas.
fn mixer(app: &mut App, anchor: &Response, editor: &mut Editor) {
    let skin = Skin::get(&anchor.ctx);
    let popup = Popup::menu(anchor)
        .id(mixer_id())
        .align(egui::RectAlign::TOP_END)
        .width(400.0)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(widgets::menu_frame(&skin).inner_margin(16));
    popup.show(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        text(ui, T::VolumeClip.s(), strong(16.0), skin.text);
        text(ui, T::VolumeHint.s(), body(13.0), skin.dim);
        ui.add_space(6.0);
        let level = |ui: &mut Ui, name: &str, value: &mut f32| {
            ui.horizontal(|ui| {
                let size = vec2(118.0, widgets::HEIGHT);
                ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(size.x);
                    widgets::clipped(ui, name, body(14.5), skin.text);
                });
                widgets::slider(ui, value, 0.0..=Levels::MAX, 0.05, widgets::percent);
            });
        };
        level(ui, T::VolumeWhole.s(), &mut editor.levels.whole);
        let voices = editor.voices.as_deref().unwrap_or_default();
        if voices.is_empty() {
            ui.add_space(4.0);
            text(ui, T::VolumeOneTrack.s(), body(13.0), skin.dim);
            if !app.profile().audio.separate
                && button(ui, T::VolumeSplit.s(), Tone::Quiet).clicked()
            {
                let mut profile = app.profile().clone();
                profile.audio.separate = true;
                app.put_profile(&ui.ctx().clone(), profile);
            }
        } else {
            let by_track = &mut app.shelf.library.by_track;
            ui.horizontal(|ui| {
                text(ui, T::VolumeTracks.s(), body(14.5), skin.dim);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::toggle(ui, by_track);
                });
            });
            if *by_track {
                for (i, name) in voices.iter().enumerate() {
                    ui.push_id(i, |ui| level(ui, name, &mut editor.levels.tracks[i]));
                }
                text(ui, T::VolumeOff.s(), body(13.0), skin.faint);
            }
        }
        if editor.levels.changed() {
            ui.add_space(4.0);
            if button(ui, T::VolumeReset.s(), Tone::Quiet).clicked() {
                editor.levels = Levels::new(editor.levels.tracks.len());
            }
        }
    });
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
        let renamed = editor.name.trim() != editor.clip.title;
        if edit.lost_focus() && renamed && !editor.saving() {
            rename(app, &ctx, editor);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if icon_button(ui, Icon::Trash, T::ClipTrash.s()).clicked() && !editor.saving() {
                (editor.player, editor.mixer) = (None, None);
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
    (editor.player, editor.mixer) = (None, None);
    match app.shelf.set_title(&editor.clip, &editor.name) {
        Ok(path) => {
            editor.clip.path = path;
            editor.clip.title = editor.name.trim().to_owned();
        }
        Err(e) => app.say(T::EditorRenameFailed.s(), e.to_string()),
    }
    reopen(app, ctx, editor);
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

fn controls(app: &mut App, ui: &mut Ui, editor: &mut Editor) {
    let skin = Skin::of(ui);
    let ctx = ui.ctx().clone();
    let lang = Lang::current();
    let mut wanted = None;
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
            let busy = editor.saving.is_some();
            let changed = editor.changed();
            ui.add_enabled_ui(changed && !busy, |ui| {
                let words = if busy { T::EditorCutting } else { T::EditorSave };
                let recover = app.model.settings.recover;
                let tip = if recover { T::EditorSaveTip } else { T::EditorSaveTipBin };
                if button(ui, words.s(), Tone::Main).on_hover_text(tip.s()).clicked() {
                    editor.save(&ctx, true);
                }
                let copy = button(ui, T::EditorCopy.s(), Tone::Plain);
                if copy.on_hover_text(T::EditorCopyTip.s()).clicked() {
                    editor.save(&ctx, false);
                }
            });
            if editor.trimmed() {
                let left = decimal(f64::from(editor.to - editor.from), 1, lang);
                text(ui, &T::EditorKeeps.with(&[&left]), body(14.0), skin.dim);
            } else if let Some(full) = editor.full_version.as_ref().filter(|_| !changed && !busy) {
                let settings = &app.model.settings;
                let days = full.days_left(settings.recover_for, chrono::Utc::now().timestamp());
                let tip = match days.filter(|_| settings.recover) {
                    None => T::EditorRecoverRestart.s().to_owned(),
                    Some(1) => T::EditorRecoverDay.s().to_owned(),
                    Some(days) => T::EditorRecoverDays.with(&[&days]),
                };
                let button = button(ui, T::EditorRecover.s(), Tone::Plain);
                if button.on_hover_text(tip).clicked() {
                    wanted = Some(full.clone());
                }
            } else if !changed {
                text(ui, T::EditorHint.s(), body(13.5), skin.faint);
            }
        });
    });
    if let Some(full) = wanted {
        recover(app, &ctx, editor, &full);
    }
}

#[cfg(test)]
mod tests {
    use eklypse_core::paths::Paths;
    use eklypse_mp4::{Kind, Sample, Tags, Track, codec};

    use super::*;
    use crate::{Drawing, Link, Options};

    const SOUND: Sound = Sound {
        microphones: Vec::new,
        programs: |_| Vec::new(),
        ear: |_| Box::new(|| None),
        voices: |_, _| None,
        remix: |input, output, from, to, _| eklypse_mp4::trim(input, output, from, to),
        listen: |_, _| None,
    };

    struct Bench {
        root: PathBuf,
        ctx: Context,
        app: App,
        path: PathBuf,
    }

    impl Bench {
        /// Una biblioteca con un clip de 10 s.
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("ek-visor-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(root.join("clips")).unwrap();
            let path = root.join("clips/Jugada.mp4");
            let video = Track {
                kind: Kind::Video,
                name: "Juego".into(),
                timescale: 60_000,
                size: (64, 64),
                entry: codec::avc1(64, 64, &[0x67, 100, 0, 42, 1, 2], &[0x68, 3, 4]),
                samples: (0..600)
                    .map(|i| Sample { size: 30, duration: 1000, shift: 0, sync: i % 30 == 0 })
                    .collect(),
                start: 0,
                delay: 0,
                length: None,
            };
            let date = "2026-12-31T10:20:30".into();
            let tags = Tags { tool: "Eklypse 0.4.0".into(), date, ..Tags::default() };
            let mut file = File::create(&path).unwrap();
            eklypse_mp4::write(&mut file, &[video], &tags, |out, _, i| {
                io::Write::write_all(out, &[i as u8; 30])
            })
            .unwrap();
            drop(file);

            let ctx = Context::default();
            let options = Options {
                paths: Paths::under(&root.join("config")),
                locale: "es-ES".into(),
                sound: SOUND,
                drawing: Drawing { scene: |_, _, _| unreachable!(), pad: || Box::new(|| None) },
                demo: None,
            };
            let link = Link { inbox: channel().1, requests: channel().0 };
            let app = App::new(&ctx, options, link);
            Self { root, ctx, app, path }
        }

        fn open(&self, path: &Path) -> Editor {
            self.app.edit(&self.ctx, self.app.shelf.read(path).unwrap())
        }

        fn save(&mut self, editor: &mut Editor, from: f32, to: f32, replace: bool) {
            (editor.from, editor.to) = (from, to);
            editor.save(&self.ctx, replace);
            for _ in 0..500 {
                finish(&mut self.app, &self.ctx, editor);
                if !editor.saving() {
                    return;
                }
                thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("no termina");
        }

        /// Los archivos de la biblioteca, sin los apartados.
        fn files(&self) -> Vec<String> {
            let mut names: Vec<_> = std::fs::read_dir(self.root.join("clips"))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| !n.starts_with('.'))
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.05
    }

    #[test]
    fn guardar_deja_solo_el_recorte_y_el_completo_vuelve() {
        let mut b = Bench::new("sitio");
        let path = b.path.clone();
        let whole = std::fs::read(&path).unwrap();
        let mut editor = b.open(&path);
        let id = editor.clip.id.clone();
        assert!(editor.full_version.is_none(), "un clip sin recortar no ofrece nada");
        b.app.shelf.library.set_favorite([&*id], true).unwrap();
        b.app.shelf.library.put([&*id], "Top").unwrap();

        b.save(&mut editor, 2.0, 8.0, true);
        assert_eq!(b.files(), ["Jugada.mp4"]);
        assert!(near(editor.clip.seconds, 6.0) && editor.clip.id != id);
        assert!(b.app.shelf.is_favorite(&editor.clip));
        assert_eq!(b.app.shelf.library.folder(&editor.clip.id), Some("Top"));
        assert!(!editor.changed(), "ya no queda nada que guardar");

        // Otro recorte encima: el completo sigue siendo el primero.
        b.save(&mut editor, 1.0, 5.0, true);
        assert_eq!(b.files(), ["Jugada.mp4"]);
        assert!(near(editor.clip.seconds, 4.0));
        // Cerrar y volver a abrir no lo pierde.
        let mut editor = b.open(&path);
        let full = editor.full_version.clone().unwrap();
        assert_eq!(full.id, id);

        recover(&mut b.app, &b.ctx, &mut editor, &full);
        assert_eq!(b.files(), ["Jugada.mp4"]);
        assert_eq!(std::fs::read(&path).unwrap(), whole, "vuelve tal cual");
        assert!(editor.clip.id == id && editor.full_version.is_none());
        assert!(near(editor.from, 3.0) && near(editor.to, 7.0), "{} {}", editor.from, editor.to);
        assert!(b.app.shelf.is_favorite(&editor.clip));
    }

    #[test]
    fn la_copia_no_toca_el_original() {
        let mut b = Bench::new("copia");
        let path = b.path.clone();
        let whole = std::fs::read(&path).unwrap();
        let mut copy = b.open(&path);
        b.save(&mut copy, 2.0, 6.0, false);
        assert_eq!(b.files(), ["Jugada (recorte).mp4", "Jugada.mp4"]);
        assert_eq!(std::fs::read(&path).unwrap(), whole);
        assert!(copy.full_version.is_none(), "el completo está en la biblioteca");

        // Se recorta también el original: desde la copia se puede recuperar, y el recorte
        // de su sitio se queda.
        let mut editor = b.open(&path);
        b.save(&mut editor, 0.0, 5.0, true);
        let copy_path = copy.clip.path.clone();
        let mut copy = b.open(&copy_path);
        let full = copy.full_version.clone().unwrap();
        recover(&mut b.app, &b.ctx, &mut copy, &full);
        assert_eq!(b.files(), ["Jugada (2).mp4", "Jugada (recorte).mp4", "Jugada.mp4"]);
        assert_eq!(std::fs::read(b.root.join("clips/Jugada (2).mp4")).unwrap(), whole);
        assert!(b.open(&path).full_version.is_none());
    }

    #[test]
    fn sin_recuperacion_no_queda_nada_apartado() {
        let mut b = Bench::new("apagado");
        b.app.model.settings.recover = false;
        let path = b.path.clone();
        let mut editor = b.open(&path);
        b.save(&mut editor, 2.0, 8.0, true);
        assert!(near(editor.clip.seconds, 6.0) && editor.full_version.is_none());
        assert_eq!(b.files(), ["Jugada.mp4"]);
        assert!(!b.root.join("clips").join(eklypse_core::recovery::FOLDER).exists());
    }

    #[test]
    fn si_falla_todo_sigue_como_estaba() {
        let mut b = Bench::new("fallo");
        let path = b.path.clone();
        let whole = std::fs::read(&path).unwrap();
        let mut editor = b.open(&path);
        // Un archivo donde tendría que ir la carpeta de los apartados.
        std::fs::write(b.root.join("clips").join(eklypse_core::recovery::FOLDER), "").unwrap();
        b.save(&mut editor, 2.0, 8.0, true);
        assert_eq!(b.files(), ["Jugada.mp4"]);
        assert_eq!(std::fs::read(&path).unwrap(), whole);
        assert!(editor.from == 2.0 && editor.to == 8.0, "las marcas siguen puestas");
    }
}
