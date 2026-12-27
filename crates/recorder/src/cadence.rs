//! Reparte las imágenes del juego sobre la línea de tiempo del vídeo y decide
//! cuándo merece la pena volver a mirar la pantalla.
//!
//! Mirar cuesta CPU aunque no haya nada nuevo, y esperar dentro de la llamada de
//! Windows es peor: mientras dura, nadie más puede usar la GPU desde este
//! proceso, ni siquiera el codificador. Por eso se duerme fuera y se procura
//! despertar justo después de que el juego haya dibujado.

use std::ops::Range;

use crate::SECOND;

/// Lo que se ha visto al mirar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sight {
    /// Una imagen nueva y el momento en que se mostró.
    Image(i64),
    /// Lo mismo de antes con el puntero en otro sitio.
    Pointer,
    Nothing,
}

/// Qué hacer después de mirar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    /// Huecos que se llenan antes, repitiendo la imagen anterior.
    pub repeats: Range<i64>,
    /// Momento del vídeo que ocupa la imagen recién vista. `None`: sobra.
    pub draw: Option<i64>,
    /// Cuándo volver a mirar.
    pub wake: i64,
}

#[derive(Debug)]
pub struct Cadence {
    fps: i64,
    constant: bool,
    /// Siguiente hueco libre.
    next: i64,
    /// Última imagen colocada.
    last: i64,
    /// Última imagen vista.
    seen: i64,
    /// Separación entre las imágenes del juego, tirando a corta.
    gap: i64,
}

/// Más huecos seguidos que esto no son un tirón: es que no hubo imagen.
const MAX_REPEATS: i64 = 6;
/// Lo que tarda en poder leerse una imagen desde que se muestra.
const MARGIN: i64 = SECOND * 15 / 10_000;

impl Cadence {
    pub fn new(fps: u32, constant: bool) -> Self {
        let fps = i64::from(fps.max(1));
        Self { fps, constant, next: 0, last: 0, seen: 0, gap: SECOND / fps }
    }

    fn period(&self) -> i64 {
        SECOND / self.fps
    }

    /// Momento en el que empieza un hueco.
    pub fn time_of(&self, slot: i64) -> i64 {
        (slot * SECOND + self.fps / 2) / self.fps
    }

    pub fn turn(&mut self, sight: Sight, now: i64) -> Turn {
        let period = self.period();
        let quiet = now - self.seen;
        let mut turn = Turn { repeats: 0..0, draw: None, wake: 0 };
        match sight {
            Sight::Image(shown) => {
                // El vídeo nunca va hacia atrás.
                let shown = shown.max(self.seen);
                // Se acorta de golpe y se alarga poco a poco: despertar tarde
                // puede costar una imagen y despertar pronto, casi nada.
                self.gap = (shown - self.seen).min(self.gap + period / 8).min(period * 4);
                self.seen = shown;
                self.place(shown, &mut turn);
                let expected = shown + (self.gap * 15 / 16).max(period);
                turn.wake = expected.max(self.time_of(self.next)) + MARGIN;
            }
            // Con el juego quieto manda el puntero. En marcha solo aprovecha los
            // huecos que sobran, para no quitarle el sitio a una imagen.
            Sight::Pointer if quiet > period * 3 => {
                self.place(now, &mut turn);
                turn.wake = now + period / 3;
            }
            Sight::Pointer | Sight::Nothing => {
                self.fill(now, &mut turn);
                if sight == Sight::Pointer && !turn.repeats.is_empty() {
                    turn.repeats.end -= 1;
                    turn.draw = Some(self.time_of(turn.repeats.end));
                }
                turn.wake = now + if quiet > period * 6 { period } else { period / 3 };
            }
        }
        turn.wake = turn.wake.max(now + period / 4);
        turn
    }

    /// Busca sitio a una imagen. Si llega demasiado pronto, sobra.
    fn place(&mut self, time: i64, turn: &mut Turn) {
        let period = self.period();
        // Si el juego va a la misma velocidad que el clip, sus imágenes caen
        // siempre cerca del borde entre dos huecos y un redondeo simple iría
        // saltando y repitiendo. Con este margen se quedan en el siguiente. Es
        // asimétrico para no adelantar las de un juego que va al doble.
        let offset = time - self.time_of(self.next);
        let slot = if (-period * 45 / 100..period * 9 / 10).contains(&offset) {
            self.next
        } else {
            (time * self.fps + SECOND / 2) / SECOND
        };
        let started = self.next > 0;
        if slot < self.next || (!self.constant && started && time - self.last < period / 2) {
            return;
        }
        if self.constant && started && slot - self.next <= MAX_REPEATS {
            turn.repeats = self.next..slot;
        }
        self.next = slot + 1;
        self.last = if self.constant { self.time_of(slot) } else { time };
        turn.draw = Some(self.last);
    }

