//! El eclipse: el búfer en vivo.
//!
//! La carátula del juego es el sol. A su alrededor está la corona: un rayo por
//! cada segundo guardado, tan largo como fuerte sonó. La posición más reciente
//! avanza como un segundero y pisa el segundo más viejo, que es exactamente lo
//! que hace la memoria circular por debajo. La luna solo pasa por delante para
//! cambiar una carátula por otra, como cuenta [`crate::transit`].

use std::f32::consts::{FRAC_PI_2, TAU};

use egui::epaint::Vertex;
use egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, TextureId, Vec2, pos2, vec2};

use crate::skin::{Skin, mix, settle, smooth};

/// Más rayos que esto se empastan: cada uno pasa a valer varios segundos.
const MAX_RAYS: usize = 120;

/// Una imagen y su tamaño.
type Image = (TextureId, Vec2);

/// Lo que se ve en el sitio del sol.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Sun {
    /// No hay juego: solo queda el hueco donde irá.
    Empty,
    /// El color, sin carátula.
    Plain,
    Cover(Image),
}

pub struct Dial<'a> {
    pub center: Pos2,
    /// Radio del sol.
    pub sun: f32,
    pub face: Sun,
    /// Cuánto luce: 1 capturando, menos si está parado.
    pub light: f32,
    /// Volumen de cada segundo, del más antiguo al más reciente.
    pub levels: &'a [u8],
    pub capacity: usize,
    /// Segundos que ha dado la aguja desde que empezó.
    pub head: usize,
    /// Si está pasando la luna, por dónde va: de 1, por donde entra, a -1, por
    /// donde sale. En 0 lo tapa todo.
    pub moon: Option<f32>,
    /// De 0 a 1, cuánto se ha desplegado la corona.
    pub bloom: f32,
}

/// Un rayo ya colocado, para poder llevarlo volando hasta la tira de un clip.
#[derive(Clone, Copy, Debug)]
pub struct Ray {
    pub from: Pos2,
    pub to: Pos2,
    pub color: Color32,
}

/// Por dónde entra la luna, en radianes: desde arriba a la derecha.
const ENTRY: f32 = -0.72;

impl Dial<'_> {
    pub fn paint(&self, painter: &Painter, skin: &Skin) {
        for ray in self.rays(skin) {
            let width = self.ray_width();
            painter.line_segment([ray.from, ray.to], Stroke::new(width, ray.color));
        }
        // Con el sol tapado solo asoma un filo, y ahí queda mejor el color limpio.
        let seen = self.moon.map_or(1.0, |m| smooth(m.abs() / 0.08));
        match self.face {
            Sun::Empty => {
                painter.circle(self.center, self.sun, skin.raised, Stroke::new(2.0, skin.accent));
            }
            Sun::Plain => {
                let color = mix(skin.ground, skin.accent, 0.3 + 0.7 * self.light);
                painter.circle_filled(self.center, self.sun, color);
            }
            Sun::Cover(image) => {
                let under = mix(skin.ground, skin.accent, self.light * (1.0 - seen));
                painter.circle_filled(self.center, self.sun, under);
                picture(painter, self.center, self.sun, image, seen * self.light);
            }
        }
        if let Some(place) = self.moon {
            let way = vec2(ENTRY.cos(), ENTRY.sin()) * place * self.sun * 2.04;
            // En la totalidad queda un filo de sol, como el anillo de diamante.
            let rim = self.sun * 0.028;
            moon(painter, skin, (self.center, self.sun), way, self.sun - rim);
        }
    }

    fn slots(&self) -> usize {
        let capacity = self.capacity.max(1);
        capacity.div_ceil(capacity.div_ceil(MAX_RAYS))
    }

    fn ray_width(&self) -> f32 {
        (TAU * self.sun * 1.1 / self.slots() as f32 * 0.42).clamp(1.2, 3.4)
    }

    /// Todos los rayos, con el hueco del más antiguo tras la aguja.
    pub fn rays(&self, skin: &Skin) -> Vec<Ray> {
        let slots = self.slots();
        let per = self.capacity.max(1).div_ceil(MAX_RAYS);
        let filled = self.levels.len().div_ceil(per).min(slots);
        let head = self.head / per;
        (0..slots)
            .map(|slot| {
                // Antigüedad de lo que hay en esta posición: 0 es lo último.
                let age = (head + slots - 1 - slot % slots) % slots;
                let level = (age < filled)
                    .then(|| {
                        let end = self.levels.len() - (age * per).min(self.levels.len());
                        let start = end.saturating_sub(per);
                        self.levels[start..end].iter().copied().max()
                    })
                    .flatten();
                let angle = TAU * slot as f32 / slots as f32 - FRAC_PI_2;
                let way = vec2(angle.cos(), angle.sin());
                let start = self.sun * 1.075;
                let (length, tone) = match level {
                    Some(level) => {
                        let loud = f32::from(level) / 255.0;
                        let fresh = 1.0 - age as f32 / slots as f32;
                        let tone = mix(skin.corona, skin.accent, 0.15 + 0.85 * loud);
                        let seen = mix(skin.ground, tone, 0.35 + 0.65 * fresh);
                        (self.sun * (0.035 + 0.34 * loud), seen)
                    }
                    None => (self.sun * 0.03, skin.line),
                };
                let length = length * settle(self.bloom).max(0.08);
                let from = self.center + way * start;
                Ray { from, to: from + way * length, color: tone }
            })
            .collect()
    }
}

