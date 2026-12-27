//! Las teclas, el ratón y el mando que se dibujan en el clip.
//!
//! Aquí está todo lo que no depende del sistema: qué piezas hay, dónde van, cómo se
//! ven y qué trozos hay que volver a pintar cuando algo cambia. Quien lea las teclas
//! solo tiene que rellenar un [`Pressed`].
//!
//! Cada pieza se dibuja una vez, en reposo y encendida. Después, enseñar una tecla
//! pulsada es copiar unos pocos píxeles.

use std::ops::Range;

use crate::color::Rgb;
use crate::profile::{Board, Controls, Corner};
use crate::raster::{self, Canvas, Stamp};
use crate::theme::on_color;

/// Lo que se ve encendida, como poco, una tecla que solo se toca.
const HOLD: f32 = 0.07;
/// Lo que tarda en apagarse al soltarla.
const FADE: f32 = 0.13;
/// Lado de una tecla en un vídeo de 1080 líneas.
const UNIT: f32 = 46.0;
/// Hueco entre teclas, en teclas.
const GAP: f32 = 0.09;

/// Teclas por su sitio en el teclado, no por su letra: así vale para cualquier idioma.
/// Los números son los que da el propio teclado. Las que llevan un prefijo, como las
/// flechas, tienen además encendido el bit más alto.
pub mod key {
    pub const ESCAPE: u8 = 0x01;
    pub const TAB: u8 = 0x0F;
    pub const CTRL: u8 = 0x1D;
    pub const SHIFT: u8 = 0x2A;
    pub const RIGHT_SHIFT: u8 = 0x36;
    pub const ALT: u8 = 0x38;
    pub const SPACE: u8 = 0x39;
    pub const CAPS: u8 = 0x3A;
    pub const UP: u8 = 0xC8;
    pub const LEFT: u8 = 0xCB;
    pub const RIGHT: u8 = 0xCD;
    pub const DOWN: u8 = 0xD0;
    pub const RIGHT_CTRL: u8 = 0x9D;

    /// Las letras de un teclado estadounidense y la tecla que ocupan.
    pub const LETTERS: [(char, u8); 15] = [
        ('Q', 0x10),
        ('W', 0x11),
        ('E', 0x12),
        ('R', 0x13),
        ('T', 0x14),
        ('A', 0x1E),
        ('S', 0x1F),
        ('D', 0x20),
        ('F', 0x21),
        ('G', 0x22),
        ('Z', 0x2C),
        ('X', 0x2D),
        ('C', 0x2E),
        ('V', 0x2F),
        ('B', 0x30),
    ];

    pub fn letter(name: char) -> u8 {
        LETTERS.iter().find(|l| l.0 == name).map_or(0, |l| l.1)
    }

    /// Las cifras van del 1 al 9.
    pub fn digit(number: u8) -> u8 {
        number + 1
    }
}

/// Un conjunto de teclas.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Keys([u64; 4]);

impl Keys {
    pub fn set(&mut self, key: u8, on: bool) {
        let (slot, bit) = (usize::from(key) / 64, 1 << (key % 64));
        if on { self.0[slot] |= bit } else { self.0[slot] &= !bit }
    }

    pub fn has(&self, key: u8) -> bool {
        self.0[usize::from(key) / 64] >> (key % 64) & 1 == 1
    }

    pub fn any(&self) -> bool {
        self.0.iter().any(|part| *part != 0)
    }

    pub fn with(mut self, other: Self) -> Self {
        self.0.iter_mut().zip(other.0).for_each(|(a, b)| *a |= b);
        self
    }
}

/// Botones del ratón.
pub mod mouse {
    pub const LEFT: u8 = 1;
    pub const RIGHT: u8 = 2;
    pub const MIDDLE: u8 = 4;
    pub const BACK: u8 = 8;
    pub const FORWARD: u8 = 16;
}

/// Botones del mando, con los mismos números que usa Windows.
pub mod pad {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LEFT_STICK: u16 = 0x0040;
    pub const RIGHT_STICK: u16 = 0x0080;
    pub const LEFT_BUMPER: u16 = 0x0100;
    pub const RIGHT_BUMPER: u16 = 0x0200;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pad {
    pub buttons: u16,
    /// De −1 a 1, con el positivo hacia la derecha y hacia arriba.
    pub left: (f32, f32),
    pub right: (f32, f32),
    /// De 0 a 1.
    pub triggers: (f32, f32),
}

impl Pad {
    /// Alguien lo está usando. Las palancas gastadas nunca están quietas del todo.
    fn busy(&self) -> bool {
        let far = |(x, y): (f32, f32)| x.hypot(y) > 0.3;
        self.buttons != 0
            || far(self.left)
            || far(self.right)
            || self.triggers.0.max(self.triggers.1) > 0.2
    }
}

/// Todo lo que está pulsado, o se ha pulsado desde la última vez que se miró.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pressed {
    pub keys: Keys,
    pub buttons: u8,
    /// Lo que se ha movido el ratón desde entonces, hacia la derecha y hacia abajo.
    pub motion: (i32, i32),
    /// Pasos de la rueda; positivos hacia delante.
    pub wheel: i32,
    pub pad: Option<Pad>,
}

/// Un trozo de un dibujo: izquierda, arriba, ancho y alto.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

/// Dibujo en BGRA de 8 bits, sin premultiplicar.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<[u8; 4]>,
}

impl Picture {
    fn new(width: usize, height: usize) -> Self {
        Self { width, height, pixels: vec![[0; 4]; width * height] }
    }

    fn of(canvas: &Canvas) -> Self {
        let rgba = canvas.to_rgba();
        let pixels = rgba.as_chunks().0.iter().map(|[r, g, b, a]| [*b, *g, *r, *a]).collect();
        Self { width: canvas.width, height: canvas.height, pixels }
    }

    fn row(&self, x: usize, y: usize, width: usize) -> &[[u8; 4]] {
        &self.pixels[y * self.width + x..][..width]
    }

    fn row_mut(&mut self, x: usize, y: usize, width: usize) -> &mut [[u8; 4]] {
        &mut self.pixels[y * self.width + x..][..width]
    }

