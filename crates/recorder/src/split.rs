//! Las llamadas, que Windows no deja escuchar por separado.
//!
//! Al pedir el sonido de un proceso, lo que este marque como «comunicaciones» llega
//! mudo, y eso es justo lo que hacen los programas de llamadas. Donde sí está es en
//! lo que sale por los altavoces, revuelto con todo lo demás.
//!
//! Así que la llamada se saca por descarte: a lo que sale se le quita cada programa
//! que suene por ahí, que a los demás sí se los puede escuchar. Todo viene del mismo
//! motor de audio y coincide muestra a muestra, de modo que de ellos no queda ni
//! rastro. Solo hay que saber qué muestra de un flujo es cuál del otro. Es distinto
//! para cada programa y cambia cada vez que se abre un flujo, pero una vez abierto ya
//! no se mueve. Por eso se quitan de uno en uno: Windows también los da todos juntos,
//! pero cada cual con su propio desfase y sin manera de recolocarlos.

use std::collections::VecDeque;
use std::ops::Range;

use crate::SECOND;
use crate::mix::{CHANNELS, Stereo, add};
use crate::save::AUDIO_RATE;

const RATE: i64 = AUDIO_RATE as i64;

/// Se trabaja de 10 en 10 ms, como Windows.
const PIECE: usize = AUDIO_RATE as usize / 100;
type Piece = [Stereo; PIECE];
static QUIET: Piece = [[0.0; CHANNELS]; PIECE];

/// Lo máximo que se retiene el sonido mientras no se sepa separarlo.
pub const PATIENCE: i64 = 2 * SECOND;
/// Y cuando ya se ha visto que no hay manera.
const RESIGNED: i64 = SECOND / 5;
/// Lo que se conserva de cada flujo.
const KEEP: usize = AUDIO_RATE as usize * 5 / 2;

/// La hora que pone Windows a una misma muestra no es igual en los dos flujos: en el
/// de un programa va de 1 a 25 ms por detrás. Se busca bastante más allá.
const USUAL: i64 = RATE * 18 / 1000;
const BEFORE: i64 = RATE / 4;
const AFTER: i64 = RATE / 10;
/// En los altavoces sin volumen propio lo aplica Windows, y por el camino el sonido
/// se corre esto.
const LEAD: i64 = 64;
/// Por debajo de esto (−80 dB) es como si no sonara: hay programas que nunca callan
/// del todo.
const HUSH: f32 = 1e-4;

/// Un flujo tal como llega, con un número para cada muestra.
#[derive(Default)]
struct Tape {
    data: Vec<Stereo>,
    /// Número de la primera que se conserva.
    first: i64,
    /// Hora a la que acaba la última.
    end: i64,
    /// Número de la primera de la que ya no ha vuelto a sonar nada.
    calm: i64,
    /// Todos los paquetes son múltiplos de esto.
    grain: i64,
    /// Lo que se ha perdido por el camino.
    holes: VecDeque<Range<i64>>,
}

/// Un trozo de un flujo.
enum Part<'a> {
    Here(&'a Piece),
    /// Todavía no ha llegado, o no se sabe cuál es.
    Later,
    /// No se sabe qué sonaba.
    Gone,
}

impl Tape {
    fn last(&self) -> i64 {
        self.first + self.data.len() as i64
    }

    fn time(&self, sample: i64) -> i64 {
        self.end - (self.last() - sample) * SECOND / RATE
    }

    fn sample(&self, time: i64) -> i64 {
        self.last() - (self.end - time) * RATE / SECOND
    }