/// La luna solo se ve donde tapa algo: contra el cielo es invisible.
fn moon(painter: &Painter, skin: &Skin, sun: (Pos2, f32), shift: Vec2, radius: f32) {
    let shape = overlap(sun.0, sun.1 + 0.5, sun.0 + shift, radius);
    if shape.len() > 2 {
        painter.add(Shape::convex_polygon(shape, skin.moon, Stroke::NONE));
    }
}

/// Una imagen recortada en círculo.
fn picture(painter: &Painter, center: Pos2, radius: f32, (texture, size): Image, seen: f32) {
    if seen <= 0.0 {
        return;
    }
    let mut mesh = Mesh::with_texture(texture);
    // Recorte cuadrado, algo por encima del centro: ahí suele estar la cara.
    let (w, h) = if size.x < size.y { (1.0, size.x / size.y) } else { (size.y / size.x, 1.0) };
    let middle = pos2(0.5, 0.5 - (1.0 - h) * 0.22);
    let mut vertex = |offset: Vec2, radius: f32, alpha: f32| {
        let uv = middle + vec2(offset.x * w, offset.y * h) * 0.5;
        let color = Color32::WHITE.gamma_multiply(alpha);
        mesh.vertices.push(Vertex { pos: center + offset * radius, uv, color });
    };
    vertex(Vec2::ZERO, 0.0, seen);
    const SIDES: u32 = 96;
    for i in 0..SIDES {
        let a = TAU * i as f32 / SIDES as f32;
        let way = vec2(a.cos(), a.sin());
        // El último píxel se desvanece: así el borde no queda dentado.
        vertex(way, radius - 1.4, seen);
        vertex(way, radius - 0.2, 0.0);
    }
    for i in 0..SIDES {
        let (a, b) = (1 + i * 2, 1 + (i + 1) % SIDES * 2);
        mesh.add_triangle(0, a, b);
        mesh.add_triangle(a, a + 1, b);
        mesh.add_triangle(b, a + 1, b + 1);
    }
    painter.add(Shape::mesh(mesh));
}

/// Zona común de dos círculos, que siempre es convexa.
fn overlap(a: Pos2, ra: f32, b: Pos2, rb: f32) -> Vec<Pos2> {
    let gap = a.distance(b);
    if gap >= ra + rb {
        return Vec::new();
    }
    let ring = |c: Pos2, r: f32, from: f32, to: f32, steps: usize| {
        (0..=steps).map(move |i| {
            let t = from + (to - from) * i as f32 / steps as f32;
            c + vec2(t.cos(), t.sin()) * r
        })
    };
    if gap <= (ra - rb).abs() {
        let (c, r) = if ra < rb { (a, ra) } else { (b, rb) };
        return ring(c, r, 0.0, TAU * 127.0 / 128.0, 127).collect();
    }
    let way = (b - a).angle();
    let half = |r: f32, other: f32| {
        ((gap * gap + r * r - other * other) / (2.0 * gap * r)).clamp(-1.0, 1.0).acos()
    };
    let (ha, hb) = (half(ra, rb), half(rb, ra));
    let back = way + std::f32::consts::PI;
    let mut shape: Vec<_> =
        ring(a, ra, way - ha, way + ha, 64).chain(ring(b, rb, back - hb, back + hb, 64)).collect();
    // Dos puntos casi iguales no tienen una dirección fiable: al suavizar el borde
    // saldría un pico enorme.
    const NEAR: f32 = 0.25;
    shape.dedup_by(|next, last| next.distance(*last) < NEAR);
    while shape.len() > 1 && shape[0].distance(shape[shape.len() - 1]) < NEAR {
        shape.pop();
    }
    shape
}

