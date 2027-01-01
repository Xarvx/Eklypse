//! Estado de la ventana, barra de título y reparto entre páginas.

use std::path::PathBuf;

use egui::{
    Align, CentralPanel, Context, CursorIcon, Frame, Id, Layout, Rect, ResizeDirection, Sense, Ui,
    UiBuilder, Vec2, ViewportCommand, pos2, vec2,
};
use eklypse_core::i18n::T;
use eklypse_core::news::{self, Tip};
use eklypse_core::palette::CoverColors;
use eklypse_core::paths::Paths;
use eklypse_core::profile::MotionKind;
use eklypse_core::protocol::{Event, Notice, Problem, Request, Snapshot};
use eklypse_core::recovery::Recovery;
use eklypse_core::{Game, Profile, Rgb, Settings};

use crate::icons::{self, Icon};
use crate::pages::{clips, credits, editor, games, home, profiles, settings};
use crate::preview::Preview;
use crate::shelf::{Clip, Picture, Shelf};
use crate::skin::{Atmosphere, Once, Skin, body, mix, settle, strong};
use crate::sounds::Sounds;
use crate::update::{Stage, Updater};
use crate::widgets::{self, Tone};
use crate::{Demo, Link, Options, demo, dial, ribbon, sys};

const TITLE_BAR: f32 = 48.0;
/// Espera antes de enviar un ajuste, para no escribir el disco en cada píxel de
/// una barra que se arrastra.
const SETTLE: f64 = 0.35;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Clips,
    Games,
    Profiles,
    Settings,
    Credits,
}

impl Page {
    fn from_name(name: &str) -> Self {
        match name {
            "clips" | "editor" | "mixer" | "recover" | "full" | "folder" | "picked" | "shot" => {
                Self::Clips
            }
            "games" => Self::Games,
            "profiles" => Self::Profiles,
            "credits" => Self::Credits,
            _ if settings::Tab::from_name(name).is_some() => Self::Settings,
            _ => Self::Home,
        }
    }
}

pub struct App {
    pub model: Snapshot,
    pub paths: Paths,
    pub page: Page,
    pub shelf: Shelf,
    pub air: Atmosphere,
    pub system_accent: Option<Rgb>,
    pub home: home::State,
    pub clips: clips::State,
    pub editor: Option<editor::Editor>,
    pub games: games::State,
    pub profiles: profiles::State,
    pub settings: settings::State,
    pub sounds: Sounds,
    pub preview: Preview,
    pub updater: Updater,
    /// El consejo de esta vez.
    pub tip: Option<Tip>,
    /// Se están enseñando las novedades.
    pub news: bool,
    link: Link,
    locale: String,
    loaded: bool,
    /// Perfil retocado que aún no se ha enviado, y cuándo fue el último cambio.
    pending: Option<(Profile, f64)>,
    notice: Option<Told>,
    entered: Once,
    demo: Option<Demo>,
}

impl App {
    pub fn new(ctx: &Context, options: Options, link: Link) -> Self {
        let look = Profile::default().look;
        let accent = sys::accent();
        let air = Atmosphere::derive(&look, None, None, accent);
        let air = Atmosphere::new(air, sys::animations());
        let shelf = Shelf::new(ctx, &options.paths);
        let page = options.demo.as_ref().map_or(Page::Home, |d| Page::from_name(&d.page));
        let mut app = Self {
            model: Snapshot::default(),
            paths: options.paths,
            page,
            shelf,
            air,
            system_accent: accent,
            home: home::State::default(),
            clips: clips::State::default(),
            editor: None,
            games: games::State::default(),
            profiles: profiles::State::default(),
            settings: settings::State::default(),
            sounds: Sounds::new(if options.demo.is_some() { demo::SOUND } else { options.sound }),
            preview: Preview::new(options.drawing),
            updater: Updater::default(),
            tip: None,
            news: false,
            link,
            locale: options.demo.as_ref().and_then(|d| d.locale.clone()).unwrap_or(options.locale),
            loaded: false,
            pending: None,
            notice: None,
            entered: Once::default(),
            demo: options.demo,
        };
        if app.demo.is_some() {
            demo::furnish(ctx, &mut app);
        }
        app
    }

    pub fn send(&self, request: Request) {
        let _ = self.link.requests.send(request);
    }