    /// El trozo que no es transparente y dónde empieza.
    fn trim(&self) -> (Self, usize, usize) {
        let (mut left, mut right, mut top, mut bottom) = (self.width, 0, self.height, 0);
        for (i, _) in self.pixels.iter().enumerate().filter(|(_, pixel)| pixel[3] > 0) {
            let (x, y) = (i % self.width, i / self.width);
            (left, right) = (left.min(x), right.max(x + 1));
            (top, bottom) = (top.min(y), bottom.max(y + 1));
        }
        let (width, height) = (right.saturating_sub(left), bottom.saturating_sub(top));
        let rows = (0..height).flat_map(|row| self.row(left, top + row, width));
        (Self { width, height, pixels: rows.copied().collect() }, left, top)
    }

    /// Pone encima otro dibujo, que tiene que caber.
    fn lay(&mut self, over: &Self, x: usize, y: usize) {
        for row in 0..over.height {
            let from = over.row(0, row, over.width);
            for (under, over) in self.row_mut(x, y + row, over.width).iter_mut().zip(from) {
                *under = cover(*under, *over);
            }
        }
    }
}

/// Un píxel encima de otro.
fn cover(under: [u8; 4], over: [u8; 4]) -> [u8; 4] {
    let a = u32::from(over[3]);
    if a == 0 {
        return under;
    }
    let below = u32::from(under[3]) * (255 - a) / 255;
    let total = a + below;
    let mix = |i: usize| ((u32::from(over[i]) * a + u32::from(under[i]) * below) / total) as u8;
    [mix(0), mix(1), mix(2), total as u8]
}

/// A medio camino entre dos píxeles; `t` va de 0 a 256.
fn between(a: [u8; 4], b: [u8; 4], t: u32) -> [u8; 4] {
    std::array::from_fn(|i| ((u32::from(a[i]) * (256 - t) + u32::from(b[i]) * t) >> 8) as u8)
}

/// Qué enciende una pieza.
#[derive(Clone, Copy, Debug, PartialEq)]
enum By {
    /// Cualquiera de las dos teclas.
    Key(u8, u8),
    Button(u8),
    /// La rueda, al pulsarla o al girarla hacia ese lado.
    Wheel(i32),
    Pad(u16),
    /// Un gatillo, según lo hundido que esté. El de la derecha si es `true`.
    Trigger(bool),
    Stick(bool),
    /// Hacia dónde se mueve el ratón.
    Motion,
}

/// Una pieza y cómo se ve.
struct Piece {
    by: By,
    area: Area,
    lit: Picture,
    /// Para las que se mueven: el botón suelto, dónde descansa y cuánto se aparta.
    knob: Option<(Picture, f32)>,
    /// Lo encendida que está, de 0 a 1, y lo que le queda de estarlo a la fuerza.
    level: f32,
    hold: f32,
    /// Dónde está ahora la que se mueve, de −1 a 1.
    at: (f32, f32),
    /// Lo último que se pintó de ella.
    drawn: (u32, i32, i32),
}

/// Teclado y ratón, o el mando: algo que se enseña entero o no se enseña.
pub struct Panel {
    /// Todo en reposo.
    base: Picture,
    /// Como está ahora.
    pub picture: Picture,
    pieces: Vec<Piece>,
    /// Lo que ha cambiado desde la última vez.
    pub dirty: Vec<Area>,
    /// Velocidad a la que se suele mover este ratón. Unos cuentan diez veces más que
    /// otros en el mismo recorrido.
    usual: f32,
}

/// Mide y dibuja en el tamaño que toca.
struct Pen<'a> {
    /// Lado de una tecla en píxeles.
    unit: f32,
    accent: Rgb,
    /// Dibuja un texto con ese alto de letra.
    text: &'a dyn Fn(&str, f32) -> Stamp,
}

/// Lo que lleva dibujado una tecla.
enum Sign {
    Text(String),
    Up,
    Down,
    Left,
    Right,
    Shift,
    Caps,
    Tab,
    Space,
    Nothing,
}

#[derive(Clone, Copy)]
struct Look {
    fill: (Rgb, f32),
    edge: (Rgb, f32),
    ink: Rgb,
}

type Point = (f32, f32);