    /// Añade un paquete, o su hueco si no se sabe a qué volumen iba. Dice si se sigue
    /// sabiendo qué número le toca.
    fn put(&mut self, at: i64, sound: &[Stereo], scale: Option<f32>) -> bool {
        let gap = (at - self.end) * RATE / SECOND;
        let mut known = true;
        if self.grain != 0 && gap.abs() > RATE / 200 {
            // Lo que falta son paquetes enteros, pero la hora puede bailar.
            let lost = (gap as f64 / self.grain as f64).round() as i64 * self.grain;
            known = (0..RATE).contains(&lost);
            if known {
                self.lose(lost);
            } else {
                self.first = self.last();
                self.data.clear();
            }
        }
        self.grain = common(self.grain, sound.len() as i64);
        match scale {
            Some(scale) => self.data.extend(sound.iter().map(|s| s.map(|v| v * scale))),
            None => self.lose(sound.len() as i64),
        }
        self.end = at + sound.len() as i64 * SECOND / RATE;
        if sound.as_flattened().iter().any(|v| v.abs() > HUSH) {
            self.calm = self.last();
        }
        // De vez en cuando y no siempre: hay que mover todo lo demás.
        let old = self.data.len().saturating_sub(KEEP);
        if old > KEEP / 4 {
            self.data.drain(..old);
            self.first += old as i64;
        }
        while self.holes.front().is_some_and(|hole| hole.end <= self.first) {
            self.holes.pop_front();
        }
        known
    }

    fn lose(&mut self, count: i64) {
        self.holes.push_back(self.last()..self.last() + count);
        self.data.resize(self.data.len() + count as usize, [0.0; CHANNELS]);
    }

    fn read(&self, from: i64) -> Part<'_> {
        let to = from + PIECE as i64;
        if to > self.last() {
            return Part::Later;
        }
        if from < self.first || self.holes.iter().any(|h| h.start < to && from < h.end) {
            return Part::Gone;
        }
        let rest = &self.data[(from - self.first) as usize..];
        rest.first_chunk().map_or(Part::Later, Part::Here)
    }

    /// No ha sonado nada desde la muestra `from`, que se sepa.
    fn quiet_since(&self, from: i64) -> bool {
        self.calm <= from.max(self.first)
    }
}

/// Máximo común divisor.
fn common(a: i64, b: i64) -> i64 {
    if b == 0 { a } else { common(b, a % b) }
}

/// Los cambios bruscos de un trozo. Para comparar sirven mejor que la onda: los
/// graves se parecen a sí mismos 10 ms después, y los golpes no.
type Edges = [f32; PIECE];

fn edges(piece: &Piece) -> Edges {
    let mono = |s: &Stereo| s[0] + 0.5 * s[1];
    let mut out = [0.0; PIECE];
    for (to, pair) in out.iter_mut().zip(piece.windows(2)) {
        *to = mono(&pair[1]) - mono(&pair[0]);
    }
    out
}

/// Suma de productos. Por carriles, para que el procesador haga varios a la vez.
fn dot(a: &Edges, b: &Edges) -> f64 {
    let mut sums = [0.0; 8];
    for (a, b) in a.as_chunks::<8>().0.iter().zip(b.as_chunks::<8>().0) {
        for (sum, (a, b)) in sums.iter_mut().zip(a.iter().zip(b)) {
            *sum += f64::from(*a) * f64::from(*b);
        }
    }
    sums.iter().sum()
}

/// Cuánto hay de un programa en lo que sale por los altavoces.
///
/// Lo que estorba es la llamada, que puede sonar mucho más que él. Pero nadie habla
/// siempre igual de fuerte: cuanto más suena todo en un trozo, menos cuenta.
#[derive(Clone, Copy, Default)]
struct Score {
    /// Lo que suena el programa, y lo que de ello se encuentra fuera.
    own: f64,
    found: f64,
    pieces: f64,
    /// Al quitarlo no queda nada: encaja sin discusión.
    exact: bool,
}

impl Score {
    /// Lo máximo que cuenta un trozo en el que fuera casi no suena nada.
    const MOST: f64 = 10.0;

    /// Las fuerzas de lo de fuera, de lo que comparten y del programa.
    fn new(outer: f64, both: f64, own: f64) -> Self {
        if own < 1e-12 {
            return Self { pieces: 1.0, ..Self::default() };
        }
        let weight = outer.max(own / Self::MOST).recip();
        let exact = outer - 2.0 * both + own < own * 1e-6;
        Self { own: own * weight, found: both * weight, pieces: 1.0, exact }
    }

