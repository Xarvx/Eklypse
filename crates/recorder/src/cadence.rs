//! Reparte los fotogramas del juego sobre la línea de tiempo del vídeo.

use crate::SECOND;

/// Qué hacer con el fotograma que acaba de llegar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    /// Repeticiones de la imagen anterior que hacen falta antes.
    pub repeats: u32,
    /// Momento del nuevo fotograma.
    pub time: i64,
}

#[derive(Debug)]
pub struct Cadence {
    fps: i64,
    constant: bool,
    /// Siguiente hueco libre en modo constante.
    next: i64,
    /// Último instante emitido en modo variable.
    last: Option<i64>,
}

/// Más huecos seguidos que esto no son un tirón: es que no hubo imagen.
const MAX_REPEATS: i64 = 6;

impl Cadence {
    pub fn new(fps: u32, constant: bool) -> Self {
        Self { fps: i64::from(fps.max(1)), constant, next: 0, last: None }
    }

    pub fn period(&self) -> i64 {
        SECOND / self.fps
    }

    fn time_of(&self, index: i64) -> i64 {
        (index * SECOND + self.fps / 2) / self.fps
    }

    /// Coloca un fotograma nuevo. `None`: llega demasiado pronto y sobra.
    pub fn place(&mut self, time: i64) -> Option<Slot> {
        let period = self.period();
        if !self.constant {
            if self.last.is_some_and(|last| time - last < period * 9 / 10) {
                return None;
            }
            self.last = Some(time);
            return Some(Slot { repeats: 0, time });
        }
        // Si el juego va a la misma velocidad que el clip, sus fotogramas caen
        // siempre cerca del borde entre dos huecos y un redondeo simple iría
        // saltando y repitiendo. Con este margen se quedan en el siguiente. Es
        // asimétrico para no adelantar los de un juego que va al doble.
        let offset = time - self.time_of(self.next);
        let index = if (-period * 45 / 100..period * 9 / 10).contains(&offset) {
            self.next
        } else {
            (time * self.fps + SECOND / 2) / SECOND
        };
        if index < self.next {
            return None;
        }
        let missing = index - self.next;
        let repeats = if self.next > 0 && missing <= MAX_REPEATS { missing } else { 0 };
        self.next = index + 1;
        Some(Slot { repeats: repeats as u32, time: self.time_of(index) })
    }

    /// Momentos en los que hay que repetir la imagen porque el juego no ha
    /// dibujado nada nuevo. `slot.repeats` cuenta hacia atrás desde `slot.time`.
    pub fn repeat_time(&self, slot: Slot, n: u32) -> i64 {
        let index = (slot.time * self.fps + SECOND / 2) / SECOND;
        self.time_of(index - i64::from(slot.repeats) + i64::from(n))
    }

    /// Sin imagen nueva: ¿toca repetir la última? En modo variable basta una por
    /// segundo, para que el búfer siga avanzando con la pantalla quieta.
    pub fn idle(&mut self, time: i64) -> Option<i64> {
        if self.constant {
            let due = self.time_of(self.next);
            if self.next == 0 || time < due + self.period() / 2 {
                return None;
            }
            let index = ((time * self.fps) / SECOND).max(self.next);
            let index = if index - self.next > MAX_REPEATS { index } else { self.next };
            self.next = index + 1;
            Some(self.time_of(index))
        } else {
            let last = self.last?;
            (time - last >= SECOND).then(|| {
                self.last = Some(time);
                time
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(cadence: &mut Cadence, times: impl Iterator<Item = i64>) -> Vec<i64> {
        let mut out = Vec::new();
        for t in times {
            if let Some(slot) = cadence.place(t) {
                out.extend((0..slot.repeats).map(|n| cadence.repeat_time(slot, n)));
                out.push(slot.time);
            }
        }
        out
    }

    fn evenly_spaced(times: &[i64]) -> bool {
        times.windows(2).all(|w| (w[1] - w[0] - SECOND / 60).abs() <= 1)
    }

    #[test]
    fn un_juego_a_120_sale_a_60_exactos() {
        let mut c = Cadence::new(60, true);
        let out = run(&mut c, (0..240).map(|i| i * SECOND / 120));
        assert_eq!(out.len(), 120);
        assert!(evenly_spaced(&out));
    }

    #[test]
    fn la_misma_velocidad_con_temblor_no_salta_ni_repite() {
        // El peor caso: justo en el borde entre dos huecos y con ±2 ms.
        for phase in [0, SECOND / 120, SECOND / 240] {
            let mut c = Cadence::new(60, true);
            let jitter = [0, 20_000, -20_000, 13_000, -7_000];
            let out = run(
                &mut c,
                (0..600).map(|i| i * SECOND / 60 + phase + jitter[i as usize % 5] + 20_000),
            );
            assert!((599..=601).contains(&out.len()), "{} con fase {phase}", out.len());
            assert!(evenly_spaced(&out[1..]));
        }
    }

    #[test]
    fn un_juego_a_40_se_rellena_hasta_60() {
        let mut c = Cadence::new(60, true);
        let out = run(&mut c, (0..80).map(|i| i * SECOND / 40));
        assert!((117..=120).contains(&out.len()), "{}", out.len());
        assert!(evenly_spaced(&out[1..]));
    }

    #[test]
    fn variable_respeta_los_tiempos_reales() {
        let mut c = Cadence::new(60, false);
        let out = run(&mut c, (0..40).map(|i| i * SECOND / 40));
        assert_eq!(out.len(), 40);
        assert_eq!(out[3], 3 * SECOND / 40);
        assert_eq!(c.idle(out[39] + SECOND / 2), None);
        assert!(c.idle(out[39] + SECOND).is_some());
    }

    #[test]
    fn con_la_pantalla_quieta_el_ritmo_constante_sigue() {
        let mut c = Cadence::new(60, true);
        c.place(0);
        let out: Vec<i64> = (1..=600).filter_map(|i| c.idle(i * SECOND / 300)).collect();
        assert!((118..=120).contains(&out.len()), "{}", out.len());
        assert!(evenly_spaced(&out));
    }
}