impl Pen<'_> {
    fn look(&self, lit: bool) -> Look {
        if lit {
            let edge = (self.accent.mix(Rgb::WHITE, 0.4), 1.0);
            return Look { fill: (self.accent, 0.96), edge, ink: on_color(self.accent) };
        }
        Look { fill: (Rgb::BLACK, 0.52), edge: (Rgb::WHITE, 0.3), ink: Rgb::WHITE }
    }

    /// Dónde empieza la tecla que hay tras tantas otras.
    fn offset(&self, keys: f32) -> usize {
        (keys * (1.0 + GAP) * self.unit).round() as usize
    }

    /// Dónde acaban tantas teclas, con los huecos que haya entre ellas. Se mide de borde
    /// a borde para que, al redondear, ninguna se salga ni se descoloque.
    fn span(&self, keys: f32) -> usize {
        self.offset(keys) - (self.unit * GAP).round() as usize
    }

    /// Rellena una figura y le pone un borde fino por dentro.
    fn shape(&self, canvas: &mut Canvas, look: Look, sdf: impl Fn(f32, f32) -> f32) {
        let line = (self.unit * 0.04).max(1.0);
        canvas.fill(look.fill.0, look.fill.1, &sdf);
        canvas.fill(look.edge.0, look.edge.1, |x, y| (sdf(x, y) + line / 2.0).abs() - line / 2.0);
    }

    fn key(&self, size: (usize, usize), sign: &Sign, lit: bool) -> Picture {
        let mut canvas = Canvas::new(size.0, size.1);
        let (w, h) = (size.0 as f32, size.1 as f32);
        let look = self.look(lit);
        self.shape(&mut canvas, look, |x, y| raster::round_rect(x, y, w, h, self.unit * 0.17));
        self.sign(&mut canvas, sign, look.ink);
        Picture::of(&canvas)
    }

    fn sign(&self, canvas: &mut Canvas, sign: &Sign, ink: Rgb) {
        let (w, h) = (canvas.width as f32, canvas.height as f32);
        let lines: &[&[Point]] = match sign {
            Sign::Nothing => return,
            Sign::Text(words) => {
                let size = if words.chars().count() == 1 { 0.5 } else { 0.31 };
                self.write(canvas, words, size, (w / 2.0, h / 2.0), ink);
                return;
            }
            Sign::Up => {
                &[&[(0.0, 0.2), (0.0, -0.2)], &[(-0.17, -0.03), (0.0, -0.2), (0.17, -0.03)]]
            }
            Sign::Down => &[&[(0.0, -0.2), (0.0, 0.2)], &[(-0.17, 0.03), (0.0, 0.2), (0.17, 0.03)]],
            Sign::Left => {
                &[&[(0.2, 0.0), (-0.2, 0.0)], &[(-0.03, -0.17), (-0.2, 0.0), (-0.03, 0.17)]]
            }
            Sign::Right => {
                &[&[(-0.2, 0.0), (0.2, 0.0)], &[(0.03, -0.17), (0.2, 0.0), (0.03, 0.17)]]
            }
            Sign::Shift => &[ARROW],
            Sign::Caps => &[ARROW, &[(-0.1, 0.29), (0.1, 0.29)]],
            Sign::Tab => &[
                &[(-0.24, 0.0), (0.13, 0.0)],
                &[(-0.02, -0.15), (0.13, 0.0), (-0.02, 0.15)],
                &[(0.24, -0.15), (0.24, 0.15)],
            ],
            Sign::Space => &[&[(-0.42, -0.06), (-0.42, 0.1), (0.42, 0.1), (0.42, -0.06)]],
        };
        let at = |p: Point| (w / 2.0 + p.0 * self.unit, h / 2.0 + p.1 * self.unit);
        let thick = self.unit * 0.028;
        canvas.fill(ink, 0.95, |x, y| {
            let segments = lines.iter().flat_map(|line| line.windows(2));
            let near = segments.map(|s| raster::capsule(x, y, at(s[0]), at(s[1]), thick));
            near.fold(f32::MAX, f32::min)
        });
    }

    /// Escribe con el centro en ese punto; el alto de la letra, en teclas.
    fn write(&self, canvas: &mut Canvas, words: &str, size: f32, at: Point, ink: Rgb) {
        let write = |words: &str| (self.text)(words, size * self.unit);
        let stamp = write(words);
        // Se centra lo que se ve y no su caja, que deja sitio para las tildes. A lo alto,
        // como una H: así la cola de la Q no la descoloca de las demás.
        let (Some((columns, _)), Some((_, rows))) = (stamp.ink(), write("H").ink()) else { return };
        let middle = |range: &Range<usize>| (range.start + range.end) as f32 / 2.0;
        let (left, top) = (at.0 - middle(&columns), at.1 - middle(&rows));
        // La caja puede asomar por arriba o por la izquierda, pero ahí no hay tinta.
        let (cut_x, cut_y) = ((-left).max(0.0).round() as usize, (-top).max(0.0).round() as usize);
        let kept = stamp.pixels.chunks_exact(stamp.width).skip(cut_y);
        let pixels = kept.flat_map(|row| &row[cut_x.min(stamp.width - 1)..]).copied().collect();
        let stamp = Stamp { width: stamp.width - cut_x.min(stamp.width - 1), pixels };
        canvas.stamp(ink, left.round().max(0.0) as usize, top.round().max(0.0) as usize, &stamp);
    }

    /// Un botón redondo que ocupa todo el cuadro.
    fn disc(&self, size: usize, look: Look, sign: &Sign) -> Picture {
        let mut canvas = Canvas::new(size, size);
        let half = size as f32 / 2.0;
        self.shape(&mut canvas, look, |x, y| raster::circle(x, y, half, half, half - 0.5));
        if let Sign::Text(words) = sign {
            self.write(&mut canvas, words, 0.3, (half, half), look.ink);
        }
        Picture::of(&canvas)
    }
}

/// La flecha hueca de las mayúsculas.
const ARROW: &[Point] = &[
    (0.0, -0.24),
    (-0.23, 0.0),
    (-0.1, 0.0),
    (-0.1, 0.19),
    (0.1, 0.19),
    (0.1, 0.0),
    (0.23, 0.0),
    (0.0, -0.24),
];

/// Una tecla en su sitio: qué la enciende, su dibujo, columna, fila y ancho.
type Spot = (By, Sign, f32, f32, f32);

/// Las teclas de cada teclado y las que ocupa, a lo ancho y a lo alto.
fn board(kind: Board, name: &dyn Fn(u8) -> Option<char>) -> (Vec<Spot>, (f32, f32)) {
    let letter = |c: char, x: f32, y: f32| -> Spot {
        let code = key::letter(c);
        (By::Key(code, code), Sign::Text(name(code).unwrap_or(c).to_string()), x, y, 1.0)
    };
    let row = |letters: &'static str, x: f32, y: f32| {
        letters.chars().zip(0u8..).map(move |(c, i)| (c, x + f32::from(i), y))
    };
    let letters = |letters: &'static str, x: f32, y: f32| -> Vec<Spot> {
        row(letters, x, y).map(|(c, x, y)| letter(c, x, y)).collect()
    };
    let one = |code: u8, sign: Sign, x: f32, y: f32, w: f32| (By::Key(code, code), sign, x, y, w);
    let shift = |x, y, w| (By::Key(key::SHIFT, key::RIGHT_SHIFT), Sign::Shift, x, y, w);
    let ctrl = |x, y, w| (By::Key(key::CTRL, key::RIGHT_CTRL), Sign::Text("Ctrl".into()), x, y, w);
    let space = |x, y, w| one(key::SPACE, Sign::Space, x, y, w);
    let mut out = Vec::new();
    let size = match kind {
        Board::None => return (out, (0.0, 0.0)),
        Board::Small => {
            out.extend(letters("QWER", 0.0, 0.0));
            out.extend(letters("ASDF", 0.0, 1.0));
            out.extend([shift(0.0, 2.0, 1.0), ctrl(1.0, 2.0, 1.0), space(2.0, 2.0, 2.0)]);
            (4.0, 3.0)
        }
        Board::Half => {
            out.push(one(key::ESCAPE, Sign::Text("Esc".into()), 0.0, 0.0, 1.0));
            out.extend(
                (1..=5u8)
                    .map(|n| one(key::digit(n), Sign::Text(n.to_string()), f32::from(n), 0.0, 1.0)),
            );
            out.push(one(key::TAB, Sign::Tab, 0.0, 1.0, 1.0));
            out.extend(letters("QWERT", 1.0, 1.0));
            out.push(one(key::CAPS, Sign::Caps, 0.0, 2.0, 1.0));
            out.extend(letters("ASDFG", 1.0, 2.0));
            out.push(shift(0.0, 3.0, 1.0));
            out.extend(letters("ZXCVB", 1.0, 3.0));
            out.push(ctrl(0.0, 4.0, 1.0));
            out.push(one(key::ALT, Sign::Text("Alt".into()), 1.0, 4.0, 1.0));
            out.push(space(2.0, 4.0, 4.0));
            (6.0, 5.0)
        }
        Board::Arrows => {
            out.extend(letters("ZXC", 0.0, 0.0));
            out.extend([shift(0.0, 1.0, 1.0), space(1.0, 1.0, 2.0)]);
            out.extend([
                one(key::UP, Sign::Up, 4.3, 0.0, 1.0),
                one(key::LEFT, Sign::Left, 3.3, 1.0, 1.0),
                one(key::DOWN, Sign::Down, 4.3, 1.0, 1.0),
                one(key::RIGHT, Sign::Right, 5.3, 1.0, 1.0),
            ]);
            (6.3, 2.0)
        }
    };
    (out, size)
}