/// La corona se desenrolla y se convierte en la tira del clip recién guardado.
pub fn unroll(painter: &Painter, rays: &[Ray], target: Rect, t: f32, width: f32) {
    let count = rays.len().max(1) as f32;
    for (i, ray) in rays.iter().enumerate() {
        let place = (i as f32 + 0.5) / count;
        // Salen uno detrás de otro, como el papel de un rollo.
        let own = smooth((t * 1.55 - place * 0.55).clamp(0.0, 1.0));
        let long = ray.from.distance(ray.to).min(target.height());
        let x = target.left() + target.width() * place;
        let end = [pos2(x, target.bottom() - long), pos2(x, target.bottom())];
        let lift = (own * std::f32::consts::PI).sin() * -26.0;
        let blend = |a: Pos2, b: Pos2| a.lerp(b, own) + vec2(0.0, lift);
        let fade = 1.0 - smooth((t - 0.86) / 0.14);
        painter.line_segment(
            [blend(ray.to, end[0]), blend(ray.from, end[1])],
            Stroke::new(width, ray.color.gamma_multiply(fade)),
        );
    }
}

/// Emblema de un perfil: un eclipse en miniatura con sus propios valores.
pub fn emblem(
    painter: &Painter,
    skin: &Skin,
    center: Pos2,
    radius: f32,
    look: &eklypse_core::profile::Emblem,
    image: Option<Image>,
) {
    let accent = crate::skin::color(look.color);
    let sun = if look.rays > 0 { radius * 0.72 } else { radius };
    for i in 0..look.rays {
        let t = f32::from(i) / f32::from(look.rays);
        let a = TAU * t - FRAC_PI_2;
        let way = vec2(a.cos(), a.sin());
        // Largos distintos pero siempre los mismos.
        let wave = eklypse_core::raster::MARK_RAYS[usize::from(i) * 7 % 30];
        let from = center + way * sun * 1.12;
        let to = from + way * (radius - sun * 1.12) * (0.35 + 0.65 * wave);
        let width = (radius * 0.05).clamp(1.0, 3.0);
        painter.line_segment([from, to], Stroke::new(width, accent));
    }
    painter.circle_filled(center, sun, accent);
    // Con imagen no hay luna: se ve entera.
    match image {
        Some(image) => picture(painter, center, sun, image, 1.0),
        None => {
            let angle = look.angle.to_radians();
            let shift = vec2(angle.cos(), angle.sin()) * sun * 2.04 * look.phase;
            moon(painter, skin, (center, sun), shift, sun * 0.93);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dial(levels: &[u8], capacity: usize, head: usize) -> Vec<f32> {
        let dial = Dial {
            center: Pos2::ZERO,
            sun: 100.0,
            face: Sun::Plain,
            light: 1.0,
            levels,
            capacity,
            head,
            moon: None,
            bloom: 1.0,
        };
        let skin = Skin::get(&egui::Context::default());
        dial.rays(&skin).iter().map(|r| r.from.distance(r.to)).collect()
    }

    #[test]
    fn la_aguja_pisa_lo_mas_viejo() {
        // Tres segundos guardados de cinco: los huecos van detrás.
        let rays = dial(&[10, 20, 255], 5, 3);
        assert!(rays[2] > rays[1] && rays[1] > rays[0]);
        assert!(rays[3] < rays[0] && rays[4] < rays[0]);
        // Lleno y tras dar la vuelta: lo último cae en la primera posición.
        let rays = dial(&[10, 10, 10, 10, 255], 5, 6);
        assert!(rays[0] > rays[1] * 2.0);
    }

    #[test]
    fn los_bufers_largos_agrupan_segundos() {
        assert_eq!(dial(&[], 600, 0).len(), 120);
        assert_eq!(dial(&[], 121, 0).len(), 61);
        assert_eq!(dial(&[5; 600], 600, 600).len(), 120);
    }

    #[test]
    fn la_luna_nunca_sale_del_sol() {
        for shift in [0.0, 3.0, 40.0, 120.0, 199.0] {
            let b = pos2(shift, 0.0);
            for p in overlap(Pos2::ZERO, 100.0, b, 97.0) {
                assert!(p.to_vec2().length() < 100.01 && p.distance(b) < 97.01);
            }
        }
        assert!(overlap(Pos2::ZERO, 100.0, pos2(198.0, 0.0), 97.0).is_empty());
    }

    #[test]
    fn el_borde_de_la_luna_no_tiene_picos() {
        for i in 0..4000 {
            let gap = i as f32 * 0.05;
            let shape =
                overlap(Pos2::ZERO, 100.0, vec2(0.75, -0.66).normalized().to_pos2() * gap, 97.0);
            let next = |i: usize| shape[(i + 1) % shape.len()];
            for (i, p) in shape.iter().enumerate() {
                assert!(p.distance(next(i)) > 0.2 || shape.len() < 3, "a {gap}: {p:?}");
            }
        }
    }
}
