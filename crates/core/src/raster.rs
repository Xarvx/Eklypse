//! Dibujante mínimo por software para lo que se pinta fuera de la ventana: el
//! icono del programa, el de la bandeja y el aviso flotante.
//!
//! Las formas son funciones de distancia, así que salen suaves a cualquier
//! tamaño sin cargar ninguna librería gráfica en el proceso residente.

use std::ops::Range;

use crate::color::Rgb;
use crate::palette::CoverColors;

/// Lienzo RGBA con alfa premultiplicado, en coma flotante.
pub struct Canvas {
    pub width: usize,
    pub height: usize,
    px: Vec<[f32; 4]>,
}

impl Canvas {
    pub fn new(width: usize, height: usize) -> Self {
        Self { width, height, px: vec![[0.0; 4]; width * height] }
    }

    /// Pinta con cobertura entre 0 y 1 calculada en el centro de cada píxel.
    pub fn paint(&mut self, color: Rgb, coverage: impl Fn(f32, f32) -> f32) {
        let source = [color.0, color.1, color.2].map(|c| f32::from(c) / 255.0);
        for y in 0..self.height {
            for x in 0..self.width {
                let a = coverage(x as f32 + 0.5, y as f32 + 0.5).clamp(0.0, 1.0);
                if a > 0.0 {
                    blend(&mut self.px[y * self.width + x], source, a);
                }
            }
        }
    }

    /// Rellena la figura cuya distancia con signo es `sdf` (negativa dentro).
    pub fn fill(&mut self, color: Rgb, alpha: f32, sdf: impl Fn(f32, f32) -> f32) {
        self.paint(color, |x, y| (0.5 - sdf(x, y)).clamp(0.0, 1.0) * alpha);
    }

    /// Estampa un texto ya dibujado.
    pub fn stamp(&mut self, color: Rgb, left: usize, top: usize, stamp: &Stamp) {
        let source = [color.0, color.1, color.2].map(|c| f32::from(c) / 255.0);
        for (row, line) in stamp.pixels.chunks_exact(stamp.width).enumerate() {
            for (col, &value) in line.iter().enumerate() {
                let (x, y) = (left + col, top + row);
                if value > 0 && x < self.width && y < self.height {
                    blend(&mut self.px[y * self.width + x], source, f32::from(value) / 255.0);
                }
            }
        }
    }

    /// Superpone una imagen RGBA cuadrada de lado `side`.
    pub fn draw(&mut self, rgba: &[u8], side: usize, left: usize, top: usize) {
        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (left + i % side, top + i / side);
            if px[3] > 0 && x < self.width && y < self.height {
                let source = [px[0], px[1], px[2]].map(|c| f32::from(c) / 255.0);
                blend(&mut self.px[y * self.width + x], source, f32::from(px[3]) / 255.0);
            }
        }
    }

    /// RGBA sin premultiplicar, el formato de PNG.
    pub fn to_rgba(&self) -> Vec<u8> {
        self.bytes(|[r, g, b, a]| {
            let k = if a > 0.0 { 1.0 / a } else { 0.0 };
            [r * k, g * k, b * k, a]
        })
    }

    /// BGRA premultiplicado, el que esperan las ventanas de Windows.
    pub fn to_bgra_premultiplied(&self) -> Vec<u8> {
        self.bytes(|[r, g, b, a]| [b, g, r, a])
    }

    fn bytes(&self, map: impl Fn([f32; 4]) -> [f32; 4]) -> Vec<u8> {
        self.px
            .iter()
            .flat_map(|p| map(*p).map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8))
            .collect()
    }
}

/// Un texto dibujado: cuánto cubre cada píxel, de 0 a 255.
#[derive(Clone, Debug, PartialEq)]
pub struct Stamp {
    pub width: usize,
    pub pixels: Vec<u8>,
}

impl Stamp {
    pub fn height(&self) -> usize {
        self.pixels.len() / self.width
    }

    /// Lo que de verdad tiene tinta: columnas y filas. `None` si está en blanco.
    pub fn ink(&self) -> Option<(Range<usize>, Range<usize>)> {
        let mut found: Option<(Range<usize>, Range<usize>)> = None;
        for (i, _) in self.pixels.iter().enumerate().filter(|(_, value)| **value > 40) {
            let (x, y) = (i % self.width, i / self.width);
            let (columns, rows) = found.get_or_insert((x..x + 1, y..y + 1));
            *columns = columns.start.min(x)..columns.end.max(x + 1);
            rows.end = y + 1;
        }
        found
    }
}

fn blend(dst: &mut [f32; 4], src: [f32; 3], a: f32) {
    for (d, s) in dst.iter_mut().zip(src) {
        *d = s * a + *d * (1.0 - a);
    }
    dst[3] = a + dst[3] * (1.0 - a);
}

/// Distancia a un círculo.
pub fn circle(x: f32, y: f32, cx: f32, cy: f32, r: f32) -> f32 {
    (x - cx).hypot(y - cy) - r
}

