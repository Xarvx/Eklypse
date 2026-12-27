//! Cómo quedan los controles en un clip.
//!
//! Es el mismo dibujo que sale en los vídeos, sobre una esquina de la pantalla, y se
//! enciende con lo que se pulse en esta ventana.

use std::sync::mpsc::{Receiver, channel};
use std::thread;

use egui::{
    Color32, ColorImage, Context, Event, Key, Mesh, PointerButton, Pos2, Rect, Sense, Shape,
    TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use eklypse_core::Rgb;
use eklypse_core::controls::{Area, Keys, Pad, Picture, Pressed, Scene, Which, key, mouse, place};
use eklypse_core::profile::{Board, Controls, Corner};

use crate::skin::{Skin, mix, wake};

/// Lo que hace falta del sistema para enseñarlos.
#[derive(Clone, Copy)]
pub struct Drawing {
    /// Los dibujos para un vídeo de ese tamaño.
    pub scene: fn(&Controls, Rgb, (u32, u32)) -> Scene,
    /// Empieza a mirar si hay un mando.
    pub pad: fn() -> Joypad,
}

/// Cada llamada dice cómo está el mando, o `None` si no hay ninguno.
pub type Joypad = Box<dyn FnMut() -> Option<Pad>>;

/// Con qué se ha hecho un dibujo.
type Recipe = (Controls, Rgb, (u32, u32));

pub struct Preview {
    source: Drawing,
    made: Option<(Recipe, Scene)>,
    /// Hacerlo lleva unas centésimas: se hace aparte y mientras tanto sigue el de antes.
    coming: Option<Receiver<(Recipe, Scene)>>,
    /// El teclado con el ratón y el mando.
    textures: [Option<TextureHandle>; 2],
    pad: Option<Joypad>,
    /// Hay un mando enchufado.
    pub connected: bool,
    keys: Keys,
    buttons: u8,
    /// Hasta cuándo puede quedar algo encendido.
    busy: f64,
    /// En las capturas, lo que parece que se está pulsando.
    pub pose: Option<Pressed>,
}

impl Preview {
    /// Alto del trozo de pantalla que se ve.
    pub const HEIGHT: f32 = 232.0;
    /// Una pantalla de 1080 líneas, reducida para que quepa entera la esquina.
    const SCREEN: Vec2 = vec2(1920.0 * 0.56, 1080.0 * 0.56);

    pub fn new(source: Drawing) -> Self {
        Self {
            source,
            made: None,
            coming: None,
            textures: [None, None],
            pad: None,
            connected: false,
            keys: Keys::default(),
            buttons: 0,
            busy: 0.0,
            pose: None,
        }
    }

    /// Ya no se ve: se suelta todo.
    pub fn close(&mut self) {
        if self.made.is_some() || self.coming.is_some() || self.pad.is_some() {
            *self = Self { pose: self.pose, ..Self::new(self.source) };
        }
    }

    pub fn show(&mut self, ui: &mut Ui, style: &Controls, accent: Rgb) {
        let ctx = ui.ctx().clone();
        let size = vec2(ui.available_width(), Self::HEIGHT);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        screen(ui, rect, style.corner);

        // Apagado se queda a la vista, en reposo y tenue: así se sabe qué se va a encender.
        let sharp = ctx.pixels_per_point();
        let frame = Self::SCREEN * sharp;
        let frame = (frame.x.round() as u32, frame.y.round() as u32);
        let always = Controls { show: true, both: false, ..style.clone() };
        self.prepare(&ctx, (always, accent, frame));
        let mut now = if style.show { self.look(&ctx, style.pad) } else { Pressed::default() };
        if style.pad && style.board == Board::None && !style.mouse {
            // Si es lo único que hay que enseñar, se ve aunque no esté enchufado.
            now.pad.get_or_insert_default();
        }
        let Some((_, scene)) = &mut self.made else { return };
        scene.update(&now, ctx.input(|i| i.stable_dt));
        let Some((which, panel)) = scene.shown() else { return };

        let time = ctx.input(|i| i.time);
        if now != (Pressed { pad: now.pad, ..Pressed::default() }) || !panel.dirty.is_empty() {
            self.busy = time + 0.4;
        }
        if time < self.busy {
            ctx.request_repaint();
        }
        let texture = &mut self.textures[usize::from(which == Which::Pad)];
        let changed = std::mem::take(&mut panel.dirty);
        match texture {
            Some(texture) => {
                for area in changed {
                    let spot = [area.x, area.y];
                    texture.set_partial(spot, patch(&panel.picture, area), TextureOptions::LINEAR);
                }
            }
            None => {
                let (width, height) = (panel.picture.width, panel.picture.height);
                let all = patch(&panel.picture, Area { x: 0, y: 0, width, height });
                *texture = Some(ctx.load_texture("controles", all, TextureOptions::LINEAR));
            }
        }
        let Some(texture) = texture else { return };
        let real = (panel.picture.width, panel.picture.height);
        let (x, y) = place(style.corner, real, frame);
        let shown = vec2(real.0 as f32, real.1 as f32) / sharp;
        let at = from_corner(rect, style.corner, pos2(x as f32, y as f32) / sharp);
        let fade =
            ctx.animate_bool_with_time(ui.scope_id().with("luz"), style.show, Skin::of(ui).quick);
        let tint = Color32::WHITE.gamma_multiply(egui::lerp(0.3..=1.0, fade));
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let painter = ui.painter_at(rect);
        painter.image(texture.id(), Rect::from_min_size(at, shown), whole, tint);
    }

    /// Hace el dibujo que toca, si no es el que ya hay.
    fn prepare(&mut self, ctx: &Context, wanted: Recipe) {
        if let Some(made) = self.coming.as_ref().and_then(|inbox| inbox.try_recv().ok()) {
            self.made = Some(made);
            self.textures = [None, None];
            self.coming = None;
        }
        if self.coming.is_some() || self.made.as_ref().is_some_and(|(have, _)| *have == wanted) {
            return;
        }
        let (outbox, inbox) = channel();
        let (make, ctx) = (self.source.scene, ctx.clone());
        self.coming = Some(inbox);
        thread::spawn(move || {
            let (style, accent, frame) = &wanted;
            let scene = make(style, *accent, *frame);
            if outbox.send((wanted, scene)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    /// Lo que se está pulsando en esta ventana.
    fn look(&mut self, ctx: &Context, pad: bool) -> Pressed {
        if let Some(pose) = self.pose {
            return pose;
        }
        let mut now = Pressed::default();
        let mut moved = Vec2::ZERO;
        let focused = ctx.input(|input| {
            for event in &input.events {
                match event {
                    Event::Key { key, physical_key, pressed, .. } => {
                        if let Some(code) = code(physical_key.unwrap_or(*key)) {
                            self.keys.set(code, *pressed);
                            now.keys.set(code, *pressed || now.keys.has(code));
                        }
                    }
                    Event::PointerButton { button, pressed, .. } => {
                        let button = match button {
                            PointerButton::Primary => mouse::LEFT,
                            PointerButton::Secondary => mouse::RIGHT,
                            PointerButton::Middle => mouse::MIDDLE,
                            PointerButton::Extra1 => mouse::BACK,
                            PointerButton::Extra2 => mouse::FORWARD,
                        };
                        if *pressed {
                            self.buttons |= button;
                            now.buttons |= button;
                        } else {
                            self.buttons &= !button;
                        }
                    }
                    Event::MouseMoved(by) => moved += *by,
                    Event::MouseWheel { delta, .. } => {
                        now.wheel += delta.y.partial_cmp(&0.0).map_or(0, |side| side as i32);
                    }
                    _ => {}
                }
            }
            let held = input.modifiers;
            for (down, code) in
                [(held.shift, key::SHIFT), (held.ctrl, key::CTRL), (held.alt, key::ALT)]
            {
                now.keys.set(code, down);
            }
            input.focused
        });
        if focused {
            now.keys = now.keys.with(self.keys);
            now.buttons |= self.buttons;
            now.motion = (moved.x as i32, moved.y as i32);
        } else {
            // Detrás de otra ventana no se sabe cuándo se suelta nada.
            (now, self.keys, self.buttons) = Default::default();
        }
        if pad && focused {
            now.pad = self.pad.get_or_insert_with(self.source.pad)();
            // Un mando no avisa cuando cambia: hay que ir mirándolo.
            wake(ctx, if now.pad.is_some() { 0.0 } else { 0.8 });
        }
        self.connected = now.pad.is_some();
        now
    }
}

/// Una esquina de la pantalla, que se pierde hacia el resto.
fn screen(ui: &Ui, rect: Rect, corner: Corner) {
    const STEPS: u32 = 16;
    let skin = Skin::of(ui);
    let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
    let top = matches!(corner, Corner::TopLeft | Corner::TopRight);
    // De la esquina al lado contrario.
    let along = vec2(if left { 1.0 } else { -1.0 }, if top { 1.0 } else { -1.0 });
    let start = rect.center() - along * rect.size() / 2.0;

    let near = mix(skin.ground, skin.hover, 0.95);
    let mut mesh = Mesh::default();
    for row in 0..=STEPS {
        for column in 0..=STEPS {
            let away = vec2(column as f32, row as f32) / STEPS as f32;
            let light = (1.0 - away.x.powi(2)) * (1.0 - away.y.powi(2));
            mesh.colored_vertex(start + away * along * rect.size(), near.gamma_multiply(light));
            if row < STEPS && column < STEPS {
                let first = row * (STEPS + 1) + column;
                let below = first + STEPS + 1;
                mesh.add_triangle(first, first + 1, below);
                mesh.add_triangle(first + 1, below, below + 1);
            }
        }
    }
    // Los dos bordes que se juntan en ella.
    let ink = skin.dim.gamma_multiply(0.8);
    let thin = along * 1.5;
    for (long, wide) in [
        (vec2(along.x * rect.width(), 0.0), vec2(0.0, thin.y)),
        (vec2(0.0, along.y * rect.height()), vec2(thin.x, 0.0)),
    ] {
        let first = mesh.vertices.len() as u32;
        for (at, ink) in [(start, ink), (start + long, Color32::TRANSPARENT)] {
            mesh.colored_vertex(at, ink);
            mesh.colored_vertex(at + wide, ink);
        }
        mesh.add_triangle(first, first + 1, first + 2);
        mesh.add_triangle(first + 1, first + 2, first + 3);
    }
    ui.painter_at(rect).add(Shape::mesh(mesh));
}

/// Un punto de la pantalla, contado desde la esquina que se ve.
fn from_corner(rect: Rect, corner: Corner, at: Pos2) -> Pos2 {
    let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
    let top = matches!(corner, Corner::TopLeft | Corner::TopRight);
    pos2(
        if left { rect.left() + at.x } else { rect.right() - (Preview::SCREEN.x - at.x) },
        if top { rect.top() + at.y } else { rect.bottom() - (Preview::SCREEN.y - at.y) },
    )
}

/// Un trozo del dibujo, como lo quiere la ventana.
fn patch(picture: &Picture, area: Area) -> ColorImage {
    let rows = picture.pixels.chunks_exact(picture.width).skip(area.y).take(area.height);
    let pixels = rows
        .flat_map(|row| &row[area.x..area.x + area.width])
        .map(|[b, g, r, a]| Color32::from_rgba_unmultiplied(*r, *g, *b, *a))
        .collect();
    ColorImage::new([area.width, area.height], pixels)
}

/// El sitio de una tecla en el teclado, si es de las que se dibujan.
fn code(pressed: Key) -> Option<u8> {
    let code = match pressed {
        Key::Escape => key::ESCAPE,
        Key::Tab => key::TAB,
        Key::Space => key::SPACE,
        Key::ArrowUp => key::UP,
        Key::ArrowDown => key::DOWN,
        Key::ArrowLeft => key::LEFT,
        Key::ArrowRight => key::RIGHT,
        other => {
            let mut name = other.name().chars();
            match (name.next()?, name.next()) {
                (number @ '1'..='9', None) => key::digit(number as u8 - b'0'),
                (letter, None) => key::letter(letter),
                _ => 0,
            }
        }
    };
    (code > 0).then_some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cada_tecla_de_egui_en_su_sitio() {
        assert_eq!(code(Key::W), Some(0x11));
        assert_eq!(code(Key::Num1), Some(0x02));
        assert_eq!(code(Key::Num5), Some(0x06));
        assert_eq!(code(Key::Space), Some(key::SPACE));
        assert_eq!(code(Key::ArrowUp), Some(key::UP));
        // Las que no se dibujan no encienden otra.
        for other in [Key::P, Key::F1, Key::Enter, Key::Num0, Key::Comma] {
            assert_eq!(code(other), None, "{other:?}");
        }
    }

    #[test]
    fn el_dibujo_cae_en_la_esquina_elegida() {
        let rect = Rect::from_min_size(pos2(100.0, 50.0), vec2(700.0, Preview::HEIGHT));
        let frame = (Preview::SCREEN.x as u32, Preview::SCREEN.y as u32);
        for corner in [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight] {
            let size = (300, 180);
            let (x, y) = place(corner, size, frame);
            let at = from_corner(rect, corner, pos2(x as f32, y as f32));
            let shown = Rect::from_min_size(at, vec2(300.0, 180.0));
            assert!(rect.contains_rect(shown), "{corner:?}: {shown:?}");
        }
    }

    /// Lo que se ve pulsado en un fotograma con esos sucesos.
    fn frame(preview: &mut Preview, ctx: &Context, focused: bool, events: Vec<Event>) -> Pressed {
        let mut seen = Pressed::default();
        let input = egui::RawInput { events, focused, ..Default::default() };
        ctx.run_ui(input, |ui| seen = preview.look(ui.ctx(), true)).drop_without_applying_deltas();
        seen
    }

    #[test]
    fn se_enciende_con_lo_que_se_pulsa_en_la_ventana() {
        const NONE: egui::Modifiers = egui::Modifiers::NONE;
        let stick = Pad { left: (0.5, 0.0), ..Pad::default() };
        let source = Drawing {
            scene: |style, accent, frame| {
                let blank = eklypse_core::raster::Stamp { width: 1, pixels: vec![0] };
                Scene::new(style, accent, frame, &|_| None, &|_, _| blank.clone())
            },
            pad: || Box::new(|| Some(Pad { left: (0.5, 0.0), ..Pad::default() })),
        };
        let (mut preview, ctx) = (Preview::new(source), Context::default());
        let key = |key, physical_key, pressed| Event::Key {
            key,
            physical_key,
            pressed,
            repeat: false,
            modifiers: NONE,
        };
        let button = |pressed| Event::PointerButton {
            pos: pos2(5.0, 5.0),
            button: PointerButton::Primary,
            pressed,
            modifiers: NONE,
        };

        // En un teclado francés la tecla de la W escribe una Z, pero es la misma.
        let down = key(Key::Z, Some(Key::W), true);
        let moved = Event::MouseMoved(vec2(12.0, -7.0));
        let seen = frame(&mut preview, &ctx, true, vec![down, button(true), moved]);
        assert!(seen.keys.has(key::letter('W')) && !seen.keys.has(key::letter('Z')));
        assert_eq!((seen.buttons, seen.motion), (mouse::LEFT, (12, -7)));
        assert_eq!(seen.pad, Some(stick));
        assert!(preview.connected);

        let seen = frame(&mut preview, &ctx, true, Vec::new());
        assert!(seen.keys.has(key::letter('W')) && seen.buttons == mouse::LEFT, "sigue pulsado");

        let toque = vec![key(Key::Space, None, true), key(Key::Space, None, false)];
        let seen = frame(&mut preview, &ctx, true, toque);
        assert!(seen.keys.has(key::SPACE), "un toque también se ve");
        assert!(!frame(&mut preview, &ctx, true, Vec::new()).keys.has(key::SPACE));

        // Al irse a otra ventana no llega el aviso de lo que se suelta.
        assert_eq!(frame(&mut preview, &ctx, false, Vec::new()), Pressed::default());
        let seen = frame(&mut preview, &ctx, true, Vec::new());
        assert!(!seen.keys.any() && seen.buttons == 0);
    }

    #[test]
    fn un_trozo_lleva_sus_colores() {
        let mut picture = Picture { width: 3, height: 2, pixels: vec![[0; 4]; 6] };
        picture.pixels[4] = [10, 20, 30, 255];
        let image = patch(&picture, Area { x: 1, y: 1, width: 2, height: 1 });
        assert_eq!(image.resolution(), [2, 1]);
        assert_eq!(image.pixels()[0], Color32::from_rgb(30, 20, 10));
        assert_eq!(image.pixels()[1], Color32::TRANSPARENT);
    }
}