impl Panel {
    fn new(width: usize, height: usize) -> Self {
        // El vídeo guarda el color de dos en dos píxeles.
        let size = (width.next_multiple_of(2), height.next_multiple_of(2));
        let base = Picture::new(size.0, size.1);
        let picture = base.clone();
        Self { base, picture, pieces: Vec::new(), dirty: Vec::new(), usual: 1200.0 }
    }

    /// Añade una pieza que se enciende entera.
    fn light(&mut self, by: By, x: usize, y: usize, rest: &Picture, lit: &Picture) {
        self.base.lay(rest, x, y);
        let (lit, left, top) = lit.trim();
        let area = Area { x: x + left, y: y + top, width: lit.width, height: lit.height };
        self.add(by, area, lit, None);
    }

    /// Añade una que se mueve dentro de su cuadro. Recibe el botón, suelto y usándose,
    /// y lo que se aparta como mucho.
    fn knob(&mut self, by: By, center: Point, rest: Picture, lit: Picture, reach: f32) {
        let side = lit.width + (reach * 2.0).ceil() as usize + 2;
        let corner = |c: f32| (c - side as f32 / 2.0).round().max(0.0) as usize;
        let area = Area { x: corner(center.0), y: corner(center.1), width: side, height: side };
        self.add(by, area, lit, Some((rest, reach)));
    }

    fn add(&mut self, by: By, area: Area, lit: Picture, knob: Option<(Picture, f32)>) {
        self.pieces.push(Piece {
            by,
            area,
            lit,
            knob,
            level: 0.0,
            hold: 0.0,
            at: (0.0, 0.0),
            drawn: (u32::MAX, 0, 0),
        });
    }

    /// El teclado y el ratón, uno al lado del otro y apoyados en la misma línea.
    fn desk(pen: &Pen<'_>, style: &Controls, name: &dyn Fn(u8) -> Option<char>) -> Option<Self> {
        let (spots, (columns, rows)) = board(style.board, name);
        let keys = if spots.is_empty() { (0, 0) } else { (pen.span(columns), pen.span(rows)) };
        let body = if style.mouse { (pen.span(2.1), pen.span(3.0)) } else { (0, 0) };
        let gap = if keys.0 > 0 && body.0 > 0 { (pen.unit * 0.42) as usize } else { 0 };
        let height = keys.1.max(body.1);
        if height == 0 {
            return None;
        }
        let mut panel = Self::new(keys.0 + gap + body.0, height);
        for (by, sign, x, y, wide) in spots {
            let (left, top) = (pen.offset(x), pen.offset(y));
            let size = (pen.span(x + wide) - left, pen.span(y + 1.0) - top);
            let (rest, lit) = (pen.key(size, &sign, false), pen.key(size, &sign, true));
            panel.light(by, left, height - keys.1 + top, &rest, &lit);
        }
        if style.mouse {
            panel.mouse(pen, keys.0 + gap, height - body.1, body);
        }
        Some(panel.ready())
    }

    /// Un ratón visto desde arriba. En la palma, un anillo con un punto que se va
    /// hacia donde se mueve.
    fn mouse(&mut self, pen: &Pen<'_>, left: usize, top: usize, size: (usize, usize)) {
        let (w, h) = (size.0 as f32, size.1 as f32);
        let u = pen.unit;
        let line = (u * GAP).max(2.0);
        // El cuerpo, más redondo por detrás que por delante.
        let whole = |x: f32, y: f32| {
            let front = raster::round_rect(x, y, w, h, w * 0.42);
            let back = raster::round_rect(x, y, w, h, w * 0.5);
            if y < h / 2.0 { front } else { back }
        };
        let split = h * 0.42;
        let half = w / 2.0;
        // La rueda y el hueco que la rodea.
        let (wide, long) = (u * 0.3, u * 0.72);
        let wheel_top = u * 0.3;
        let hole = move |x: f32, y: f32| {
            let grow = line * 0.8;
            let (x, y) = (x - half + wide / 2.0 + grow, y - wheel_top + grow);
            raster::round_rect(x, y, wide + grow * 2.0, long + grow * 2.0, wide / 2.0 + grow)
        };
        let button = move |right: bool| {
            move |x: f32, y: f32| {
                let side = if right { half + line / 2.0 - x } else { x - half + line / 2.0 };
                whole(x, y).max(y - split + line / 2.0).max(side).max(-hole(x, y))
            }
        };
        let palm = move |x: f32, y: f32| whole(x, y).max(split + line / 2.0 - y);
        let paint = |lit: bool, sdf: &dyn Fn(f32, f32) -> f32| {
            let mut canvas = Canvas::new(size.0, size.1);
            pen.shape(&mut canvas, pen.look(lit), sdf);
            Picture::of(&canvas)
        };
        self.base.lay(&paint(false, &palm), left, top);
        for (by, right) in [(mouse::LEFT, false), (mouse::RIGHT, true)] {
            let shape = button(right);
            self.light(By::Button(by), left, top, &paint(false, &shape), &paint(true, &shape));
        }
        // La rueda va en dos mitades: se ve hacia dónde gira.
        for (turn, upper) in [(1, true), (-1, false)] {
            let shape = move |x: f32, y: f32| {
                let middle = wheel_top + long / 2.0;
                let half_of = if upper { y - middle } else { middle - y };
                let (x, y) = (x - half + wide / 2.0, y - wheel_top);
                raster::round_rect(x, y, wide, long, wide / 2.0).max(half_of)
            };
            self.light(By::Wheel(turn), left, top, &paint(false, &shape), &paint(true, &shape));
        }
        // Los dos botones del pulgar asoman por el costado.
        for (by, from) in [(mouse::FORWARD, 0.47), (mouse::BACK, 0.6)] {
            let (from, tall) = (h * from, h * 0.11);
            let shape = move |x: f32, y: f32| {
                raster::round_rect(x - u * 0.03, y - from, u * 0.13, tall, u * 0.065)
            };
            self.light(By::Button(by), left, top, &paint(false, &shape), &paint(true, &shape));
        }
        let ring = u * 0.56;
        let center = (left as f32 + half, top as f32 + h * 0.7);
        let side = (ring * 2.0) as usize + 2;
        let mut canvas = Canvas::new(side, side);
        let middle = side as f32 / 2.0;
        let thin = (u * 0.02).max(0.75);
        canvas.fill(Rgb::WHITE, 0.34, |x, y| {
            raster::circle(x, y, middle, middle, ring - thin).abs() - thin
        });
        let corner = |c: f32| (c - middle).round().max(0.0) as usize;
        self.base.lay(&Picture::of(&canvas), corner(center.0), corner(center.1));
        let dot = ((u * 0.3).round() as usize).max(4);
        let plain = |color: Rgb, alpha: f32| {
            let mut canvas = Canvas::new(dot, dot);
            let r = dot as f32 / 2.0;
            canvas.fill(color, alpha, |x, y| raster::circle(x, y, r, r, r - 0.5));
            Picture::of(&canvas)
        };
        let reach = ring - dot as f32 / 2.0 - thin * 3.0;
        let (rest, lit) = (plain(Rgb::WHITE, 0.6), plain(pen.accent, 1.0));
        self.knob(By::Motion, center, rest, lit, reach);
    }