    fn add(&mut self, other: Self) {
        self.own += other.own;
        self.found += other.found;
        self.pieces += other.pieces;
    }

    /// Qué parte del programa está fuera: 1 si está entero.
    fn share(&self) -> f64 {
        if self.own > 0.0 { self.found / self.own } else { 0.0 }
    }

    /// Ya se ha oído bastante para fiarse de `share`.
    fn is_sure(&self) -> bool {
        // Medido con llamadas de verdad, el error es de unas 5 partes entre la raíz de
        // las muestras que cuentan: aquí, un 16 %.
        self.own * PIECE as f64 > 1000.0
    }
}

/// El sitio que destaca con claridad, aunque suenen más cosas a la vez.
fn likely(scores: &[Score]) -> Option<usize> {
    let share = |i: &usize| scores[*i].share();
    let best = (0..scores.len()).max_by(|a, b| share(a).total_cmp(&share(b)))?;
    let second = (0..scores.len()).filter(|i| *i != best).map(|i| share(&i)).fold(0.0, f64::max);
    let clear = (share(&best) - 1.0).abs() < 0.25 && second < share(&best) - 0.5;
    (scores[best].is_sure() && clear).then_some(best)
}

/// Dónde encaja un programa dentro de lo que sale.
enum Place {
    /// No ha llegado nada con que buscarlo.
    New,
    Unknown(Hunt),
    /// La muestra `n` de lo que sale es la `n + shift` del programa.
    Known {
        shift: i64,
        lately: Score,
    },
}

/// Se prueban muchos sitios a la vez, de `step` en `step`.
struct Hunt {
    from: i64,
    step: i64,
    scores: Vec<Score>,
    /// Lo que sale es mucho menos que lo que suena el programa: no es de fiar.
    faint: bool,
}

impl Hunt {
    fn new(step: i64, clock: i64) -> Self {
        let from = (clock - BEFORE).div_euclid(step) * step;
        let count = ((BEFORE + AFTER) / step + 2) * 2;
        Self { from, step, scores: vec![Score::default(); count as usize], faint: false }
    }

    /// El sitio número `i`.
    fn spot(&self, i: usize) -> i64 {
        self.from + self.step * (i as i64 / 2) + LEAD * (i as i64 % 2)
    }

    /// Lo que tiene que haber llegado para probar todos con el trozo `n`.
    fn needs(&self, n: i64) -> i64 {
        n + self.spot(self.scores.len() - 1) + PIECE as i64
    }

    /// Prueba con un trozo más: `sound` es el `n` de lo que sale. `usual` es el sitio
    /// que diría el reloj.
    fn find(&mut self, tape: &Tape, n: i64, sound: &Edges, usual: i64) -> Option<i64> {
        let outer = dot(sound, sound);
        let mut exact: Option<i64> = None;
        for i in 0..self.scores.len() {
            let shift = self.spot(i);
            let Part::Here(own) = tape.read(n + shift) else { continue };
            let own = edges(own);
            let score = Score::new(outer, dot(sound, &own), dot(&own, &own));
            self.scores[i].add(score);
            // Un tono puede encajar en varios sitios: vale el más normal.
            let closer = |old: i64| (shift - usual).abs() < (old - usual).abs();
            if score.exact && exact.is_none_or(closer) {
                exact = Some(shift);
            }
        }
        if self.tries() >= 100.0 {
            self.faint = self.scores.iter().all(|s| s.own > s.pieces * Score::MOST * 0.8);
        }
        exact.or_else(|| likely(&self.scores).map(|i| self.spot(i)))
    }

    fn tries(&self) -> f64 {
        self.scores.iter().map(|s| s.pieces).fold(0.0, f64::max)
    }
}

/// Otro programa que suena por los mismos altavoces.
struct Other {
    pid: u32,
    /// También se oye por su propio camino, y no puede sonar dos veces.
    chosen: bool,
    tape: Tape,
    place: Place,
    /// Siguiente muestra de lo que sale con la que falta por probar.
    compared: i64,
}