    /// Da por perdidos los huecos en los que ya no puede caer ninguna imagen. En
    /// modo variable basta uno por segundo, para que el búfer siga avanzando con
    /// la pantalla quieta.
    fn fill(&mut self, now: i64, turn: &mut Turn) {
        let limit = if self.constant { self.period() } else { 0 };
        let end = (now - limit).max(0) * self.fps / SECOND + 1;
        let soon = !self.constant && now - self.last < SECOND;
        if self.next == 0 || end <= self.next || soon {
            return;
        }
        let whole = self.constant && end - self.next <= MAX_REPEATS;
        turn.repeats = if whole { self.next } else { end - 1 }..end;
        self.next = end;
        self.last = self.time_of(end - 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PERIOD: i64 = SECOND / 60;

    struct Clip {
        /// Momento en el vídeo e imagen del juego que se ve.
        frames: Vec<(i64, usize)>,
        looks: usize,
        seconds: f64,
    }

    impl Clip {
        /// Imágenes distintas por segundo.
        fn distinct(&self) -> f64 {
            let mut shown: Vec<_> = self.frames.iter().map(|f| f.1).collect();
            shown.dedup();
            shown.len() as f64 / self.seconds
        }

        fn even(&self) -> bool {
            self.frames.windows(2).all(|w| (w[1].0 - w[0].0 - PERIOD).abs() <= 1)
        }
    }

    /// Recorre un juego inventado como lo haría el bucle de captura: solo ve lo
    /// último que se ha mostrado y siempre despierta un poco tarde.
    fn play(cadence: &mut Cadence, shown: &[i64]) -> Clip {
        let (start, end) = (shown[0], shown[shown.len() - 1]);
        let (mut now, mut next, mut last, mut looks) = (start, 0, 0, 0);
        let mut frames = Vec::new();
        while now < end {
            looks += 1;
            let before = next;
            while next < shown.len() && shown[next] + SECOND / 2000 <= now {
                next += 1;
            }
            let sight = if next > before { Sight::Image(shown[next - 1]) } else { Sight::Nothing };
            let turn = cadence.turn(sight, now);
            frames.extend(turn.repeats.map(|slot| (cadence.time_of(slot), last)));
            if let Some(time) = turn.draw {
                last = next - 1;
                frames.push((time, last));
            }
            assert!(turn.wake > now);
            now = turn.wake + (looks as i64 * 7919) % 6000 + 2000;
        }
        Clip { frames, looks, seconds: (end - start) as f64 / SECOND as f64 }
    }

    /// Un juego a `fps` con un temblor de hasta `jitter` milisegundos.
    fn game(fps: f64, jitter: f64) -> Vec<i64> {
        let mut noise = 12345u32;
        (0..(fps * 10.0) as i64)
            .map(|i| {
                noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12345);
                let shake = f64::from(noise >> 16 & 0x7FFF) / 16384.0 - 1.0;
                ((i as f64 / fps + 0.02 + shake * jitter / 1000.0) * SECOND as f64) as i64
            })
            .collect()
    }

    #[test]
    fn ninguna_velocidad_deja_huecos_ni_pierde_imagenes() {
        for (fps, jitter) in [
            (24.0, 1.0),
            (30.0, 0.5),
            (30.0, 6.0),
            (40.0, 1.0),
            (45.0, 6.0),
            (50.0, 1.0),
            (55.0, 3.0),
            (59.94, 0.5),
            (60.0, 0.3),
            (60.0, 2.0),
            (60.1, 0.5),
        ] {
            let mut c = Cadence::new(60, true);
            let clip = play(&mut c, &game(fps, jitter));
            assert!(clip.even(), "huecos a {fps}±{jitter}");
            let distinct = clip.distinct();
            assert!(distinct > fps * 0.985, "{fps}±{jitter}: solo {distinct:.1} distintas");
        }
    }

    #[test]
    fn un_juego_mas_rapido_que_el_clip_lo_llena_entero() {
        for fps in [75.0, 90.0, 120.0, 144.0, 240.0] {
            let mut c = Cadence::new(60, true);
            let clip = play(&mut c, &game(fps, 0.5));
            assert!(clip.even(), "huecos a {fps}");
            assert!(clip.distinct() > 59.0, "{fps}: {:.1} distintas", clip.distinct());
            let looks = clip.looks as f64 / clip.seconds;
            assert!(looks < 76.0, "{fps}: mira {looks:.0} veces por segundo");
        }
    }

    #[test]
    fn mira_poco_cuando_el_juego_es_regular() {
        for (fps, most) in [(30.0, 65.0), (40.0, 75.0), (60.0, 66.0)] {
            let mut c = Cadence::new(60, true);
            let clip = play(&mut c, &game(fps, 0.3));
            let looks = clip.looks as f64 / clip.seconds;
            assert!(looks < most, "{fps}: mira {looks:.0} veces por segundo");
        }
    }

    #[test]
    fn la_misma_velocidad_no_salta_ni_repite_caiga_donde_caiga() {
        for phase in 0..8 {
            let shown: Vec<_> = game(60.0, 1.5).iter().map(|t| t + phase * PERIOD / 8).collect();
            let clip = play(&mut Cadence::new(60, true), &shown);
            let twice = clip.frames.windows(2).filter(|w| w[0].1 == w[1].1).count();
            assert!(clip.even() && twice <= 2, "fase {phase}: {twice} repetidas");
        }
    }

    #[test]
    fn un_tiron_del_juego_se_rellena_y_no_descoloca_lo_demas() {
        let mut shown = game(60.0, 0.5);
        shown.drain(200..230);
        let clip = play(&mut Cadence::new(60, true), &shown);
        assert!(clip.even());
        let longest = clip.frames.chunk_by(|a, b| a.1 == b.1).map(<[_]>::len).max();
        assert!((29..=32).contains(&longest.unwrap()), "{longest:?}");
    }

    #[test]
    fn variable_respeta_los_tiempos_reales() {
        let shown = game(40.0, 4.0);
        let clip = play(&mut Cadence::new(60, false), &shown);
        assert!(clip.distinct() > 39.5);
        assert!(clip.frames.iter().all(|(time, image)| *time == shown[*image]));
        // Y con un juego muy rápido no se queda a medias.
        let clip = play(&mut Cadence::new(60, false), &game(144.0, 0.5));
        assert!((57.0..61.0).contains(&clip.distinct()), "{:.1}", clip.distinct());
    }

    #[test]
    fn con_la_pantalla_quieta_el_tiempo_sigue_y_casi_no_se_mira() {
        for (constant, least, most) in [(true, 595, 601), (false, 9, 11)] {
            let mut c = Cadence::new(60, constant);
            let clip = play(&mut c, &[SECOND / 10, SECOND / 10 + 10 * SECOND]);
            assert!((least..=most).contains(&clip.frames.len()), "{}", clip.frames.len());
            assert!(clip.frames.windows(2).all(|w| w[1].0 > w[0].0));
            assert!(clip.looks < 640, "{}", clip.looks);
        }
    }

    #[test]
    fn el_puntero_no_le_quita_el_sitio_al_juego() {
        // El ratón se mueve sin parar y el juego dibuja a 40.
        let mut c = Cadence::new(60, true);
        let shown = game(40.0, 1.0);
        let (mut now, mut next, mut images, mut pointers) = (shown[0], 0, 0, 0);
        while next < shown.len() - 1 {
            let before = next;
            while shown[next] + SECOND / 2000 <= now {
                next += 1;
            }
            let fresh = next > before;
            let sight = if fresh { Sight::Image(shown[next - 1]) } else { Sight::Pointer };
            let turn = c.turn(sight, now);
            match turn.draw {
                Some(_) if fresh => images += 1,
                Some(_) => pointers += 1,
                None => {}
            }
            now = turn.wake + 3000;
        }
        assert!(images >= shown.len() - 4, "{images} de {}", shown.len());
        assert!(pointers > 50, "{pointers}");
    }

    #[test]
    fn con_el_juego_quieto_manda_el_puntero() {
        let mut c = Cadence::new(60, true);
        c.turn(Sight::Image(0), 0);
        let mut now = SECOND / 5;
        let mut drawn = 0;
        for _ in 0..180 {
            let turn = c.turn(Sight::Pointer, now);
            drawn += u32::from(turn.draw.is_some());
            now = turn.wake;
        }
        assert!((58..=62).contains(&drawn), "{drawn} en un segundo");
    }
}
