//! Del color de un juego a un tema completo y legible.
//!
//! La regla de la casa: el fondo es el cielo de un eclipse total, un tono medio
//! oscuro con color de verdad, y el negro puro se reserva para la luna. Los
//! contrastes no se confían al azar de la carátula: se garantizan aquí.

use serde::{Deserialize, Serialize};

use crate::color::{Oklch, Rgb};
use crate::palette::CoverColors;

/// Luminosidad general de la interfaz.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Base {
    /// Crepúsculo: el fondo toma el tono del juego.
    #[default]
    Dusk,
    /// Negro puro, para pantallas OLED.
    Black,
    /// Claro.
    Day,
}

/// Colores finales de la interfaz, ya con el contraste comprobado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub ground: Rgb,
    /// Campos, listas desplegables y zonas elevadas.
    pub raised: Rgb,
    pub hover: Rgb,
    /// Separadores y bordes de los controles.
    pub line: Rgb,
    pub text: Rgb,
    pub dim: Rgb,
    pub faint: Rgb,
    pub accent: Rgb,
    pub on_accent: Rgb,
    /// Fondo suave de lo seleccionado.
    pub accent_soft: Rgb,
    pub corona: Rgb,
    pub moon: Rgb,
    pub danger: Rgb,
    pub dark: bool,
}

impl Theme {
    /// `tint` va de 0 (neutro) a 1 (el fondo se empapa del color del juego).
    pub fn derive(colors: &CoverColors, base: Base, tint: f32) -> Self {
        let tint = tint.clamp(0.0, 1.0);
        let ambient = Oklch::from(colors.ground);
        let tone = |l: f32, max_chroma: f32| {
            Oklch::new(l, (ambient.c * 0.8).min(max_chroma) * tint, ambient.h).to_rgb()
        };

        let dark = base != Base::Day;
        let (ground, raised, hover, line) = match base {
            Base::Dusk => {
                (tone(0.262, 0.052), tone(0.322, 0.058), tone(0.365, 0.062), tone(0.430, 0.060))
            }
            Base::Black => (Rgb::BLACK, tone(0.205, 0.035), tone(0.255, 0.042), tone(0.330, 0.045)),
            Base::Day => {
                (tone(0.968, 0.014), tone(0.930, 0.022), tone(0.900, 0.028), tone(0.835, 0.032))
            }
        };
        let (text, dim, faint) = if dark {
            (tone(0.968, 0.010), tone(0.800, 0.030), tone(0.680, 0.036))
        } else {
            (tone(0.240, 0.035), tone(0.430, 0.040), tone(0.520, 0.040))
        };

        let source = Oklch::from(colors.accent);
        let accent = readable(
            Oklch::new(
                if dark { source.l.clamp(0.72, 0.86) } else { source.l.clamp(0.46, 0.58) },
                source.c.min(0.19),
                source.h,
            ),
            ground,
            4.5,
            dark,
        );
        let second = Oklch::from(colors.second);
        let corona = readable(
            Oklch::new(
                if dark { second.l.clamp(0.80, 0.94) } else { second.l.clamp(0.50, 0.62) },
                second.c.min(0.12),
                second.h,
            ),
            ground,
            3.0,
            dark,
        );
        let danger =
            readable(Oklch::new(if dark { 0.72 } else { 0.52 }, 0.17, 25.0), ground, 4.5, dark);

        Self {
            ground,
            raised,
            hover,
            line,
            text,
            dim,
            faint,
            accent,
            on_accent: on_color(accent),
            accent_soft: ground.mix(accent, if dark { 0.20 } else { 0.14 }),
            corona,
            moon: if dark { Rgb::BLACK } else { tone(0.200, 0.030) },
            danger,
            dark,
        }
    }

    /// Fundido entre dos temas, para el cambio de juego.
    pub fn mix(&self, to: &Self, t: f32) -> Self {
        if t >= 1.0 {
            return *to;
        }
        let m = |a: Rgb, b: Rgb| a.mix(b, t);
        Self {
            ground: m(self.ground, to.ground),
            raised: m(self.raised, to.raised),
            hover: m(self.hover, to.hover),
            line: m(self.line, to.line),
            text: m(self.text, to.text),
            dim: m(self.dim, to.dim),
            faint: m(self.faint, to.faint),
            accent: m(self.accent, to.accent),
            on_accent: m(self.on_accent, to.on_accent),
            accent_soft: m(self.accent_soft, to.accent_soft),
            corona: m(self.corona, to.corona),
            moon: m(self.moon, to.moon),
            danger: m(self.danger, to.danger),
            dark: to.dark,
        }
    }
}

