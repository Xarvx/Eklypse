//! El paso de la luna por delante del sol.
//!
//! La carátula está siempre a la vista. Solo cuando hay que poner otra, o
//! quitarla porque el juego se ha cerrado, la luna entra por un lado, la tapa y
//! sale por el contrario. El cambio se hace mientras no se ve.

use std::path::PathBuf;

use crate::skin::smooth;

/// Lo que puede ocupar el sitio del sol.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Face {
    /// No hay nada que capturar.
    #[default]
    Empty,
    /// Un juego sin carátula: solo su color.
    Plain(String),
    Cover(PathBuf),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Step {
    /// La luna está fuera.
    #[default]
    Clear,
    /// Entra desde ese instante.
    In(f64),
    Total(f64),
    Out(f64),
}

/// Reparto del tiempo entre entrar, tapar y salir.
const IN: f32 = 0.42;
const TOTAL: f32 = 0.10;
const OUT: f32 = 0.48;
/// Lo que se espera con el sol tapado a que la carátula nueva esté cargada.
const PATIENCE: f64 = 1.5;
/// Al abrir la ventana con un juego en marcha no hay nada que tapar: la luna ya
/// está puesta y solo se aparta.
const NEWBORN: f64 = 1.0;

#[derive(Debug, Default)]
pub struct Transit {
    face: Face,
    step: Step,
    born: Option<f64>,
}

impl Transit {
    /// Lo que se ve ahora mismo.
    pub fn face(&self) -> &Face {
        &self.face
    }

    /// Avanza hacia `wanted` y devuelve dónde está la luna: 1 es fuera, por
    /// donde entra; 0, tapando; y -1, fuera por donde sale. `None` si no hay
    /// nada en marcha.
    pub fn pass(&mut self, wanted: &Face, ready: bool, now: f64, lasts: f32) -> Option<f32> {
        let born = *self.born.get_or_insert(now);
        if lasts <= 0.0 {
            self.face.clone_from(wanted);
            self.step = Step::Clear;
            return None;
        }
        let since = |from: f64, part: f32| ((now - from) as f32 / (part * lasts)).clamp(0.0, 1.0);
        loop {
            match self.step {
                Step::Clear if self.face == *wanted => return None,
                Step::Clear => {
                    let new = self.face == Face::Empty && now - born < NEWBORN;
                    self.step = if new { Step::Total(now) } else { Step::In(now) };
                }
                Step::In(from) => {
                    let t = since(from, IN);
                    if t < 1.0 {
                        return Some(1.0 - smooth(t));
                    }
                    self.step = Step::Total(now);
                }
                Step::Total(from) => {
                    // Mientras no se ve, se puede cambiar de idea sin que se note.
                    self.face.clone_from(wanted);
                    if since(from, TOTAL) < 1.0 || (!ready && now - from < PATIENCE) {
                        return Some(0.0);
                    }
                    self.step = Step::Out(now);
                }
                Step::Out(from) => {
                    let t = since(from, OUT);
                    if t < 1.0 {
                        return Some(-smooth(t));
                    }
                    self.step = Step::Clear;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cover(name: &str) -> Face {
        Face::Cover(name.into())
    }

    /// Recorre un cambio a 60 por segundo: posición de la luna y lo que se ve.
    fn play(transit: &mut Transit, wanted: &Face, from: f64, ready: f64) -> Vec<(f32, Face)> {
        let mut seen = Vec::new();
        for i in 0..600 {
            let now = from + f64::from(i) / 60.0;
            match transit.pass(wanted, now >= ready, now, 1.0) {
                Some(moon) => seen.push((moon, transit.face().clone())),
                None if i > 0 => break,
                None => {}
            }
        }
        seen
    }

    #[test]
    fn el_cambio_solo_ocurre_con_el_sol_tapado() {
        let mut transit = Transit { face: cover("a"), born: Some(0.0), ..Transit::default() };
        assert_eq!(transit.pass(&cover("a"), true, 5.0, 1.0), None, "en reposo no hay luna");
        let seen = play(&mut transit, &cover("b"), 10.0, 0.0);
        for (moon, face) in &seen {
            let expected = if *moon > 0.0 { cover("a") } else { cover("b") };
            assert_eq!(*face, expected, "con la luna en {moon}");
        }
        // Entra por un lado y sale por el otro, sin saltos ni pasos atrás.
        assert!(seen[0].0 > 0.99 && seen.last().unwrap().0 < -0.95);
        let steps: Vec<f32> = seen.windows(2).map(|w| w[0].0 - w[1].0).collect();
        assert!(steps.iter().all(|s| (0.0..0.09).contains(s)), "{steps:?}");
        assert!((55..=64).contains(&seen.len()), "{} fotogramas", seen.len());
        assert_eq!(transit.pass(&cover("b"), true, 20.0, 1.0), None);
    }

    #[test]
    fn al_cerrar_el_juego_la_luna_se_lleva_la_caratula() {
        let mut transit = Transit { face: cover("a"), born: Some(0.0), ..Transit::default() };
        let seen = play(&mut transit, &Face::Empty, 10.0, 0.0);
        assert_eq!(seen[0].1, cover("a"));
        assert_eq!(seen.last().unwrap().1, Face::Empty);
    }

    #[test]
    fn espera_tapado_a_que_cargue_pero_no_para_siempre() {
        let mut transit = Transit { face: cover("a"), born: Some(0.0), ..Transit::default() };
        let seen = play(&mut transit, &cover("b"), 10.0, 11.0);
        let hidden = seen.iter().filter(|s| s.0 == 0.0).count();
        assert!((30..40).contains(&hidden), "{hidden}");
        let seen = play(&mut transit, &cover("rota"), 20.0, f64::MAX);
        let hidden = seen.iter().filter(|s| s.0 == 0.0).count();
        assert!((88..=92).contains(&hidden), "{hidden}");
        assert_eq!(seen.last().unwrap().1, cover("rota"));
    }

    #[test]
    fn recien_abierta_la_ventana_solo_se_destapa() {
        let mut transit = Transit::default();
        assert_eq!(transit.pass(&Face::Empty, true, 0.0, 1.0), None);
        let seen = play(&mut transit, &cover("a"), 0.2, 0.0);
        assert!(seen.iter().all(|s| s.0 <= 0.0 && s.1 == cover("a")));
        // Con la ventana ya abierta, el primer juego sí la ve pasar entera.
        let mut transit = Transit::default();
        transit.pass(&Face::Empty, true, 0.0, 1.0);
        assert!(play(&mut transit, &cover("a"), 30.0, 0.0)[0].0 > 0.99);
    }

    #[test]
    fn sin_animaciones_cambia_al_momento() {
        let mut transit = Transit { face: cover("a"), born: Some(0.0), ..Transit::default() };
        assert_eq!(transit.pass(&cover("b"), false, 3.0, 0.0), None);
        assert_eq!(*transit.face(), cover("b"));
    }
}