    /// Un mando, con las palancas donde las lleva el de Xbox.
    fn pad(pen: &Pen<'_>) -> Self {
        let u = pen.unit;
        let (w, h) = (6.4 * u, 4.2 * u);
        let mut panel = Self::new(w.round() as usize, h.round() as usize);
        let (width, height) = (panel.base.width, panel.base.height);
        // El cuerpo: un rectángulo muy redondo y dos empuñaduras que se funden con él.
        let blend = |a: f32, b: f32| {
            let k = u * 0.5;
            let t = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
            b + (a - b) * t - k * t * (1.0 - t)
        };
        let body = |x: f32, y: f32| {
            let middle = raster::round_rect(x - 0.35 * u, y - 0.86 * u, 5.7 * u, 2.3 * u, 1.1 * u);
            // Es simétrico: basta con mirar la mitad izquierda.
            let x = x.min(w - x);
            let grip = raster::capsule(x, y, (1.1 * u, 2.1 * u), (0.72 * u, 3.5 * u), 0.62 * u);
            blend(middle, grip)
        };
        let mut canvas = Canvas::new(width, height);
        pen.shape(&mut canvas, pen.look(false), body);
        panel.base.lay(&Picture::of(&canvas), 0, 0);

        let place = |x: f32, y: f32| ((x * u).round() as usize, (y * u).round() as usize);
        for (right, x) in [(false, 0.85), (true, 4.35)] {
            let size = place(1.2, 0.34);
            let at = place(x, 0.0);
            let (rest, lit) =
                (pen.key(size, &Sign::Nothing, false), pen.key(size, &Sign::Nothing, true));
            panel.light(By::Trigger(right), at.0, at.1, &rest, &lit);
            let size = place(1.5, 0.28);
            let at = place(x - 0.15, 0.44);
            let by = if right { pad::RIGHT_BUMPER } else { pad::LEFT_BUMPER };
            let (rest, lit) =
                (pen.key(size, &Sign::Nothing, false), pen.key(size, &Sign::Nothing, true));
            panel.light(By::Pad(by), at.0, at.1, &rest, &lit);
        }
        let disc = |size: f32, lit: bool, sign: &Sign| {
            pen.disc((size * u).round() as usize, pen.look(lit), sign)
        };
        for (name, by, x, y) in [
            ("Y", pad::Y, 0.0, -0.47),
            ("A", pad::A, 0.0, 0.47),
            ("X", pad::X, -0.47, 0.0),
            ("B", pad::B, 0.47, 0.0),
        ] {
            let sign = Sign::Text(name.into());
            let at = place(4.98 + x - 0.28, 1.78 + y - 0.28);
            let (rest, lit) = (disc(0.56, false, &sign), disc(0.56, true, &sign));
            panel.light(By::Pad(by), at.0, at.1, &rest, &lit);
        }
        // La cruceta es una sola cruz, y de ella se enciende el brazo que toque.
        let size = place(1.16, 1.16);
        let at = place(2.36 - 0.58, 2.62 - 0.58);
        let middle = size.0 as f32 / 2.0;
        for (by, dx, dy) in [
            (pad::UP, 0.0, -1.0),
            (pad::DOWN, 0.0, 1.0),
            (pad::LEFT, -1.0, 0.0),
            (pad::RIGHT, 1.0, 0.0),
        ] {
            let arm = |x: f32, y: f32| {
                // Mirando hacia el brazo: cuánto se aleja del centro y cuánto se desvía.
                let (x, y) = (x - middle, y - middle);
                let (along, across) = (x * dx + y * dy, (x * dy - y * dx).abs());
                let block = raster::round_rect(
                    along + u * 0.2,
                    across + u * 0.18,
                    u * 0.76,
                    u * 0.36,
                    u * 0.08,
                );
                // Junto al centro acaba en punta, para encajar con los otros tres.
                block.max((across - along) * std::f32::consts::FRAC_1_SQRT_2 + u * 0.025)
            };
            let paint = |lit: bool| {
                let mut canvas = Canvas::new(size.0, size.1);
                pen.shape(&mut canvas, pen.look(lit), arm);
                Picture::of(&canvas)
            };
            panel.light(By::Pad(by), at.0, at.1, &paint(false), &paint(true));
        }
        for (by, x) in [(pad::BACK, 2.72), (pad::START, 3.68)] {
            let at = place(x - 0.13, 1.5);
            let (rest, lit) = (disc(0.26, false, &Sign::Nothing), disc(0.26, true, &Sign::Nothing));
            panel.light(By::Pad(by), at.0, at.1, &rest, &lit);
        }
        for (right, x, y) in [(false, 1.42, 1.78), (true, 4.08, 2.62)] {
            let look = Look { fill: (Rgb::BLACK, 0.3), ..pen.look(false) };
            let ring = pen.disc((1.14 * u).round() as usize, look, &Sign::Nothing);
            let at = place(x - 0.57, y - 0.57);
            panel.base.lay(&ring, at.0, at.1);
            let plain = Look { fill: (Rgb::WHITE, 0.62), edge: (Rgb::WHITE, 0.7), ..look };
            let rest = pen.disc((0.72 * u).round() as usize, plain, &Sign::Nothing);
            let lit = disc(0.72, true, &Sign::Nothing);
            panel.knob(By::Stick(right), (x * u, y * u), rest, lit, 0.19 * u);
        }
        panel.ready()
    }

