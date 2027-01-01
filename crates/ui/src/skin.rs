//! Aspecto y movimiento: del perfil activo a lo que pintan los controles.

use std::sync::Arc;
use std::time::Duration;

use egui::epaint::text::VariationCoords;
use egui::{
    Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Id,
    Shadow, Stroke, Ui, Visuals,
};
use eklypse_core::Rgb;
use eklypse_core::palette::CoverColors;
use eklypse_core::profile::{Look, Motion, MotionKind};
use eklypse_core::theme::Theme;

/// Lo que consulta cualquier control para pintarse.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin {
    pub ground: Color32,
    pub raised: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub text: Color32,
    pub dim: Color32,
    pub faint: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub accent_soft: Color32,
    pub corona: Color32,
    pub moon: Color32,
    pub danger: Color32,
    pub dark: bool,
    /// Duración de las animaciones de los controles, en segundos.
    pub quick: f32,
}

pub fn color(rgb: Rgb) -> Color32 {
    Color32::from_rgb(rgb.0, rgb.1, rgb.2)
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

fn slot() -> Id {
    Id::unique("eklypse-skin")
}

impl Skin {
    pub fn of(ui: &Ui) -> Self {
        Self::get(ui.ctx())
    }

    pub fn get(ctx: &Context) -> Self {
        ctx.data(|d| d.get_temp(slot())).unwrap_or_else(|| {
            Self::new(&Theme::derive(&CoverColors::TOTALITY, Default::default(), 1.0), 0.0)
        })
    }

    fn new(t: &Theme, quick: f32) -> Self {
        Self {
            ground: color(t.ground),
            raised: color(t.raised),
            hover: color(t.hover),
            line: color(t.line),
            text: color(t.text),
            dim: color(t.dim),
            faint: color(t.faint),
            accent: color(t.accent),
            on_accent: color(t.on_accent),
            accent_soft: color(t.accent_soft),
            corona: color(t.corona),
            moon: color(t.moon),
            danger: color(t.danger),
            dark: t.dark,
            quick,
        }
    }

    /// Reparte los colores a los controles propios y a los de egui.
    fn install(self, ctx: &Context) {
        if ctx.data(|d| d.get_temp::<Self>(slot())) == Some(self) {
            return;
        }
        ctx.data_mut(|d| d.insert_temp(slot(), self));
        ctx.set_theme(if self.dark { egui::Theme::Dark } else { egui::Theme::Light });
        ctx.global_style_mut(|style| {
            let mut v = if self.dark { Visuals::dark() } else { Visuals::light() };
            v.override_text_color = Some(self.text);
            v.panel_fill = self.ground;
            v.window_fill = self.raised;
            v.window_stroke = Stroke::new(1.0, self.line);
            v.window_corner_radius = CornerRadius::same(6);
            v.menu_corner_radius = CornerRadius::same(6);
            v.extreme_bg_color = self.raised;
            v.text_edit_bg_color = Some(self.raised);
            v.faint_bg_color = self.raised;
            v.hyperlink_color = self.accent;
            v.selection.bg_fill = mix(self.ground, self.accent, 0.45);
            v.selection.stroke = Stroke::new(1.0, self.accent);
            v.text_cursor.stroke = Stroke::new(1.5, self.accent);
            let shadow = Shadow {
                offset: [0, 6],
                blur: 22,
                spread: 0,
                color: Color32::from_black_alpha(if self.dark { 90 } else { 45 }),
            };
            v.popup_shadow = shadow;
            v.window_shadow = shadow;
            for (w, fill, line) in [
                (&mut v.widgets.noninteractive, self.raised, self.line),
                (&mut v.widgets.inactive, self.raised, self.line),
                (&mut v.widgets.hovered, self.hover, self.dim),
                (&mut v.widgets.active, self.hover, self.accent),
                (&mut v.widgets.open, self.hover, self.line),
            ] {
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1.0, line);
                w.fg_stroke = Stroke::new(1.0, self.text);
                w.corner_radius = CornerRadius::same(4);
                w.expansion = 0.0;
            }
            style.visuals = v;
            style.animation_time = self.quick;
        });
    }
}

/// Lleva la cuenta de los fundidos de color y del permiso para animar.
pub struct Atmosphere {
    from: Theme,
    to: Theme,
    since: f64,
    lasts: f32,
    motion: Motion,
    /// Windows permite animaciones.
    pub system: bool,
}

impl Atmosphere {
    pub fn new(theme: Theme, system: bool) -> Self {
        let motion = Motion::default();
        Self { from: theme, to: theme, since: 0.0, lasts: 0.0, motion, system }
    }

    pub fn derive(
        look: &Look,
        game: Option<CoverColors>,
        last: Option<CoverColors>,
        system: Option<Rgb>,
    ) -> Theme {
        Theme::derive(&look.colors(game, last, system), look.base, look.tint)
    }

