//! Las teclas, el ratón y el mando encima del vídeo.
//!
//! El dibujo se hace en la CPU, pero solo los trocitos que cambian: una tecla son unos
//! pocos kilobytes. De juntarlo con la imagen se encarga la GPU a la vez que la convierte.

use anyhow::Result;
use eklypse_core::Rgb;
use eklypse_core::controls::{Panel, Scene, Which, place};
use eklypse_core::i18n::T;
use eklypse_core::profile::{Controls, Corner};
use eklypse_core::protocol::Job;
use eklypse_core::raster::Stamp;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};

use super::gpu::Gpu;
use super::hands::{Hands, letters};
use super::session::window_of;
use super::{now, text};
use crate::SECOND;

/// Grosor de la letra.
const WEIGHT: i32 = 600;

/// Prepara los dibujos para un vídeo de ese tamaño, con las letras del teclado que se use
/// en esa ventana.
pub fn scene(style: &Controls, accent: Rgb, frame: (u32, u32), window: HWND) -> Scene {
    let write = |words: &str, size: f32| {
        text::line(words, size, WEIGHT, 4096).unwrap_or_else(|e| {
            log::warn!("no se pudo dibujar una letra: {e}");
            Stamp { width: 1, pixels: vec![0] }
        })
    };
    Scene::new(style, accent, frame, &letters(window), &write)
}

/// Un dibujo en la memoria de la GPU, donde va en el vídeo.
pub struct Layer {
    pub texture: ID3D11Texture2D,
    /// Qué parte se ve y dónde: solo se recorta si el vídeo es diminuto.
    pub from: RECT,
    pub to: RECT,
}

impl Layer {
    fn new(gpu: &Gpu, panel: &Panel, corner: Corner, frame: (u32, u32)) -> Result<Option<Self>> {
        let (width, height) = (panel.picture.width, panel.picture.height);
        let (x, y) = place(corner, (width, height), frame);
        let shown = |size: usize, room: u32| ((size as u32).min(room) & !1) as i32;
        let (w, h) = (shown(width, frame.0 - x), shown(height, frame.1 - y));
        if w < 2 || h < 2 {
            return Ok(None);
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width as u32,
            Height: height as u32,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let texture = gpu.texture(&desc, None)?;
        let (x, y) = (x as i32, y as i32);
        Ok(Some(Self {
            texture,
            from: RECT { left: 0, top: 0, right: w, bottom: h },
            to: RECT { left: x, top: y, right: x + w, bottom: y + h },
        }))
    }

    /// Sube a la GPU los trozos que han cambiado.
    fn refresh(&self, gpu: &Gpu, panel: &mut Panel) {
        let picture = &panel.picture;
        for area in panel.dirty.drain(..) {
            let (right, bottom) = (area.x + area.width, area.y + area.height);
            let part = D3D11_BOX {
                left: area.x as u32,
                top: area.y as u32,
                front: 0,
                right: right as u32,
                bottom: bottom as u32,
                back: 1,
            };
            let first = &picture.pixels[area.y * picture.width + area.x..];
            // SAFETY: el trozo no se sale del dibujo, así que sus filas tampoco, y la
            // textura mide lo mismo que él.
            unsafe {
                let row = picture.width as u32 * 4;
                let data = first.as_ptr().cast();
                gpu.context.UpdateSubresource(&self.texture, 0, Some(&part), data, row, 0);
            }
        }
    }
}

impl Layer {
    /// Oscurece la imagen y dice en medio que el juego está en segundo plano.
    pub fn behind(gpu: &Gpu, frame: (u32, u32)) -> Result<Self> {
        /// Cuánto se oscurece.
        const SHADE: u32 = 128;
        let (width, height) = (frame.0 as usize, frame.1 as usize);
        let size = (frame.1 as f32 * 0.045).clamp(14.0, 96.0);
        let words = text::line(T::GameBehind.s(), size, WEIGHT, frame.0 as i32 * 9 / 10)?;
        let mut pixels = vec![SHADE << 24; width * height];
        let (left, top) = ((width - words.width) / 2, height.saturating_sub(words.height()) / 2);
        for (y, row) in words.pixels.chunks_exact(words.width).enumerate() {
            let Some(line) = pixels.get_mut((top + y) * width + left..) else { break };
            for (pixel, ink) in line.iter_mut().zip(row) {
                // Blanco encima del velo, sin premultiplicar.
                let ink = u32::from(*ink);
                let alpha = SHADE + (255 - SHADE) * ink / 255;
                *pixel = (alpha << 24) | ((ink * 255 / alpha) * 0x01_0101);
            }
        }
        let desc = D3D11_TEXTURE2D_DESC {
            Width: frame.0,
            Height: frame.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        // SAFETY: los mismos datos vistos como bytes.
        let bytes = unsafe { std::slice::from_raw_parts(pixels.as_ptr().cast(), pixels.len() * 4) };
        let whole = RECT { left: 0, top: 0, right: frame.0 as i32, bottom: frame.1 as i32 };
        Ok(Self { texture: gpu.texture(&desc, Some(bytes))?, from: whole, to: whole })
    }
}

/// Lo que se dibuja encima de una captura en marcha.
pub struct Overlay {
    hands: Hands,
    scene: Scene,
    corner: Corner,
    frame: (u32, u32),
    /// El teclado con el ratón y el mando. Cada uno se prepara la primera vez que sale.
    layers: [Option<Layer>; 2],
    /// Cuándo se miraron las manos por última vez.
    last: i64,
}

impl Overlay {
    pub fn new(job: &Job, frame: (u32, u32)) -> Result<Self> {
        Ok(Self {
            hands: Hands::new(job.controls.pad)?,
            scene: scene(&job.controls, job.accent, frame, window_of(job)),
            corner: job.controls.corner,
            frame,
            layers: [None, None],
            last: 0,
        })
    }

    /// Se entera de lo que se pulsa, aunque no haya una imagen nueva donde enseñarlo.
    pub fn gather(&mut self) {
        self.hands.gather();
    }

    /// Mira qué se está pulsando y deja listo el dibujo. `None` si no hay nada que poner.
    pub fn draw(&mut self, gpu: &Gpu) -> Result<Option<&Layer>> {
        let time = now();
        let elapsed = (time - std::mem::replace(&mut self.last, time)) as f32 / SECOND as f32;
        self.scene.update(&self.hands.look(), elapsed);
        let Some((which, panel)) = self.scene.shown() else { return Ok(None) };
        let slot = &mut self.layers[usize::from(which == Which::Pad)];
        if slot.is_none() {
            *slot = Layer::new(gpu, panel, self.corner, self.frame)?;
        }
        if let Some(layer) = slot {
            layer.refresh(gpu, panel);
        }
        Ok(slot.as_ref())
    }

    /// Deja de mirar las manos hasta la próxima imagen.
    pub fn rest(&mut self) {
        self.hands.rest();
    }
}
