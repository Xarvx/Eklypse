//! Saca de una carátula los colores que mejor la representan.
//!
//! No sirve el color medio (siempre marrón grisáceo) ni el más repetido (casi
//! siempre negro). Se agrupan los píxeles en OKLab y se eligen tres papeles: el
//! ambiente (qué tono domina), el acento (qué color salta a la vista) y un
//! contrapunto. Con una noche azul y un logo naranja, el fondo sale azul y los
//! botones naranjas, igual que en la carátula.

use serde::{Deserialize, Serialize};

use crate::color::{Oklab, Oklch, Rgb};

/// Colores que se guardan junto a cada juego para no recalcularlos nunca.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoverColors {
    /// Tono ambiente: tiñe el fondo.
    pub ground: Rgb,
    /// El color que salta a la vista: botones, estados y rayos.
    pub accent: Rgb,
    /// Contrapunto con otro tono, para la base de la corona.
    pub second: Rgb,
}

impl CoverColors {
    /// Colores de Eklypse cuando no hay ningún juego: el azul del cielo en un
    /// eclipse total, el rosa de las protuberancias y el perla de la corona.
    pub const TOTALITY: Self = Self {
        ground: Rgb(0x1C, 0x25, 0x36),
        accent: Rgb(0xFF, 0x6B, 0x81),
        second: Rgb(0xEE, 0xF1, 0xF6),
    };

    /// Tema a partir de un solo color, para el modo de color de Windows.
    pub fn from_single(color: Rgb) -> Self {
        let lch = Oklch::from(color);
        Self { ground: color, accent: color, second: Oklch { h: lch.h + 28.0, ..lch }.to_rgb() }
    }
}

const MAX_SAMPLES: usize = 6_000;
const CLUSTERS: usize = 10;
const ROUNDS: usize = 8;

#[derive(Clone, Copy, Default)]
struct Cluster {
    center: Oklab,
    weight: f32,
}

/// Extrae los colores de una imagen RGBA8. `None` si no hay píxeles opacos.
pub fn extract(rgba: &[u8]) -> Option<CoverColors> {
    let samples = sample(rgba);
    if samples.is_empty() {
        return None;
    }
    let clusters = cluster(&samples);

    let best = clusters.iter().copied().max_by(|a, b| score(a).total_cmp(&score(b)))?;
    let accent = Oklch::from(best.center);

    // Carátula en blanco y negro: se devuelve su gris, sin inventar un tono.
    if accent.c < 0.025 {
        let gray = Oklch::new(0.82, accent.c.min(0.012), accent.h).to_rgb();
        return Some(CoverColors { ground: gray, accent: gray, second: gray });
    }

    // El ambiente lo marca la superficie, no la viveza: aquí sí cuenta un azul
    // muy oscuro que ocupa media carátula.
    let ground = clusters
        .iter()
        .map(|c| (Oklch::from(c.center), c.weight))
        .filter(|(lch, _)| lch.c > 0.018)
        .max_by(|a, b| {
            let mass = |(lch, w): &(Oklch, f32)| w * (0.25 + (lch.c / 0.08).min(1.0));
            mass(a).total_cmp(&mass(b))
        })
        .map_or(accent, |(lch, _)| lch);

    let second = clusters
        .iter()
        .copied()
        .filter(|c| {
            let lch = Oklch::from(c.center);
            lch.c > 0.05 && lch.hue_distance(accent) > 35.0 && c.weight > 0.01
        })
        .max_by(|a, b| score(a).total_cmp(&score(b)))
        .map_or_else(
            // Sin segundo tono real, uno vecino da profundidad sin desentonar.
            || Oklch { h: accent.h + 28.0, ..accent },
            |c| c.center.into(),
        );

    Some(CoverColors { ground: ground.to_rgb(), accent: accent.to_rgb(), second: second.to_rgb() })
}

fn sample(rgba: &[u8]) -> Vec<Oklab> {
    let pixels = rgba.len() / 4;
    // Paso impar: evita caer siempre en las mismas columnas de la imagen.
    let step = (pixels / MAX_SAMPLES).max(1) | 1;
    rgba.as_chunks::<4>()
        .0
        .iter()
        .step_by(step)
        .filter(|p| p[3] > 200)
        .map(|p| Oklab::from(Rgb(p[0], p[1], p[2])))
        .collect()
}

