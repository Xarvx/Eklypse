//! Color perceptual: sRGB ⇄ OKLab/OKLCH y contraste WCAG.
//!
//! Todo el tema se deriva en OKLCH porque ahí «misma luminosidad» significa lo
//! mismo para un amarillo que para un azul. En HSL no, y las interfaces con
//! color dinámico acaban siendo ilegibles con según qué carátula.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Color sRGB de 8 bits por canal. Se guarda como `"#RRGGBB"`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Self = Self(0, 0, 0);
    pub const WHITE: Self = Self(255, 255, 255);

    /// Acepta `#RGB` y `#RRGGBB`, con o sin almohadilla.
    pub fn from_hex(text: &str) -> Option<Self> {
        let hex = text.trim().trim_start_matches('#');
        if !hex.is_ascii() {
            return None;
        }
        let byte = |s: &str| u8::from_str_radix(s, 16).ok();
        match hex.len() {
            3 => {
                let nibble = |i: usize| byte(&hex[i..=i]).map(|v| v * 17);
                Some(Self(nibble(0)?, nibble(1)?, nibble(2)?))
            }
            6 => Some(Self(byte(&hex[0..2])?, byte(&hex[2..4])?, byte(&hex[4..6])?)),
            _ => None,
        }
    }

    /// Luminancia relativa según WCAG 2.
    pub fn luminance(self) -> f32 {
        0.2126 * to_linear(self.0) + 0.7152 * to_linear(self.1) + 0.0722 * to_linear(self.2)
    }

    /// Relación de contraste WCAG 2, entre 1 y 21.
    pub fn contrast(self, other: Self) -> f32 {
        let (a, b) = (self.luminance(), other.luminance());
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Mezcla en OKLab: sin los grises sucios de interpolar en sRGB.
    pub fn mix(self, other: Self, t: f32) -> Self {
        if t <= 0.0 {
            return self;
        }
        if t >= 1.0 {
            return other;
        }
        Oklab::from(self).lerp(Oklab::from(other), t).to_rgb()
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

impl Serialize for Rgb {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rgb {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        Self::from_hex(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("color no válido: {text}")))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Oklab {
    pub l: f32,
    pub a: f32,
    pub b: f32,
}

impl From<Rgb> for Oklab {
    fn from(c: Rgb) -> Self {
        let (r, g, b) = (to_linear(c.0), to_linear(c.1), to_linear(c.2));
        let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
        let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
        let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
        Self {
            l: 0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
            a: 1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
            b: 0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        }
    }
}

impl Oklab {
    fn to_linear_rgb(self) -> [f32; 3] {
        let l = (self.l + 0.396_337_78 * self.a + 0.215_803_76 * self.b).powi(3);
        let m = (self.l - 0.105_561_346 * self.a - 0.063_854_17 * self.b).powi(3);
        let s = (self.l - 0.089_484_18 * self.a - 1.291_485_5 * self.b).powi(3);
        [
            4.076_741_7 * l - 3.307_711_6 * m + 0.230_969_94 * s,
            -1.268_438 * l + 2.609_757_4 * m - 0.341_319_38 * s,
            -0.004_196_086 * l - 0.703_418_6 * m + 1.707_614_7 * s,
        ]
    }

    fn in_gamut(self) -> bool {
        self.to_linear_rgb().iter().all(|c| (-0.0005..=1.0005).contains(c))
    }

    /// Convierte recortando los canales que se salgan de sRGB.
    pub fn to_rgb(self) -> Rgb {
        let [r, g, b] = self.to_linear_rgb();
        Rgb(from_linear(r), from_linear(g), from_linear(b))
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        Self {
            l: self.l + (other.l - self.l) * t,
            a: self.a + (other.a - self.a) * t,
            b: self.b + (other.b - self.b) * t,
        }
    }

    pub fn distance_sq(self, other: Self) -> f32 {
        (self.l - other.l).powi(2) + (self.a - other.a).powi(2) + (self.b - other.b).powi(2)
    }
}

/// Luminosidad (0–1), croma (0–≈0.37) y tono en grados.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Oklch {
    pub l: f32,
    pub c: f32,
    pub h: f32,
}

impl From<Oklab> for Oklch {
    fn from(lab: Oklab) -> Self {
        Self {
            l: lab.l,
            c: lab.a.hypot(lab.b),
            h: lab.b.atan2(lab.a).to_degrees().rem_euclid(360.0),
        }
    }
}

impl From<Rgb> for Oklch {
    fn from(c: Rgb) -> Self {
        Oklab::from(c).into()
    }
}

impl Oklch {
    pub const fn new(l: f32, c: f32, h: f32) -> Self {
        Self { l, c, h }
    }

    pub fn to_oklab(self) -> Oklab {
        let (sin, cos) = self.h.to_radians().sin_cos();
        Oklab { l: self.l, a: self.c * cos, b: self.c * sin }
    }

    /// Convierte a sRGB bajando el croma lo justo para que quepa. Así el tono
    /// y la luminosidad se conservan, que es lo que sostiene el contraste.
    pub fn to_rgb(self) -> Rgb {
        let lab = self.to_oklab();
        if lab.in_gamut() {
            return lab.to_rgb();
        }
        let (mut low, mut high) = (0.0, self.c);
        for _ in 0..12 {
            let mid = (low + high) / 2.0;
            if (Self { c: mid, ..self }).to_oklab().in_gamut() {
                low = mid;
            } else {
                high = mid;
            }
        }
        Self { c: low, ..self }.to_oklab().to_rgb()
    }

    /// Distancia angular entre tonos, de 0 a 180 grados.
    pub fn hue_distance(self, other: Self) -> f32 {
        let d = (self.h - other.h).rem_euclid(360.0);
        d.min(360.0 - d)
    }
}

fn to_linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn from_linear(c: f32) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let c = if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (c * 255.0).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_ida_y_vuelta() {
        assert_eq!(Rgb::from_hex("#FF6B81"), Some(Rgb(255, 107, 129)));
        assert_eq!(Rgb::from_hex("abc"), Some(Rgb(0xAA, 0xBB, 0xCC)));
        assert_eq!(Rgb(1, 2, 254).to_string(), "#0102FE");
        for malo in ["", "#12", "#GGGGGG", "ñañañ", "#1234567"] {
            assert_eq!(Rgb::from_hex(malo), None, "{malo}");
        }
    }

    #[test]
    fn oklab_conserva_el_color() {
        for r in (0..=255).step_by(51) {
            for g in (0..=255).step_by(51) {
                for b in (0..=255).step_by(51) {
                    let c = Rgb(r as u8, g as u8, b as u8);
                    let vuelta = Oklab::from(c).to_rgb();
                    let d = |x: u8, y: u8| x.abs_diff(y);
                    assert!(
                        d(c.0, vuelta.0) <= 1 && d(c.1, vuelta.1) <= 1 && d(c.2, vuelta.2) <= 1,
                        "{c} → {vuelta}"
                    );
                }
            }
        }
    }

    #[test]
    fn contraste_de_referencia() {
        assert!((Rgb::BLACK.contrast(Rgb::WHITE) - 21.0).abs() < 0.01);
        assert!((Rgb::WHITE.contrast(Rgb::WHITE) - 1.0).abs() < 0.001);
    }

    #[test]
    fn recortar_a_srgb_mantiene_tono_y_luz() {
        let imposible = Oklch::new(0.75, 0.40, 145.0);
        let real = Oklch::from(imposible.to_rgb());
        assert!((real.l - 0.75).abs() < 0.02, "{real:?}");
        assert!(real.hue_distance(imposible) < 3.0, "{real:?}");
        assert!(real.c < 0.40);
    }

    #[test]
    fn distancia_de_tono_da_la_vuelta() {
        let (a, b) = (Oklch::new(0.5, 0.1, 350.0), Oklch::new(0.5, 0.1, 10.0));
        assert!((a.hue_distance(b) - 20.0).abs() < 0.001);
    }
}