impl Other {
    /// Lo que hay que quitarle al trozo `n` de lo que sale.
    fn at(&self, n: i64) -> Part<'_> {
        match &self.place {
            Place::Known { shift, .. } => self.tape.read(n + shift),
            // Si no ha sonado, da igual dónde encaje.
            Place::Unknown(hunt)
                if hunt.needs(n) <= self.tape.last() && self.tape.quiet_since(n + hunt.from) =>
            {
                Part::Here(&QUIET)
            }
            _ => Part::Later,
        }
    }

    /// Busca dónde encaja con lo que haya llegado nuevo, quitando antes a los que ya
    /// se sabe dónde están. Dice si lo ha encontrado ahora.
    fn locate(&mut self, whole: &Tape, rest: [&[Self]; 2]) -> bool {
        if self.tape.grain == 0 || whole.grain == 0 {
            return false;
        }
        self.compared = self.compared.max(whole.first);
        // Todo lo atrasado de golpe haría llegar tarde a leer lo siguiente.
        for _ in 0..24 {
            let n = self.compared;
            let clock = self.tape.sample(whole.time(n)) - n;
            if let Place::New = self.place {
                self.place = Place::Unknown(Hunt::new(common(whole.grain, self.tape.grain), clock));
            }
            let Place::Unknown(hunt) = &mut self.place else { return false };
            // Con paquetes raros hay demasiados sitios: ni se intenta.
            if hunt.scores.len() >= 500 || hunt.needs(n) > self.tape.last() {
                return false;
            }
            let mut pace = 1;
            match whole.read(n) {
                Part::Later => return false,
                Part::Here(sound) if !self.tape.quiet_since(n + hunt.from) => {
                    let mut sound = *sound;
                    for other in rest.into_iter().flatten() {
                        if let Part::Here(own) = other.at(n) {
                            add(&mut sound, own, -1.0);
                        }
                    }
                    if let Some(shift) = hunt.find(&self.tape, n, &edges(&sound), clock + USUAL) {
                        self.place = Place::Known { shift, lately: Score::default() };
                        return true;
                    }
                    if hunt.tries() >= 1000.0 {
                        // Empezar de cero, y no enseguida: puede que nunca encaje.
                        hunt.scores.fill(Score::default());
                        pace = 1000;
                    }
                }
                _ => {}
            }
            self.compared += (PIECE * pace) as i64;
        }
        false
    }

    /// Comprueba que sigue en su sitio. `left` es lo que queda del trozo `n` después
    /// de quitarlo, y `power` su fuerza.
    fn check(&mut self, n: i64, left: &Edges, power: f64) {
        let Place::Known { shift, lately } = &mut self.place else { return };
        let Part::Here(own) = self.tape.read(n + *shift) else { return };
        let own = edges(own);
        let (both, own) = (dot(left, &own), dot(&own, &own));
        lately.add(Score::new(power + 2.0 * both + own, both + own, own));
        if lately.is_sure() && lately.pieces >= 50.0 {
            // Que falte una parte es normal: Windows baja el volumen cuando la suma se
            // pasa. Que no esté es que se ha perdido el sitio.
            if lately.share() < 0.3 {
                log::debug!("el programa {} ya no está en su sitio", self.pid);
                self.place = Place::New;
            } else {
                *lately = Score::default();
            }
        }
    }
}

/// Separa las llamadas de lo que sale por unos altavoces.
pub struct Split {
    /// Lo que sale.
    whole: Tape,
    others: Vec<Other>,
    patience: i64,
    /// Siguiente muestra de lo que sale que falta por entregar.
    next: i64,
}

impl Split {
    pub fn new() -> Self {
        Self { whole: Tape::default(), others: Vec::new(), patience: PATIENCE, next: 0 }
    }