    /// Pinta todo en reposo por primera vez.
    fn ready(mut self) -> Self {
        self.picture = self.base.clone();
        for i in 0..self.pieces.len() {
            self.paint(i);
        }
        let (width, height) = (self.base.width, self.base.height);
        self.dirty = vec![Area { x: 0, y: 0, width, height }];
        self
    }

    /// Deja todo como está ahora mismo. `elapsed` son los segundos que han pasado desde
    /// la última vez.
    fn update(&mut self, now: &Pressed, elapsed: f32) {
        let elapsed = elapsed.clamp(0.001, 0.25);
        let pad = now.pad.unwrap_or_default();
        let toward = self.toward(now.motion, elapsed);
        for i in 0..self.pieces.len() {
            let piece = &mut self.pieces[i];
            let mut level = |on: bool| {
                if on {
                    piece.hold = HOLD;
                    return 1.0;
                }
                let spare = elapsed - piece.hold;
                piece.hold = (-spare).max(0.0);
                (piece.level - spare.max(0.0) / FADE).max(0.0)
            };
            let stick = |right: bool| if right { pad.right } else { pad.left };
            match piece.by {
                By::Key(a, b) => piece.level = level(now.keys.has(a) || now.keys.has(b)),
                By::Button(button) => piece.level = level(now.buttons & button != 0),
                By::Wheel(turn) => {
                    let pressed = now.buttons & mouse::MIDDLE != 0;
                    piece.level = level(pressed || now.wheel * turn > 0);
                }
                By::Pad(button) => piece.level = level(pad.buttons & button != 0),
                By::Trigger(right) => {
                    let pull = if right { pad.triggers.1 } else { pad.triggers.0 };
                    piece.level = pull.clamp(0.0, 1.0);
                }
                By::Stick(right) => {
                    let (x, y) = stick(right);
                    let button = if right { pad::RIGHT_STICK } else { pad::LEFT_STICK };
                    let used = x.hypot(y) > 0.24;
                    piece.at = if used { (x, -y) } else { (0.0, 0.0) };
                    piece.level = level(used || pad.buttons & button != 0);
                }
                By::Motion => {
                    // Sigue a la mano sin saltos y vuelve solo al centro.
                    let t = 1.0 - (-elapsed / 0.035).exp();
                    let ease = |from: f32, to: f32| {
                        let next = from + (to - from) * t;
                        if next.abs() < 0.01 { 0.0 } else { next }
                    };
                    piece.at = (ease(piece.at.0, toward.0), ease(piece.at.1, toward.1));
                    piece.level = level(piece.at.0.hypot(piece.at.1) > 0.08);
                }
            }
            if self.paint(i) {
                let area = self.pieces[i].area;
                self.dirty.push(area);
            }
        }
    }

    /// Hacia dónde va el ratón y con cuánta fuerza, de 0 a 1, comparada con la normal
    /// en él.
    fn toward(&mut self, (x, y): (i32, i32), elapsed: f32) -> Point {
        let (x, y) = (x as f32, y as f32);
        let far = x.hypot(y);
        if far == 0.0 {
            return (0.0, 0.0);
        }
        let speed = far / elapsed;
        self.usual += (speed - self.usual) * (elapsed / 1.5).min(1.0);
        let force = 1.0 - (-speed / self.usual.max(60.0)).exp();
        (x / far * force, y / far * force)
    }

    /// Vuelve a pintar una pieza si ha cambiado. Dice si lo ha hecho.
    fn paint(&mut self, i: usize) -> bool {
        let piece = &mut self.pieces[i];
        let Area { x, y, width, height } = piece.area;
        let level = (piece.level * 256.0).round() as u32;
        let Some((rest, reach)) = &piece.knob else {
            let now = (level, 0, 0);
            if std::mem::replace(&mut piece.drawn, now) == now {
                return false;
            }
            // Los gatillos se llenan de un lado a otro; lo demás se enciende entero.
            let bar = matches!(piece.by, By::Trigger(_));
            let full = if bar { width * level as usize / 256 } else { width };
            for row in 0..height {
                let from = self.base.row(x, y + row, width);
                let lit = piece.lit.row(0, row, width);
                let to = self.picture.row_mut(x, y + row, width);
                for (i, ((to, from), lit)) in to.iter_mut().zip(from).zip(lit).enumerate() {
                    // Lo que queda fuera de la figura puede ser de otra pieza.
                    if lit[3] > 0 {
                        let t = if i >= full { 0 } else { level.max(u32::from(bar) * 256) };
                        *to = between(*from, *lit, t);
                    }
                }
            }
            return true;
        };
        let far = piece.at.0.hypot(piece.at.1).max(1.0);
        let shift = |v: f32| (v / far * reach).round() as i32;
        let now = (level, shift(piece.at.0), shift(piece.at.1));
        if std::mem::replace(&mut piece.drawn, now) == now {
            return false;
        }
        let middle = (width - rest.width) as i32 / 2;
        let (left, top) = (middle + now.1, middle + now.2);
        for row in 0..height {
            let from = self.base.row(x, y + row, width);
            self.picture.row_mut(x, y + row, width).copy_from_slice(from);
            let inside = row as i32 - top;
            if !(0..rest.height as i32).contains(&inside) {
                continue;
            }
            let (off, on) = (
                rest.row(0, inside as usize, rest.width),
                piece.lit.row(0, inside as usize, rest.width),
            );
            let start = x + left.max(0) as usize;
            let to = self.picture.row_mut(start, y + row, rest.width);
            for ((to, off), on) in to.iter_mut().zip(off).zip(on) {
                *to = cover(*to, between(*off, *on, level));
            }
        }
        true
    }
}