    pub fn go(&mut self, ctx: &Context, page: Page) {
        // Irse a medias dejaría el guardado sin terminar.
        if self.editor.as_ref().is_some_and(editor::Editor::saving) {
            return;
        }
        if self.page != page || self.editor.is_some() {
            self.page = page;
            self.editor = None;
            self.entered = Once::start(ctx, self.air.seconds(MotionKind::Interface, 0.2));
        }
    }

    /// Abre un clip y lo apunta como el último visto.
    pub fn watch_clip(&mut self, ctx: &Context, clip: Clip) {
        self.shelf.library.last.clone_from(&clip.id);
        self.editor = Some(self.edit(ctx, clip));
    }

    /// Prepara un clip para verlo, y mira si se puede recuperar su versión completa.
    pub fn edit(&self, ctx: &Context, clip: Clip) -> editor::Editor {
        let origin = self.shelf.library.origin(&clip.id);
        let full = origin.and_then(|o| self.recovery().find(&o.id));
        let mut editor = editor::Editor::open(ctx, clip, self.sounds.source());
        editor.full_version = full;
        editor
    }

    pub fn recovery(&self) -> Recovery {
        Recovery::new(&self.paths.config)
    }

    /// Pregunta por otra carpeta con clips y la suma a las que se miran.
    pub fn add_folder(&mut self) {
        let dialog = rfd::FileDialog::new().set_title(T::StoreMoreAdd.s());
        let Some(folder) = dialog.pick_folder() else { return };
        if !self.folders().contains(&folder) {
            let mut settings = self.model.settings.clone();
            settings.more_folders.push(folder);
            self.put_settings(settings);
            self.watch_folders();
        }
    }

    /// Se asegura de que se miran todas las carpetas que tocan.
    pub fn watch_folders(&mut self) {
        let folders = self.folders();
        if self.demo.is_none() && !self.shelf.watches(&folders) {
            self.shelf.scan(folders);
        }
    }

    /// El perfil en uso.
    pub fn profile(&self) -> &Profile {
        static FALLBACK: std::sync::OnceLock<Profile> = std::sync::OnceLock::new();
        let id = &self.model.settings.active_profile;
        self.model
            .profiles
            .iter()
            .find(|p| p.id == *id)
            .or(self.model.profiles.first())
            .unwrap_or_else(|| FALLBACK.get_or_init(Profile::default))
    }

    /// Cambia un perfil: se ve al momento y se guarda cuando deje de moverse.
    pub fn put_profile(&mut self, ctx: &Context, profile: Profile) {
        if self.pending.as_ref().is_some_and(|(p, _)| p.id != profile.id) {
            self.flush();
        }
        match self.model.profiles.iter_mut().find(|p| p.id == profile.id) {
            Some(slot) => slot.clone_from(&profile),
            None => self.model.profiles.push(profile.clone()),
        }
        self.pending = Some((profile, ctx.input(|i| i.time)));
        crate::skin::wake(ctx, SETTLE as f32 + 0.05);
    }

    pub fn put_settings(&mut self, settings: Settings) {
        self.model.settings = settings.clone();
        self.send(Request::PutSettings(Box::new(settings)));
    }

    /// Algo ha salido bien. Se quita solo.
    pub fn tell(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.notice = Some(Told { until: Some(None), ..Told::new(title, detail) });
    }

    /// Algo ha ido mal. Se queda hasta que se lea.
    pub fn say(&mut self, title: impl Into<String>, detail: impl Into<String>) {
        self.notice = Some(Told::new(title, detail));
    }

    fn flush(&mut self) {
        if let Some((profile, _)) = self.pending.take() {
            self.send(Request::PutProfile(Box::new(profile)));
        }
    }

    /// Carpetas en las que cualquier perfil guarda clips.
    fn folders(&self) -> Vec<PathBuf> {
        let mut folders: Vec<PathBuf> = self
            .model
            .profiles
            .iter()
            .map(|p| p.storage.folder.clone().unwrap_or_else(Paths::default_clips))
            .chain(self.model.settings.more_folders.iter().cloned())
            .collect();
        folders.sort();
        folders.dedup();
        folders
    }