/// Mueve la luminosidad hasta alcanzar el contraste pedido sobre el fondo.
fn readable(mut color: Oklch, over: Rgb, minimum: f32, lighten: bool) -> Rgb {
    let step = if lighten { 0.01 } else { -0.01 };
    for _ in 0..60 {
        let rgb = color.to_rgb();
        if rgb.contrast(over) >= minimum {
            return rgb;
        }
        color.l = (color.l + step).clamp(0.0, 1.0);
    }
    if lighten { Rgb::WHITE } else { Rgb::BLACK }
}

/// Texto para poner encima de un color: tinta casi negra o casi blanca.
pub fn on_color(color: Rgb) -> Rgb {
    let hue = Oklch::from(color).h;
    let (ink, paper) =
        (Oklch::new(0.19, 0.03, hue).to_rgb(), Oklch::new(0.985, 0.008, hue).to_rgb());
    if color.contrast(ink) >= color.contrast(paper) { ink } else { paper }
}

/// Pareja de fondo y acento para quien prefiere colores fijos.
pub struct Preset {
    pub name: &'static str,
    pub ground: Rgb,
    pub accent: Rgb,
}

pub const PRESETS: [Preset; 8] = [
    Preset { name: "Totalidad", ground: Rgb(0x1C, 0x25, 0x36), accent: Rgb(0xFF, 0x6B, 0x81) },
    Preset { name: "Abisal", ground: Rgb(0x0F, 0x3A, 0x3C), accent: Rgb(0x7C, 0xDC, 0xC6) },
    Preset { name: "Brasa", ground: Rgb(0x45, 0x24, 0x1B), accent: Rgb(0xFF, 0xB0, 0x67) },
    Preset { name: "Musgo", ground: Rgb(0x22, 0x36, 0x26), accent: Rgb(0xB4, 0xD8, 0x8B) },
    Preset { name: "Violeta", ground: Rgb(0x31, 0x25, 0x4E), accent: Rgb(0xC6, 0xA8, 0xFF) },
    Preset { name: "Glaciar", ground: Rgb(0x1D, 0x33, 0x45), accent: Rgb(0x8F, 0xD3, 0xF7) },
    Preset { name: "Vino", ground: Rgb(0x42, 0x1D, 0x33), accent: Rgb(0xF7, 0x93, 0xB8) },
    Preset { name: "Grafito", ground: Rgb(0x2B, 0x2B, 0x2D), accent: Rgb(0xE6, 0xE6, 0xE9) },
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Ninguna carátula, por extrema que sea, puede dejar texto ilegible.
    #[test]
    fn contraste_garantizado_con_cualquier_color() {
        let steps = [0u8, 64, 128, 192, 255];
        for r in steps {
            for g in steps {
                for b in steps {
                    let color = Rgb(r, g, b);
                    let inverse = Rgb(255 - r, 255 - g, 255 - b);
                    let colors = CoverColors { ground: color, accent: inverse, second: color };
                    for base in [Base::Dusk, Base::Black, Base::Day] {
                        for tint in [0.0, 0.6, 1.0] {
                            check(&Theme::derive(&colors, base, tint), color, base);
                        }
                    }
                }
            }
        }
    }

    fn check(t: &Theme, source: Rgb, base: Base) {
        let pairs = [
            ("texto", t.text, t.ground, 10.0),
            ("texto elevado", t.text, t.raised, 7.0),
            ("secundario", t.dim, t.ground, 6.0),
            ("secundario elevado", t.dim, t.raised, 4.5),
            ("tenue", t.faint, t.ground, 4.0),
            ("acento", t.accent, t.ground, 4.5),
            ("sobre acento", t.on_accent, t.accent, 4.5),
            ("corona", t.corona, t.ground, 3.0),
            ("peligro", t.danger, t.ground, 4.5),
        ];
        for (name, a, b, minimum) in pairs {
            let ratio = a.contrast(b);
            assert!(ratio >= minimum, "{name}: {ratio:.2} < {minimum} con {source} en {base:?}");
        }
    }

    #[test]
    fn el_fondo_toma_el_tono_del_juego() {
        let teal = CoverColors { ground: Rgb(10, 90, 95), ..CoverColors::TOTALITY };
        let theme = Theme::derive(&teal, Base::Dusk, 1.0);
        let ground = Oklch::from(theme.ground);
        assert!(ground.hue_distance(teal.ground.into()) < 8.0);
        assert!(ground.c > 0.03, "debe notarse: {ground:?}");
        assert!(theme.ground.luminance() > theme.moon.luminance(), "la luna es lo más oscuro");
    }

    #[test]
    fn el_fundido_empieza_y_acaba_en_su_sitio() {
        let a = Theme::derive(&CoverColors::TOTALITY, Base::Dusk, 1.0);
        let b = Theme::derive(&CoverColors::from_single(Rgb(20, 160, 90)), Base::Day, 0.5);
        assert_eq!(a.mix(&b, 0.0).ground, a.ground);
        assert_eq!(a.mix(&b, 1.0), b);
    }
}