/// Lo que se puede enseñar y lo que se está enseñando.
pub struct Scene {
    desk: Option<Panel>,
    pad: Option<Panel>,
    /// El último que se ha usado es el mando.
    playing_pad: bool,
    connected: bool,
}

/// Cuál de los dos dibujos es.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Desk,
    Pad,
}

impl Scene {
    /// Prepara los dibujos para un vídeo de ese tamaño. `name` dice qué letra tiene una
    /// tecla en este teclado, y `text` la dibuja.
    pub fn new(
        style: &Controls,
        accent: Rgb,
        frame: (u32, u32),
        name: &dyn Fn(u8) -> Option<char>,
        text: &dyn Fn(&str, f32) -> Stamp,
    ) -> Self {
        // En un vídeo más alto que ancho manda el ancho, o el teclado no cabría.
        let grow = (frame.1 as f32 / 1080.0).min(frame.0 as f32 / 1280.0);
        let unit = (UNIT * style.scale * grow).max(12.0);
        let pen = Pen { unit, accent, text };
        Self {
            desk: Panel::desk(&pen, style, name),
            pad: style.pad.then(|| Panel::pad(&pen)),
            playing_pad: false,
            connected: false,
        }
    }

    /// Avanza hasta ahora.
    pub fn update(&mut self, now: &Pressed, elapsed: f32) {
        self.connected = now.pad.is_some();
        // Rozar la mesa no es usar el ratón.
        let moved = now.motion.0.abs() + now.motion.1.abs() > 24;
        if now.pad.is_some_and(|pad| pad.busy()) {
            self.playing_pad = true;
        } else if now.keys.any() || now.buttons != 0 || now.wheel != 0 || moved {
            self.playing_pad = false;
        }
        for panel in [&mut self.desk, &mut self.pad].into_iter().flatten() {
            panel.update(now, elapsed);
        }
    }

    /// El dibujo que toca enseñar: el de lo último que se haya usado.
    pub fn shown(&mut self) -> Option<(Which, &mut Panel)> {
        let pad = self.pad.is_some() && self.connected && (self.playing_pad || self.desk.is_none());
        let (which, panel) =
            if pad { (Which::Pad, &mut self.pad) } else { (Which::Desk, &mut self.desk) };
        Some((which, panel.as_mut()?))
    }
}