    fn receive(&mut self, ctx: &Context) {
        while let Ok(event) = self.link.inbox.try_recv() {
            match event {
                Event::Snapshot(snapshot) => {
                    self.model = *snapshot;
                    if let Some((mine, _)) = &self.pending
                        && let Some(slot) = self.model.profiles.iter_mut().find(|p| p.id == mine.id)
                    {
                        slot.clone_from(mine);
                    }
                    self.model.settings.language.apply(&self.locale);
                    let folders = self.folders();
                    if self.demo.is_none() && (!self.loaded || !self.shelf.watches(&folders)) {
                        self.shelf.scan(folders);
                    }
                    if !self.loaded {
                        self.greet(ctx);
                    }
                    self.loaded = true;
                }
                Event::Status(status) => {
                    self.home.tick(&self.model.status, &status);
                    self.model.status = *status;
                }
                Event::Saved(clip) => {
                    let lasts = self.air.seconds(MotionKind::Eclipse, 1.25);
                    if self.page == Page::Home && self.editor.is_none() && !clip.recording {
                        self.home.launch(ctx, lasts);
                    }
                    if self.demo.is_none() {
                        self.shelf.rescan();
                    }
                }
                Event::Notice(notice) => {
                    if notice == Notice::Problem(Problem::NoUpdate) {
                        self.updater.stage = Stage::Idle;
                    }
                    self.notice = notice_text(&notice);
                }
                Event::Focus => {
                    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                    ctx.send_viewport_cmd(ViewportCommand::Focus);
                }
            }
        }
    }

    /// Al abrirse la ventana: novedades, un consejo y mirar si hay otra versión.
    fn greet(&mut self, ctx: &Context) {
        if self.demo.is_none() {
            let (recovery, settings) = (self.recovery(), self.model.settings.clone());
            std::thread::spawn(move || {
                recovery.sweep(&settings, false, chrono::Utc::now().timestamp())
            });
        }
        self.news = self.model.settings.news;
        self.tip = Tip::next(&self.model.settings);
        if self.demo.is_none() && self.model.settings.updates {
            self.updater.look(ctx, false);
        }
    }

    fn update(&mut self) {
        let ready = self.updater.poll();
        if std::mem::take(&mut self.updater.asked) {
            match self.updater.stage {
                Stage::Newest => self.tell(T::GenUpdateNone.with(&[&news::VERSION]), ""),
                Stage::Offline => self.say(T::UpdateFailed.s(), T::UpdateOffline.s()),
                // Aún no se sabe.
                Stage::Looking => self.updater.asked = true,
                _ => {}
            }
        }
        if !ready {
            return;
        }
        if self.model.status.buffer.recording.is_some() {
            self.updater.stage = Stage::Idle;
            self.say(T::UpdateFailed.s(), T::UpdateBusy.s());
            return;
        }
        self.flush();
        self.send(Request::Update);
    }

    /// Colores del juego que se está mirando, si hay alguno.
    fn looked(&self) -> Option<CoverColors> {
        let game = match (&self.editor, self.page) {
            (Some(editor), _) => self.game(&editor.clip.game_id),
            (None, Page::Games) => self.games.chosen.as_deref().and_then(|id| self.game(id)),
            _ => None,
        };
        game.and_then(|g| g.colors)
    }

    /// Los colores que mandan ahora: los de lo que se mira o los del juego que corre.
    pub fn tint(&self) -> Option<CoverColors> {
        self.looked().or_else(|| self.model.status.game.as_ref().and_then(|g| g.colors))
    }

    pub fn demo_page(&self) -> String {
        self.demo.as_ref().map(|d| d.page.clone()).unwrap_or_default()
    }

    pub fn game(&self, id: &str) -> Option<&Game> {
        self.model.games.iter().find(|g| g.id == id)
    }
}

/// Lo que se cuenta al pie de la ventana.
#[derive(Clone)]
struct Told {
    title: String,
    detail: String,
    /// Las buenas noticias se van solas; la hora se fija al enseñarlas.
    until: Option<Option<f64>>,
}

impl Told {
    fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self { title: title.into(), detail: detail.into(), until: None }
    }
}