    /// Pone rumbo a un tema. `at_once` se lo salta, para los ajustes en vivo.
    pub fn steer(&mut self, ctx: &Context, theme: Theme, motion: &Motion, at_once: bool) {
        self.motion = motion.clone();
        if theme != self.to {
            let now = ctx.input(|i| i.time);
            self.from = self.now(now);
            self.to = theme;
            self.since = now;
            self.lasts = if at_once { 0.0 } else { self.seconds(MotionKind::Color, 0.7) };
        }
        let now = ctx.input(|i| i.time);
        if now - self.since < f64::from(self.lasts) {
            ctx.request_repaint();
        }
        Skin::new(&self.now(now), self.seconds(MotionKind::Interface, 0.14)).install(ctx);
    }

    fn now(&self, now: f64) -> Theme {
        let t = if self.lasts > 0.0 { (now - self.since) as f32 / self.lasts } else { 1.0 };
        self.from.mix(&self.to, smooth(t))
    }

    pub fn seconds(&self, kind: MotionKind, base: f32) -> f32 {
        self.motion.seconds(kind, base, self.system)
    }
}

/// Arranca y frena con suavidad.
pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Sale con decisión y se posa.
pub fn settle(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// Animación de una sola vez que empieza cuando se le dice.
#[derive(Clone, Copy, Debug, Default)]
pub struct Once {
    since: f64,
    lasts: f32,
}

impl Once {
    pub fn start(ctx: &Context, seconds: f32) -> Self {
        Self { since: ctx.input(|i| i.time), lasts: seconds }
    }

    /// Avance de 0 a 1; pide otro fotograma solo mientras dure.
    pub fn progress(&self, ctx: &Context) -> f32 {
        if self.lasts <= 0.0 {
            return 1.0;
        }
        let t = (ctx.input(|i| i.time) - self.since) as f32 / self.lasts;
        if t < 1.0 {
            ctx.request_repaint();
        }
        t.clamp(0.0, 1.0)
    }
}

/// Pide el siguiente fotograma dentro de un rato, no enseguida.
pub fn wake(ctx: &Context, seconds: f32) {
    ctx.request_repaint_after(Duration::from_secs_f32(seconds.max(0.0)));
}

// Tipografía ---------------------------------------------------------------

/// Texto corriente.
pub fn body(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}

/// Títulos y botones.
pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}

/// Nombres de juego y cifras grandes: estrecha y rotunda, como el rótulo de un
/// instrumento.
pub fn display(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("display".into()))
}

/// La letra viene con Windows, así que no engorda el programa ni se descarga.
/// Bahnschrift es variable: un archivo da los tres cortes.
pub fn install_fonts(ctx: &Context) {
    let mut fonts = FontDefinitions::default();
    let folder = std::env::var_os("SystemRoot").map(|r| std::path::PathBuf::from(r).join("Fonts"));
    let read = |name: &str| std::fs::read(folder.as_ref()?.join(name)).ok();

    let mut chains: [(FontFamily, Vec<String>); 3] = [
        (FontFamily::Proportional, Vec::new()),
        (FontFamily::Name("strong".into()), Vec::new()),
        (FontFamily::Name("display".into()), Vec::new()),
    ];
    if let Some(data) = read("bahnschrift.ttf") {
        let base = FontData::from_owned(data);
        for ((_, chain), (key, weight, width)) in chains.iter_mut().zip([
            ("bahn", 400.0, 100.0),
            ("bahn-strong", 600.0, 100.0),
            ("bahn-display", 600.0, 80.0),
        ]) {
            let coords = VariationCoords::new([(b"wght", weight), (b"wdth", width)]);
            // Sus mayúsculas quedan altas dentro del renglón; así se ven centradas.
            let tweak = FontTweak { coords, y_offset_factor: 0.07, ..Default::default() };
            let data = FontData { tweak, ..base.clone() };
            fonts.font_data.insert(key.into(), Arc::new(data));
            chain.push(key.into());
        }
    }
    for (key, file, only) in [
        ("segoe", "segoeui.ttf", None),
        ("segoe-strong", "seguisb.ttf", Some(())),
        ("symbols", "seguisym.ttf", None),
    ] {
        let Some(data) = read(file) else { continue };
        fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(data)));
        for (i, (_, chain)) in chains.iter_mut().enumerate() {
            if only.is_none() || i > 0 {
                chain.push(key.into());
            }
        }
    }
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (family, mut chain) in chains {
        chain.extend(fallback.iter().cloned());
        fonts.families.insert(family, chain);
    }
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        use egui::TextStyle::*;
        style.text_styles = [
            (Small, body(12.5)),
            (Body, body(14.5)),
            (Button, body(14.5)),
            (Heading, strong(20.0)),
            (Monospace, body(14.5)),
        ]
        .into();
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.45;
        style.url_in_tooltip = true;
    });
}