/// Distancia a un segmento de extremos redondeados.
pub fn capsule(x: f32, y: f32, a: (f32, f32), b: (f32, f32), r: f32) -> f32 {
    let (px, py) = (x - a.0, y - a.1);
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len > 0.0 { ((px * dx + py * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
    (px - dx * t).hypot(py - dy * t) - r
}

/// Distancia a un rectángulo redondeado que ocupa `(0, 0)–(w, h)`.
pub fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let qx = (x - w / 2.0).abs() - w / 2.0 + r;
    let qy = (y - h / 2.0).abs() - h / 2.0 + r;
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Largo de los 30 rayos de la marca, uno por segundo del clip por defecto.
pub const MARK_RAYS: [f32; 30] = [
    0.34, 0.52, 0.41, 0.66, 0.92, 0.70, 0.48, 0.38, 0.55, 0.78, 1.00, 0.84, 0.60, 0.44, 0.36, 0.50,
    0.72, 0.58, 0.40, 0.32, 0.46, 0.68, 0.88, 0.62, 0.42, 0.35, 0.56, 0.74, 0.50, 0.38,
];

/// Cómo se dibuja la marca.
#[derive(Clone, Copy, Debug)]
pub struct Mark {
    pub accent: Rgb,
    pub corona: Rgb,
    /// 0 es eclipse total (capturando); hacia 1 la luna se aparta.
    pub phase: f32,
}

impl Default for Mark {
    fn default() -> Self {
        let c = CoverColors::TOTALITY;
        Self { accent: c.accent, corona: c.second, phase: 0.0 }
    }
}

/// La marca de Eklypse en un cuadrado de `size` píxeles.
pub fn mark(size: usize, style: Mark) -> Canvas {
    let mut canvas = Canvas::new(size, size);
    let half = size as f32 / 2.0;
    // Por debajo de 40 px los rayos serían ruido: queda solo el anillo, más grueso.
    let detailed = size >= 40;
    let sun = half * if detailed { 0.56 } else { 0.94 };
    let rim = if detailed { half * 0.055 } else { (half * 0.24).max(1.8) };

    if detailed {
        let count = MARK_RAYS.len() as f32;
        for (i, len) in MARK_RAYS.iter().enumerate() {
            let angle = std::f32::consts::TAU * (i as f32 / count) - std::f32::consts::FRAC_PI_2;
            let (sin, cos) = angle.sin_cos();
            let at = |r: f32| (half + cos * r, half + sin * r);
            let start = sun + half * 0.085;
            let end = start + half * 0.27 * len;
            let color = style.corona.mix(style.accent, 0.25 + 0.75 * len);
            canvas.fill(color, 1.0, |x, y| capsule(x, y, at(start), at(end), half * 0.022));
        }
    }

    canvas.fill(style.accent, 1.0, |x, y| circle(x, y, half, half, sun));
    // La luna se aparta en diagonal y nunca pinta fuera del sol.
    let shift = sun * 1.5 * style.phase.clamp(0.0, 1.0);
    let (mx, my) = (half + shift * 0.72, half - shift * 0.69);
    canvas.fill(Rgb::BLACK, 1.0, |x, y| {
        circle(x, y, mx, my, sun - rim).max(circle(x, y, half, half, sun - rim * 0.15))
    });
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(canvas: &Canvas, x: usize, y: usize) -> [u8; 4] {
        let i = (y * canvas.width + x) * 4;
        canvas.to_rgba()[i..i + 4].try_into().unwrap()
    }

    #[test]
    fn la_luna_tapa_el_centro_y_las_esquinas_son_transparentes() {
        for size in [16, 32, 256] {
            let canvas = mark(size, Mark::default());
            assert_eq!(pixel(&canvas, size / 2, size / 2), [0, 0, 0, 255], "{size}");
            assert_eq!(pixel(&canvas, 0, 0)[3], 0, "{size}");
        }
    }

    #[test]
    fn al_apartarse_la_luna_se_ve_el_sol() {
        let style = Mark { phase: 1.0, ..Mark::default() };
        let canvas = mark(64, style);
        let [r, g, b, a] = pixel(&canvas, 26, 38);
        assert_eq!((Rgb(r, g, b), a), (style.accent, 255));
    }

    #[test]
    fn premultiplicado_coherente() {
        let mut canvas = Canvas::new(1, 1);
        canvas.paint(Rgb(200, 100, 50), |_, _| 0.5);
        assert_eq!(canvas.to_bgra_premultiplied(), [25, 50, 100, 128]);
        assert_eq!(canvas.to_rgba(), [200, 100, 50, 128]);
    }

    #[test]
    fn un_texto_fuera_del_lienzo_no_rompe() {
        let mut canvas = Canvas::new(2, 2);
        canvas.stamp(Rgb::WHITE, 1, 1, &Stamp { width: 3, pixels: vec![255; 9] });
        assert_eq!(canvas.to_rgba()[12..16], [255; 4]);
    }

    #[test]
    fn la_tinta_de_un_texto() {
        let mut stamp = Stamp { width: 5, pixels: vec![0; 20] };
        assert_eq!(stamp.ink(), None);
        for i in [7, 11, 13] {
            stamp.pixels[i] = 200;
        }
        assert_eq!(stamp.ink(), Some((1..4, 1..3)));
    }
}