    /// Programas elegidos que suenan por los mismos altavoces.
    pub fn chosen(&mut self, list: &[u32]) {
        self.others.retain(|other| !other.chosen || list.contains(&other.pid));
        list.iter().for_each(|pid| self.meet(*pid, true));
    }

    /// Otro programa, que nadie ha elegido, suena por los mismos altavoces.
    pub fn stranger(&mut self, pid: u32) {
        self.meet(pid, false);
    }

    /// Ese ya no.
    pub fn leave(&mut self, pid: u32) {
        self.others.retain(|other| other.chosen || other.pid != pid);
    }

    /// El flujo de ese programa se ha vuelto a abrir, y empieza a contar de nuevo.
    pub fn reopened(&mut self, pid: u32) {
        if let Some(other) = self.others.iter_mut().find(|other| other.pid == pid) {
            (other.tape, other.place) = (Tape::default(), Place::New);
        }
    }

    fn meet(&mut self, pid: u32, chosen: bool) {
        if self.others.iter().all(|other| other.pid != pid) {
            let (tape, place, compared) = (Tape::default(), Place::New, self.next);
            self.others.push(Other { pid, chosen, tape, place, compared });
            self.patience = PATIENCE;
        }
    }

    /// Lo que sale por los altavoces, y a qué volumen.
    pub fn put_whole(&mut self, at: i64, sound: &[Stereo], volume: f32) {
        // Con el volumen casi a cero no hay de dónde sacar nada.
        let scale = (volume > 0.003).then(|| volume.recip());
        if !self.whole.put(at, sound, scale) {
            self.others.iter_mut().for_each(|other| other.place = Place::New);
        }
    }

    /// Lo que suena un programa. No hace nada si no es uno de los que hay que quitar.
    pub fn put(&mut self, pid: u32, at: i64, sound: &[Stereo]) {
        if let Some(other) = self.others.iter_mut().find(|other| other.pid == pid)
            && !other.tape.put(at, sound, Some(1.0))
        {
            other.place = Place::New;
        }
    }

    /// Entrega lo que ya esté claro, con su hora. El último dato dice si es la llamada
    /// sola; si no, lleva también a los elegidos, porque no ha habido forma de
    /// separarla.
    pub fn run(&mut self, mut sink: impl FnMut(i64, &[Stereo], bool)) {
        self.locate();
        self.next = self.next.max(self.whole.first);
        loop {
            let n = self.next;
            let mut sound = match self.whole.read(n) {
                Part::Here(sound) => *sound,
                Part::Gone => {
                    self.next += PIECE as i64;
                    continue;
                }
                Part::Later => return,
            };
            let unclear = |other: &&Other| matches!(other.at(n), Part::Later);
            if self.others.iter().any(|other| unclear(&other)) {
                if self.whole.last() - n < self.patience * RATE / SECOND {
                    return;
                }
                if self.patience > RESIGNED {
                    log::debug!("de momento no hay forma de separar la llamada");
                    self.patience = RESIGNED;
                }
            }
            let time = self.whole.time(n);
            // Lo que nadie ha elegido, si no se sabe quitar, se cuela. Lo que ya se oye
            // por su camino no puede, porque saldría dos veces: entonces va todo.
            let twice = self.others.iter().find(|other| other.chosen && unclear(other));
            for other in self.others.iter().filter(|other| twice.is_none() || !other.chosen) {
                // Si se ha perdido un instante, mejor que se cuele a cortar la voz.
                if let Part::Here(own) = other.at(n) {
                    add(&mut sound, own, -1.0);
                }
            }
            let faint = |other: &Other| matches!(&other.place, Place::Unknown(h) if h.faint);
            if !twice.is_some_and(faint) {
                sink(time, &sound, twice.is_none());
            }
            if twice.is_none() {
                let left = edges(&sound);
                let power = dot(&left, &left);
                self.others.iter_mut().for_each(|other| other.check(n, &left, power));
            }
            self.next += PIECE as i64;
        }
    }