/// k-means con siembra determinista: la misma carátula da siempre el mismo tema.
fn cluster(samples: &[Oklab]) -> Vec<Cluster> {
    let mut centers: Vec<Oklab> = Vec::with_capacity(CLUSTERS);
    centers.push(samples[samples.len() / 2]);
    let mut nearest: Vec<f32> = samples.iter().map(|s| s.distance_sq(centers[0])).collect();
    while centers.len() < CLUSTERS {
        // Siembra por el punto más lejano, que garantiza separar los tonos raros.
        let Some((index, distance)) =
            nearest.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            break;
        };
        if distance < 1e-4 {
            break;
        }
        let center = samples[index];
        centers.push(center);
        for (d, s) in nearest.iter_mut().zip(samples) {
            *d = d.min(s.distance_sq(center));
        }
    }

    let mut sums = vec![(Oklab::default(), 0u32); centers.len()];
    for _ in 0..ROUNDS {
        sums.fill((Oklab::default(), 0));
        for s in samples {
            let index = (0..centers.len())
                .min_by(|&a, &b| s.distance_sq(centers[a]).total_cmp(&s.distance_sq(centers[b])))
                .unwrap_or(0);
            let (sum, count) = &mut sums[index];
            sum.l += s.l;
            sum.a += s.a;
            sum.b += s.b;
            *count += 1;
        }
        for (center, (sum, count)) in centers.iter_mut().zip(&sums) {
            if *count > 0 {
                let n = *count as f32;
                *center = Oklab { l: sum.l / n, a: sum.a / n, b: sum.b / n };
            }
        }
    }

    let total = samples.len() as f32;
    centers
        .into_iter()
        .zip(sums)
        .map(|(center, (_, count))| Cluster { center, weight: count as f32 / total })
        .filter(|c| c.weight > 0.0)
        .collect()
}

fn score(cluster: &Cluster) -> f32 {
    let lch = Oklch::from(cluster.center);
    let presence = cluster.weight.powf(0.45);
    let vivid = (lch.c / 0.13).min(1.4).powf(1.2);
    // Muy oscuro o casi blanco no sirve de acento aunque ocupe media carátula.
    let light = smooth(0.18, 0.45, lch.l) * (1.0 - 0.7 * smooth(0.90, 0.99, lch.l));
    presence * (vivid + 0.02) * (light + 0.05)
}

fn smooth(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(parts: &[(Rgb, usize)]) -> Vec<u8> {
        parts
            .iter()
            .flat_map(|&(c, n)| std::iter::repeat_n([c.0, c.1, c.2, 255], n))
            .flatten()
            .collect()
    }

    #[test]
    fn gana_el_color_vivo_aunque_el_negro_domine() {
        let img = image(&[
            (Rgb(8, 8, 10), 7_000),
            (Rgb(230, 60, 50), 1_500),
            (Rgb(120, 118, 115), 1_500),
        ]);
        let accent = Oklch::from(extract(&img).unwrap().accent);
        let red = Oklch::from(Rgb(230, 60, 50));
        assert!(accent.hue_distance(red) < 12.0, "{accent:?}");
        assert!(accent.c > 0.12);
    }

    #[test]
    fn el_segundo_color_es_de_otro_tono() {
        let img = image(&[
            (Rgb(10, 14, 30), 5_000),
            (Rgb(20, 170, 190), 3_000),
            (Rgb(240, 150, 40), 1_500),
        ]);
        let colors = extract(&img).unwrap();
        let (a, b) = (Oklch::from(colors.accent), Oklch::from(colors.second));
        assert!(a.hue_distance(b) > 35.0, "{a:?} {b:?}");
    }

    #[test]
    fn el_ambiente_es_el_tono_dominante_y_no_el_del_logo() {
        let img =
            image(&[(Rgb(18, 32, 74), 8_000), (Rgb(250, 140, 40), 900), (Rgb(240, 240, 240), 600)]);
        let colors = extract(&img).unwrap();
        let (ground, accent) = (Oklch::from(colors.ground), Oklch::from(colors.accent));
        assert!(ground.hue_distance(Rgb(18, 32, 74).into()) < 15.0, "{ground:?}");
        assert!(accent.hue_distance(Rgb(250, 140, 40).into()) < 15.0, "{accent:?}");
    }

    #[test]
    fn en_blanco_y_negro_no_inventa_color() {
        let img = image(&[(Rgb(20, 20, 20), 4_000), (Rgb(220, 220, 220), 4_000)]);
        assert!(Oklch::from(extract(&img).unwrap().accent).c < 0.02);
    }

    #[test]
    fn es_determinista_y_tolera_entradas_vacias() {
        let img = image(&[(Rgb(200, 40, 160), 900), (Rgb(30, 60, 200), 900)]);
        assert_eq!(extract(&img), extract(&img));
        assert_eq!(extract(&[]), None);
        assert_eq!(extract(&[255, 0, 0, 0]), None, "transparente");
    }
}