fn notice_text(notice: &Notice) -> Option<Told> {
    match notice {
        Notice::Problem(problem) => {
            let (what, fix) = problem.explain();
            Some(Told::new(what, fix))
        }
        Notice::HotkeysTaken(keys) => {
            let hint = format!("{}. {}", keys.join(", "), T::ProblemHotkeyHint.s());
            Some(Told::new(T::ProblemHotkey.s(), hint))
        }
        // Se ve en la barra de título.
        Notice::ProfileActivated(_) => None,
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &Context, input: &mut egui::RawInput) {
        // Una película no va al ritmo del equipo, sino a 60 por segundo exactos.
        if self.demo.as_ref().is_some_and(|d| d.film.is_some()) {
            demo::direct(ctx, self.page, input);
        }
    }

    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.receive(ctx);
        if let Some(demo) = self.demo.clone().filter(|d| d.film.is_some()) {
            demo::film(ctx, self, &demo);
        }
        self.shelf.poll(ctx);
        self.update();
        if let Some(colors) = self.looked()
            && self.model.settings.last_colors != Some(colors)
        {
            self.model.settings.last_colors = Some(colors);
            self.send(Request::Seen(colors));
        }
        let now = ctx.input(|i| i.time);
        if let Some((_, changed)) = &self.pending {
            if now - changed >= SETTLE {
                self.flush();
            } else {
                crate::skin::wake(ctx, SETTLE as f32);
            }
        }
        // Al volver a la ventana puede haber clips nuevos o borrados por fuera.
        if self.demo.is_none()
            && ctx.input(|i| i.events.contains(&egui::Event::WindowFocused(true)))
        {
            self.shelf.rescan();
            self.system_accent = sys::accent();
            self.air.system = sys::animations();
        }
        // El micrófono no se queda abierto al irse a otra parte, ni se sigue mirando el mando.
        let settings = self.page == Page::Settings && self.editor.is_none();
        if !settings || self.settings.tab != settings::Tab::Sound {
            self.sounds.test = None;
        }
        if !settings || self.settings.tab != settings::Tab::Controls {
            self.preview.close();
        }
        let profile = self.profile();
        let (look, motion) = (profile.look.clone(), profile.motion.clone());
        let last = self.model.settings.last_colors;
        let theme = Atmosphere::derive(&look, self.tint(), last, self.system_accent);
        self.air.steer(ctx, theme, &motion, self.pending.is_some());
        if (ctx.zoom_factor() - look.scale).abs() > 0.001 && !ctx.input(|i| i.pointer.any_down()) {
            ctx.set_zoom_factor(look.scale);
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let skin = Skin::of(ui);
        CentralPanel::default().frame(Frame::new().fill(skin.ground)).show(ui, |ui| {
            let full = ui.max_rect();
            if self.editor.as_ref().is_some_and(|e| e.full) {
                editor::show(self, &mut ui.new_child(UiBuilder::new().max_rect(full)));
                self.notice_bar(ui, full);
                return;
            }
            let bar = Rect::from_min_size(full.min, vec2(full.width(), TITLE_BAR));
            self.title_bar(ui, bar);
            let mut rest = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
            if self.editor.is_none() {
                rest.min.y += ribbon::show(self, ui, rest);
            }
            let t = settle(self.entered.progress(&ctx));
            // La página entra de lado apenas unos píxeles.
            let slide = vec2((1.0 - t) * 14.0, 0.0);
            let mut page = ui.new_child(UiBuilder::new().id_salt(self.page as u8).max_rect(rest));
            page.set_clip_rect(rest);
            page.set_opacity(0.25 + 0.75 * t);
            let inner = rest.translate(slide).shrink2(vec2(44.0, 0.0));
            let mut page = page.new_child(UiBuilder::new().max_rect(inner));
            if self.editor.is_some() {
                editor::show(self, &mut page);
            } else {
                match self.page {
                    Page::Home => home::show(self, &mut page),
                    Page::Clips => clips::show(self, &mut page),
                    Page::Games => games::show(self, &mut page),
                    Page::Profiles => profiles::show(self, &mut page),
                    Page::Settings => settings::show(self, &mut page),
                    Page::Credits => credits::show(self, &mut page),
                }
            }
            if self.news && self.page == Page::Home && self.editor.is_none() {
                let below = Rect::from_min_max(pos2(full.left(), bar.bottom()), full.max);
                ribbon::news(self, ui, below);
            }
            self.notice_bar(ui, full);
            resize_edges(ui, full);
        });
        if let Some(demo) = &self.demo {
            demo::shoot(&ctx, demo);
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.flush();
        if let Err(e) = self.shelf.library.save() {
            log::warn!("no se pudo apuntar el último clip visto: {e}");
        }
        // Da tiempo a que el último ajuste salga por la tubería.
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
}

impl App {
    fn title_bar(&mut self, ui: &mut Ui, bar: Rect) {
        let ctx = ui.ctx().clone();
        let skin = Skin::of(ui);
        let drag = ui.interact(bar, Id::unique("barra"), Sense::click_and_drag());
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if drag.double_clicked() {
            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
        } else if drag.drag_started() {
            ctx.send_viewport_cmd(ViewportCommand::StartDrag);
        }

        let builder = UiBuilder::new()
            .id_salt("izquierda")
            .max_rect(Rect::from_min_max(bar.min + vec2(18.0, 0.0), bar.max))
            .layout(Layout::left_to_right(Align::Center));
        let mut left = ui.new_child(builder);
        left.spacing_mut().item_spacing.x = 2.0;
        let (logo, name) = left.allocate_exact_size(vec2(112.0, 34.0), Sense::click());
        let center = pos2(logo.left() + 11.0, logo.center().y);
        left.painter().circle_filled(center, 9.5, skin.accent);
        left.painter().circle_filled(center, 7.4, skin.moon);
        let near = ctx.animate_bool_with_time(name.id, name.hovered(), skin.quick);
        let ink = mix(skin.text, skin.accent, near);
        let at = pos2(logo.left() + 30.0, logo.center().y);
        left.painter().text(at, egui::Align2::LEFT_CENTER, "Eklypse", strong(16.0), ink);
        if name.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(T::Credits.s()).clicked() {
            self.go(&ctx, Page::Credits);
        }
        left.add_space(14.0);
        for (page, words) in [
            (Page::Home, T::NavHome),
            (Page::Clips, T::NavClips),
            (Page::Games, T::NavGames),
            (Page::Settings, T::NavSettings),
        ] {
            if widgets::word(&mut left, words.s(), self.page == page, 15.0).clicked() {
                self.go(&ctx, page);
            }
        }

        let builder = UiBuilder::new()
            .id_salt("derecha")
            .max_rect(bar)
            .layout(Layout::right_to_left(Align::Center));
        let mut right = ui.new_child(builder);
        right.spacing_mut().item_spacing.x = 0.0;
        let maximize = if maximized { Icon::Restore } else { Icon::Maximize };
        for icon in [Icon::Close, maximize, Icon::Minimize] {
            let (rect, button) =
                right.allocate_exact_size(vec2(46.0, TITLE_BAR - 12.0), Sense::click());
            let near = ctx.animate_bool_with_time(button.id, button.hovered(), skin.quick);
            let red = egui::Color32::from_rgb(0xC4, 0x2B, 0x1C);
            let close = icon == Icon::Close;
            let fill = if close { red } else { skin.hover };
            right.painter().rect_filled(rect, 0, fill.gamma_multiply(near));
            let ink = mix(skin.dim, if close { egui::Color32::WHITE } else { skin.text }, near);
            let place = Rect::from_center_size(rect.center(), Vec2::splat(14.0));
            icons::paint(right.painter(), place, icon, ink);
            if button.clicked() {
                ctx.send_viewport_cmd(match icon {
                    Icon::Close => ViewportCommand::Close,
                    Icon::Minimize => ViewportCommand::Minimized(true),
                    _ => ViewportCommand::Maximized(!maximized),
                });
            }
        }
        right.add_space(14.0);
        self.profile_badge(&mut right);
    }

    /// Perfil en uso, con los demás a un clic.
    fn profile_badge(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let skin = Skin::of(ui);
        let profile = self.profile().clone();
        let galley = ui.painter().layout_no_wrap(profile.name.clone(), body(14.5), skin.text);
        let size = vec2(galley.size().x + 50.0, 34.0);
        let (rect, badge) = ui.allocate_exact_size(size, Sense::click());
        let near = ctx.animate_bool_with_time(badge.id, badge.hovered(), skin.quick);
        ui.painter().rect_filled(rect, 4, skin.hover.gamma_multiply(near));
        let center = pos2(rect.left() + 20.0, rect.center().y);
        self.paint_emblem(ui, &profile, center, 12.5);
        let at = pos2(rect.left() + 39.0, rect.center().y - galley.size().y / 2.0);
        ui.painter().galley(at, galley, skin.text);
        let badge = badge.on_hover_cursor(CursorIcon::PointingHand);
        egui::Popup::menu(&badge).width(230.0).frame(widgets::menu_frame(&skin)).show(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for other in self.model.profiles.clone() {
                let current = other.id == profile.id;
                if widgets::entry(ui, &other.name, current).clicked() {
                    if !current {
                        self.flush();
                        self.model.settings.active_profile.clone_from(&other.id);
                        self.send(Request::ActivateProfile(other.id));
                    }
                    ui.close();
                }
            }
            ui.add_space(4.0);
            if widgets::entry(ui, T::ProfilesManage.s(), false).clicked() {
                self.go(&ctx, Page::Profiles);
                ui.close();
            }
        });
    }

    pub fn paint_emblem(&mut self, ui: &Ui, profile: &Profile, center: egui::Pos2, radius: f32) {
        let picture = profile.emblem.image.then(|| {
            Picture::Cover(
                eklypse_core::store::Store::new(&self.paths.config).emblem_path(&profile.id),
            )
        });
        let image = picture.and_then(|p| self.shelf.picture(ui.ctx(), &p));
        dial::emblem(ui.painter(), &Skin::of(ui), center, radius, &profile.emblem, image);
    }

    /// Lo que ha ido mal, abajo y sin tapar nada importante.
    fn notice_bar(&mut self, ui: &mut Ui, full: Rect) {
        let now = ui.input(|i| i.time);
        let Some(told) = self.notice.as_mut() else { return };
        if let Some(until) = &mut told.until {
            let left = *until.get_or_insert(now + 4.0) - now;
            if left <= 0.0 {
                self.notice = None;
                return;
            }
            ui.ctx().request_repaint_after_secs(left as f32);
        }
        let Told { title, detail, until } = told.clone();
        let skin = Skin::of(ui);
        // En el editor, por encima de la línea de tiempo.
        let lift = if self.page == Page::Clips && self.editor.is_some() { 228.0 } else { 52.0 };
        let width = 560.0_f32.min(full.width() - 80.0);
        let rect =
            Rect::from_center_size(pos2(full.center().x, full.bottom() - lift), vec2(width, 60.0));
        let area =
            egui::Area::new(Id::unique("aviso")).fixed_pos(rect.min).order(egui::Order::Foreground);
        area.show(ui.ctx(), |ui| {
            ui.allocate_rect(rect, Sense::click());
            ui.painter().rect_filled(rect, 6, skin.raised);
            let mark = Rect::from_min_size(rect.min, vec2(4.0, rect.height()));
            let color = if until.is_some() { skin.accent } else { skin.danger };
            ui.painter().rect_filled(mark, 2, color);
            let builder = UiBuilder::new().max_rect(rect.shrink2(vec2(20.0, 10.0)));
            let mut words = ui.new_child(builder);
            words.spacing_mut().item_spacing.y = 1.0;
            widgets::clipped(&mut words, &title, strong(14.5), skin.text);
            widgets::clipped(&mut words, &detail, body(13.5), skin.dim);
            let builder = UiBuilder::new()
                .max_rect(rect.shrink(10.0))
                .layout(Layout::right_to_left(Align::Center));
            let mut side = ui.new_child(builder);
            if widgets::button(&mut side, T::Dismiss.s(), Tone::Plain).clicked() {
                self.notice = None;
            }
        });
    }
}

/// Sin marco del sistema, los bordes para cambiar el tamaño corren de nuestra
/// cuenta.
fn resize_edges(ui: &mut Ui, full: Rect) {
    if ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false)) {
        return;
    }
    let Some(at) = ui.ctx().input(|i| i.pointer.latest_pos()) else { return };
    let grip = 5.0;
    let (w, e) = (at.x - full.left() < grip, full.right() - at.x < grip);
    let (n, s) = (at.y - full.top() < grip, full.bottom() - at.y < grip);
    let (way, cursor) = match (n, s, w, e) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNwSe),
        (true, _, _, true) => (ResizeDirection::NorthEast, CursorIcon::ResizeNeSw),
        (_, true, true, _) => (ResizeDirection::SouthWest, CursorIcon::ResizeNeSw),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeNwSe),
        (true, ..) => (ResizeDirection::North, CursorIcon::ResizeVertical),
        (_, true, ..) => (ResizeDirection::South, CursorIcon::ResizeVertical),
        (_, _, true, _) => (ResizeDirection::West, CursorIcon::ResizeHorizontal),
        (_, _, _, true) => (ResizeDirection::East, CursorIcon::ResizeHorizontal),
        _ => return,
    };
    ui.ctx().set_cursor_icon(cursor);
    if ui.ctx().input(|i| i.pointer.primary_pressed()) {
        ui.ctx().send_viewport_cmd(ViewportCommand::BeginResize(way));
    }
}