    fn locate(&mut self) {
        for i in 0..self.others.len() {
            let (before, rest) = self.others.split_at_mut(i);
            let Some((other, after)) = rest.split_first_mut() else { return };
            if !matches!(other.place, Place::Known { .. })
                && other.locate(&self.whole, [before, after])
            {
                log::debug!("ya se sabe quitar el programa {} de la llamada", other.pid);
                self.patience = PATIENCE;
            }
        }
    }

    /// Hora de lo primero que aún no está claro.
    pub fn pending(&self) -> Option<i64> {
        (self.next + PIECE as i64 <= self.whole.last()).then(|| self.whole.time(self.next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GAME: u32 = 1;
    const MUSIC: u32 = 2;

    /// Un motor de audio como el de Windows: todo avanza a la vez, de 10 en 10 ms, y
    /// cada flujo empieza a contar cuando se abre.
    struct Engine {
        pass: i64,
        split: Split,
        /// Volumen de los altavoces, y el que se cree que tienen.
        volume: (f32, f32),
        /// Lo que se corre el sonido en ellos.
        lead: i64,
        /// A qué volumen está el juego.
        level: f32,
        talk: fn(i64) -> f32,
        /// Lo que sale: número de muestra, sonido y si es la llamada sola.
        out: Vec<(i64, f32, bool)>,
    }

    /// Ruido que se puede volver a calcular en cualquier momento.
    fn noise(who: i64, n: i64) -> f32 {
        let mut x = (n as u64 ^ (who as u64) << 40).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        x ^= x >> 29;
        x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
        (x >> 40) as f32 / 16_777_216.0 - 0.5
    }

    fn game(n: i64) -> f32 {
        noise(1, n) * 0.3
    }

    /// La música empieza más tarde.
    fn music(n: i64) -> f32 {
        if n > 150 * 480 { noise(2, n) * 0.2 } else { 0.0 }
    }

    /// Habla a ratos, como una persona.
    fn talk(n: i64) -> f32 {
        if n / 9600 % 3 == 0 { 0.0 } else { noise(3, n) * 0.5 }
    }

    fn shout(n: i64) -> f32 {
        noise(3, n) * 1.2
    }

    /// Sube y baja a cada sílaba, sin llegar a callarse.
    fn chatter(n: i64) -> f32 {
        let syllable = (n as f64 / 48_000.0 * 4.0 * std::f64::consts::PI).sin().powi(4);
        shout(n) * (0.01 + 0.99 * syllable as f32)
    }

    impl Engine {
        fn new() -> Self {
            let mut split = Split::new();
            split.chosen(&[GAME]);
            split.stranger(MUSIC);
            let (volume, lead, level) = ((1.0, 1.0), 0, 1.0);
            Self { pass: 100, split, volume, lead, level, talk, out: Vec::new() }
        }

        fn samples(&self, back: i64, sound: impl Fn(i64) -> f32) -> Vec<Stereo> {
            let from = (self.pass - back) * PIECE as i64;
            (from..from + PIECE as i64).map(|n| [sound(n), sound(n) * 0.7]).collect()
        }

        fn whole(&mut self) {
            let (volume, lead, level, talk) = (self.volume.0, self.lead, self.level, self.talk);
            let all = |n| (game(n + lead) + music(n + lead)) * level + talk(n + lead);
            let sound = self.samples(0, |n| all(n) * volume);
            let at = self.pass * SECOND / 100 + self.pass % 3 * 700;
            self.split.put_whole(at, &sound, self.volume.1);
        }

        /// Lo de cada programa llega algunas vueltas más tarde y con otra hora.
        fn others(&mut self) {
            let level = self.level;
            for (pid, back, late, sound) in
                [(GAME, 4, 17, game as fn(i64) -> f32), (MUSIC, 2, 3, music)]
            {
                let at = (self.pass - back) * SECOND / 100 + SECOND * late / 1000;
                self.split.put(pid, at, &self.samples(back, |n| sound(n) * level));
            }
        }

        fn turns(&mut self, count: usize) -> &mut Self {
            for _ in 0..count {
                self.whole();
                self.others();
                self.pass += 1;
                let (out, lead) = (&mut self.out, self.lead);
                self.split.run(|at, sound, alone| {
                    let pass = (at + SECOND / 200).div_euclid(SECOND / 100);
                    for (i, s) in sound.iter().enumerate() {
                        assert!((s[1] - s[0] * 0.7).abs() < 1e-5, "los dos lados van juntos");
                        out.push((pass * PIECE as i64 + i as i64 + lead, s[0], alone));
                    }
                });
            }
            self
        }

        /// Unos paquetes que solo les faltan a los programas.
        fn miss(&mut self, count: usize) -> &mut Self {
            for _ in 0..count {
                self.whole();
                self.pass += 1;
            }
            self
        }

        /// Comprueba que lo que ha salido desde una vuelta es la llamada, entera, y dice
        /// en cuántas muestras se ha colado algo más.
        fn dirty(&mut self, from: i64) -> usize {
            self.out.retain(|(n, ..)| *n >= from * PIECE as i64);
            assert!(!self.out.is_empty());
            assert!(self.out.iter().all(|(.., alone)| *alone));
            assert!(self.out.windows(2).all(|w| w[1].0 == w[0].0 + 1), "ni falta ni sobra nada");
            self.out.iter().filter(|(n, s, _)| (s - (self.talk)(*n)).abs() > 1e-5).count()
        }
    }

    #[test]
    fn la_llamada_sale_limpia_y_entera() {
        let mut engine = Engine::new();
        engine.turns(200);
        assert!(engine.split.pending().is_some_and(|t| t > (engine.pass - 8) * SECOND / 100));
        // El primer instante es de antes de que hubiera con qué comparar.
        assert_eq!(engine.dirty(104), 0);
        assert!(engine.out.len() > 185 * PIECE, "{}", engine.out.len());
    }

    #[test]
    fn da_igual_el_volumen_de_los_altavoces() {
        let mut engine = Engine::new();
        (engine.volume, engine.lead) = ((0.36, 0.36), LEAD);
        assert_eq!(engine.turns(200).dirty(105), 0);
    }

    #[test]
    fn tambien_si_nadie_se_calla() {
        let mut engine = Engine::new();
        engine.talk = shout;
        assert_eq!(engine.turns(280).dirty(104), 0);
        assert!(engine.out.len() > 250 * PIECE, "{}", engine.out.len());
    }

    #[test]
    fn dos_programas_a_la_vez_desde_el_principio() {
        let mut engine = Engine::new();
        (engine.pass, engine.talk) = (200, chatter);
        assert_eq!(engine.turns(300).dirty(204), 0);
        assert!(engine.out.len() > 280 * PIECE, "{}", engine.out.len());
    }

    #[test]
    fn una_voz_mucho_mas_fuerte_que_el_juego_tampoco_estorba() {
        let mut engine = Engine::new();
        (engine.talk, engine.level) = (chatter, 0.05);
        assert_eq!(engine.turns(300).dirty(104), 0);
        assert!(engine.out.len() > 280 * PIECE, "{}", engine.out.len());
    }

    #[test]
    fn un_corte_no_la_descoloca() {
        let mut engine = Engine::new();
        engine.talk = shout;
        engine.turns(100).miss(7).turns(100).miss(1).turns(5).miss(2).turns(100);
        // Lo demás solo se cuela mientras no se sabe qué era.
        let dirty = engine.dirty(104);
        assert!((10 * PIECE..=18 * PIECE).contains(&dirty), "{dirty}");
        assert!(engine.out.len() > 300 * PIECE, "{}", engine.out.len());
    }

    #[test]
    fn aguanta_que_windows_baje_el_volumen_un_rato() {
        let mut engine = Engine::new();
        engine.turns(100);
        engine.volume.0 = 0.6;
        engine.turns(100);
        engine.volume.0 = 1.0;
        assert_eq!(engine.turns(100).dirty(310), 0);
    }

    #[test]
    fn si_el_juego_no_encaja_se_entrega_todo_pero_se_avisa() {
        // Unos altavoces con efectos propios: nada coincide con nada.
        let mut engine = Engine::new();
        (engine.volume.0, engine.talk) = (0.6, |_| 0.0);
        engine.turns(400);
        assert!(engine.out.len() > 370 * PIECE, "no se espera siempre: {}", engine.out.len());
        for (n, s, alone) in &engine.out {
            assert!(!alone && (s - (game(*n) + music(*n)) * 0.6).abs() < 1e-5, "{n}: {s}");
        }
    }

    #[test]
    fn lo_no_elegido_que_no_encaja_se_cuela_y_nada_mas() {
        let mut engine = Engine::new();
        // De la música se sabe que suena por ahí, y nunca llega nada.
        engine.split.leave(MUSIC);
        engine.split.stranger(3);
        engine.turns(400);
        assert!(engine.out.len() > 370 * PIECE, "no se espera siempre: {}", engine.out.len());
        engine.out.retain(|(n, ..)| *n >= 104 * PIECE as i64);
        for (n, s, alone) in &engine.out {
            assert!(*alone && (s - talk(*n) - music(*n)).abs() < 1e-5, "{n}: {s}");
        }
    }

    #[test]
    fn unos_altavoces_sin_volumen_no_callan_el_juego() {
        for volume in [(0.0, 0.0), (0.05, 1.0)] {
            let mut engine = Engine::new();
            engine.volume = volume;
            engine.turns(500);
            engine.out.retain(|(n, ..)| *n >= 105 * PIECE as i64);
            assert!(engine.out.is_empty(), "mejor nada que hacer pasar eso por el sonido");
        }
    }

    #[test]
    fn si_no_suena_nadie_mas_no_hay_que_esperar() {
        for quiet in [true, false] {
            let mut split = Split::new();
            if quiet {
                split.chosen(&[GAME]);
            }
            let mut count = 0;
            for pass in 0..60 {
                let at = pass * SECOND / 100;
                split.put_whole(at, &[[0.1; 2]; PIECE], 1.0);
                split.put(GAME, at, &QUIET);
                split.run(|_, sound, alone| {
                    assert!(alone && sound == [[0.1; 2]; PIECE]);
                    count += 1;
                });
            }
            assert!(count > if quiet { 40 } else { 59 }, "{count}");
        }
    }

    #[test]
    fn un_flujo_que_se_vuelve_a_abrir_se_busca_otra_vez() {
        let mut engine = Engine::new();
        engine.turns(100);
        engine.split.reopened(GAME);
        engine.miss(3).turns(100);
        // Solo se cuela lo que sonó mientras no se escuchaba.
        let dirty = engine.dirty(104);
        assert!((3 * PIECE..=8 * PIECE).contains(&dirty), "{dirty}");
        assert!(engine.out.len() > 185 * PIECE, "{}", engine.out.len());
    }

    #[test]
    fn un_siseo_que_no_se_oye_cuenta_como_silencio() {
        let mut engine = Engine::new();
        (engine.level, engine.talk) = (1e-4, shout);
        engine.turns(100);
        assert!(engine.out.len() > 80 * PIECE, "no hay que esperar: {}", engine.out.len());
        assert!(engine.out.iter().all(|(n, s, alone)| *alone && (s - shout(*n)).abs() < 1e-3));
    }

    #[test]
    fn se_sabe_quien_se_va_y_quien_llega() {
        let mut split = Split::new();
        let list = |split: &Split| -> Vec<(u32, bool)> {
            split.others.iter().map(|other| (other.pid, other.chosen)).collect()
        };
        split.stranger(5);
        split.chosen(&[1, 2]);
        split.chosen(&[2, 3]);
        split.stranger(5);
        assert_eq!(list(&split), [(5, false), (2, true), (3, true)]);
        split.leave(5);
        split.leave(2);
        assert_eq!(list(&split), [(2, true), (3, true)], "los elegidos no se van así");
    }
}