/// Dónde va un dibujo de ese tamaño en la imagen, sin salirse.
pub fn place(corner: Corner, size: (usize, usize), frame: (u32, u32)) -> (u32, u32) {
    let margin = (frame.1 / 36) & !1;
    let far = |all: u32, part: usize| all.saturating_sub(part as u32 + margin) & !1;
    let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
    let top = matches!(corner, Corner::TopLeft | Corner::TopRight);
    (
        if left { margin } else { far(frame.0, size.0) },
        if top { margin } else { far(frame.1, size.1) },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACCENT: Rgb = Rgb(240, 120, 40);

    /// Un texto que es un simple bloque.
    fn block(words: &str, size: f32) -> Stamp {
        let (w, h) = ((size * 0.5) as usize * words.chars().count(), size as usize);
        Stamp { width: w.max(1), pixels: vec![255; w.max(1) * h] }
    }

    fn scene(board: Board) -> Scene {
        let style = Controls { show: true, board, ..Controls::default() };
        Scene::new(&style, ACCENT, (1920, 1080), &|_| None, &block)
    }

    fn pressing(keys: &[u8]) -> Pressed {
        let mut now = Pressed::default();
        keys.iter().for_each(|key| now.keys.set(*key, true));
        now
    }

    #[test]
    fn cada_tecla_en_su_sitio_y_sin_pisar_a_otra() {
        for kind in [Board::Small, Board::Half, Board::Arrows] {
            let mut scene = scene(kind);
            let panel = scene.desk.as_mut().unwrap();
            let (w, h) = (panel.base.width, panel.base.height);
            assert!(w % 2 == 0 && h % 2 == 0 && w < 480 && h < 280, "{kind:?}: {w}×{h}");
            let keys: Vec<Area> = panel
                .pieces
                .iter()
                .filter(|p| matches!(p.by, By::Key(..)))
                .map(|p| p.area)
                .collect();
            for (i, a) in keys.iter().enumerate() {
                assert!(a.x + a.width <= w && a.y + a.height <= h);
                for b in &keys[i + 1..] {
                    let apart = a.x + a.width < b.x
                        || b.x + b.width < a.x
                        || a.y + a.height < b.y
                        || b.y + b.height < a.y;
                    assert!(apart, "{kind:?}: {a:?} y {b:?}");
                }
            }
        }
    }

    #[test]
    fn a_cualquier_tamano_cabe_todo() {
        let mut all = Pressed { buttons: 0xFF, motion: (300, 300), ..Pressed::default() };
        (0..=255).for_each(|key| all.keys.set(key, true));
        let sticks = ((1.0, 1.0), (-1.0, -1.0));
        all.pad =
            Some(Pad { buttons: u16::MAX, left: sticks.0, right: sticks.1, triggers: (1.0, 1.0) });
        for (i, height) in (200..760).step_by(23).enumerate() {
            let board = [Board::Small, Board::Half, Board::Arrows, Board::None][i % 4];
            let style = Controls { show: true, board, ..Controls::default() };
            let frame = (height * 2, height);
            let mut scene = Scene::new(&style, ACCENT, frame, &|_| None, &block);
            for _ in 0..4 {
                scene.update(&all, 0.05);
            }
        }
    }

    #[test]
    fn solo_se_repinta_lo_que_cambia_y_todo_vuelve_a_su_sitio() {
        let mut scene = scene(Board::Half);
        let (_, panel) = scene.shown().unwrap();
        let rest = panel.picture.clone();
        assert_eq!(panel.dirty.len(), 1, "la primera vez, entero");
        panel.dirty.clear();
        let w = key::letter('W');
        scene.update(&pressing(&[w]), 0.016);
        let (_, panel) = scene.shown().unwrap();
        assert_eq!(panel.dirty.len(), 1);
        let area = panel.dirty[0];
        let changed =
            (0..rest.pixels.len()).filter(|i| rest.pixels[*i] != panel.picture.pixels[*i]);
        for i in changed {
            let (x, y) = (i % rest.width, i / rest.width);
            assert!((area.x..area.x + area.width).contains(&x));
            assert!((area.y..area.y + area.height).contains(&y));
        }
        // Mantenida no hay nada que hacer.
        panel.dirty.clear();
        scene.update(&pressing(&[w]), 0.016);
        assert!(scene.shown().unwrap().1.dirty.is_empty());
        for _ in 0..30 {
            scene.update(&Pressed::default(), 0.016);
        }
        assert!(scene.shown().unwrap().1.picture == rest);
    }

    #[test]
    fn todo_se_enciende_a_la_vez() {
        let mut scene = scene(Board::Small);
        let all = mouse::LEFT | mouse::RIGHT | mouse::MIDDLE | mouse::BACK | mouse::FORWARD;
        let pad = Pad { buttons: u16::MAX, triggers: (1.0, 1.0), ..Pad::default() };
        let now = Pressed { buttons: all, pad: Some(pad), ..pressing(&[key::SPACE, key::SHIFT]) };
        // De una en una y juntas tienen que verse igual, aunque se rocen.
        scene.update(&now, 0.016);
        for panel in [scene.desk.as_ref().unwrap(), scene.pad.as_ref().unwrap()] {
            for piece in panel.pieces.iter().filter(|p| p.level == 1.0 && p.knob.is_none()) {
                let Area { x, y, width, height } = piece.area;
                let solid = |i: &usize| piece.lit.pixels[*i][3] > 240;
                let inside: Vec<usize> = (0..width * height).filter(solid).collect();
                let lit = |i: &&usize| {
                    let (dx, dy) = (*i % width, *i / width);
                    panel.picture.row(x + dx, y + dy, 1)[0] == piece.lit.pixels[**i]
                };
                let shown = inside.iter().filter(lit).count();
                assert!(shown * 100 >= inside.len() * 98, "{:?}: {shown}", piece.by);
            }
        }
    }

    #[test]
    fn un_toque_muy_corto_se_llega_a_ver() {
        let mut scene = scene(Board::Small);
        scene.update(&pressing(&[key::SPACE]), 0.016);
        let level = |scene: &Scene| {
            let pieces = &scene.desk.as_ref().unwrap().pieces;
            pieces.iter().find(|p| p.by == By::Key(key::SPACE, key::SPACE)).unwrap().level
        };
        for _ in 0..3 {
            scene.update(&Pressed::default(), 0.016);
            assert_eq!(level(&scene), 1.0);
        }
        scene.update(&Pressed::default(), 0.066);
        assert!((0.1..0.9).contains(&level(&scene)), "{}", level(&scene));
        scene.update(&Pressed::default(), 0.2);
        assert_eq!(level(&scene), 0.0);
    }

    #[test]
    fn el_punto_sigue_al_raton_sea_cual_sea() {
        // El mismo gesto con un ratón de 400 y con otro de 3200.
        let end = |counts: i32| {
            let mut scene = scene(Board::Small);
            for _ in 0..180 {
                let now = Pressed { motion: (counts, 0), ..Pressed::default() };
                scene.update(&now, 1.0 / 60.0);
            }
            let pieces = &scene.desk.as_ref().unwrap().pieces;
            pieces.iter().find(|p| p.by == By::Motion).unwrap().at
        };
        let (slow, fast) = (end(6), end(48));
        assert!(slow.0 > 0.4 && slow.1 == 0.0, "{slow:?}");
        assert!((slow.0 - fast.0).abs() < 0.15, "{slow:?} {fast:?}");
    }

    #[test]
    fn se_ensena_lo_ultimo_que_se_usa() {
        let mut scene = scene(Board::Half);
        let which = |scene: &mut Scene| scene.shown().unwrap().0;
        assert_eq!(which(&mut scene), Which::Desk);
        let idle = Pad { left: (0.1, -0.1), ..Pad::default() };
        let with = |pad: Pad| Pressed { pad: Some(pad), ..Pressed::default() };
        scene.update(&with(idle), 0.016);
        assert_eq!(which(&mut scene), Which::Desk, "enchufado, pero sin tocar");
        scene.update(&with(Pad { buttons: pad::A, ..idle }), 0.016);
        assert_eq!(which(&mut scene), Which::Pad);
        scene.update(&with(idle), 0.016);
        assert_eq!(which(&mut scene), Which::Pad, "al soltarlo no se va");
        scene.update(&Pressed { pad: Some(idle), ..pressing(&[key::SPACE]) }, 0.016);
        assert_eq!(which(&mut scene), Which::Desk);
        scene.update(&with(Pad { triggers: (0.0, 1.0), ..idle }), 0.016);
        scene.update(&Pressed::default(), 0.016);
        assert_eq!(which(&mut scene), Which::Desk, "se ha desenchufado");
    }

    #[test]
    fn sin_nada_elegido_no_hay_nada_que_ensenar() {
        let style = Controls { board: Board::None, mouse: false, pad: true, ..Controls::default() };
        let mut scene = Scene::new(&style, ACCENT, (1280, 720), &|_| None, &block);
        assert!(scene.shown().is_none(), "no hay ningún mando");
        scene.update(&Pressed { pad: Some(Pad::default()), ..Pressed::default() }, 0.016);
        assert_eq!(scene.shown().unwrap().0, Which::Pad);
    }

    #[test]
    fn la_letra_es_la_del_teclado_de_cada_uno() {
        let seen = std::cell::RefCell::new(Vec::new());
        let text = |words: &str, size: f32| {
            seen.borrow_mut().push(words.to_owned());
            block(words, size)
        };
        let style = Controls { board: Board::Small, ..Controls::default() };
        let french = |code| (code == key::letter('W')).then_some('Z');
        Scene::new(&style, ACCENT, (1920, 1080), &french, &text);
        let seen = seen.into_inner();
        assert!(seen.iter().any(|s| s == "Z") && !seen.iter().any(|s| s == "W"));
        assert!(seen.iter().any(|s| s == "Q"), "las que no dice se quedan igual");
    }

    #[test]
    fn cabe_en_las_cuatro_esquinas() {
        for corner in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight] {
            let (x, y) = place(corner, (420, 250), (1920, 1080));
            assert!(x % 2 == 0 && y % 2 == 0);
            assert!((30..=1920 - 450).contains(&x) && (30..=1080 - 280).contains(&y));
            assert_eq!(place(corner, (420, 250), (200, 100)).0 % 2, 0, "aunque no quepa");
        }
    }
}
