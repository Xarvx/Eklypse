//! Captura de pantalla con DXGI Desktop Duplication.
//!
//! No toca el proceso del juego: lee lo que el escritorio ya ha compuesto. Es
//! lo que mejor funciona en Windows 10, donde la otra vía pinta un borde
//! amarillo alrededor de la ventana.

use anyhow::Result;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

use super::from_ticks;
use super::gpu::{CursorImage, Gpu};

/// Resultado de mirar la pantalla.
pub enum Grab {
    /// Imagen nueva, momento en que se mostró y cuántas ha habido desde la última
    /// vez que se miró, contándola a ella.
    Frame(ID3D11Texture2D, i64, u32),
    /// La imagen de antes con el puntero en otro sitio.
    Pointer(ID3D11Texture2D),
    /// La pantalla no ha cambiado.
    Same,
}

pub struct Screen {
    duplication: IDXGIOutputDuplication,
    held: bool,
    want_cursor: bool,
    pub cursor: Option<CursorImage>,
    /// Posición dentro del monitor, si está visible.
    pub cursor_at: Option<(i32, i32)>,
    shape: Vec<u8>,
}

impl Screen {
    pub fn new(gpu: &Gpu, want_cursor: bool) -> Result<Self> {
        // SAFETY: llamadas COM con datos locales.
        let duplication = unsafe {
            // Pedir solo BGRA hace que Windows convierta también desde HDR.
            match gpu.output.cast::<IDXGIOutput5>() {
                Ok(output) => {
                    output.DuplicateOutput1(&gpu.device, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM])?
                }
                Err(_) => gpu.output.cast::<IDXGIOutput1>()?.DuplicateOutput(&gpu.device)?,
            }
        };
        Ok(Self {
            duplication,
            held: false,
            want_cursor,
            cursor: None,
            cursor_at: None,
            shape: Vec::new(),
        })
    }

    /// Mira si hay algo nuevo. Hay que llamar a [`Self::release`] en cuanto se
    /// haya usado la imagen.
    pub fn next(&mut self, gpu: &Gpu) -> windows::core::Result<Grab> {
        self.release();
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource = None;
        // Sin plazo a propósito: mientras espera, Windows retiene el cerrojo del
        // dispositivo y el codificador, que trabaja desde sus propios hilos, se
        // queda parado hasta que el juego vuelve a dibujar.
        // SAFETY: punteros de salida locales.
        match unsafe { self.duplication.AcquireNextFrame(0, &mut info, &mut resource) } {
            Ok(()) => self.held = true,
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(Grab::Same),
            Err(e) => return Err(e),
        }
        let mut moved = false;
        if self.want_cursor && info.LastMouseUpdateTime != 0 {
            let p = info.PointerPosition;
            let at = p.Visible.as_bool().then_some((p.Position.x, p.Position.y));
            moved = at != self.cursor_at;
            self.cursor_at = at;
            if info.PointerShapeBufferSize > 0 {
                moved = true;
                if let Err(e) = self.read_shape(gpu, info.PointerShapeBufferSize) {
                    log::warn!("cursor ilegible: {e}");
                    self.cursor = None;
                }
            }
        }
        match resource {
            Some(r) if info.LastPresentTime != 0 => {
                let shown = from_ticks(info.LastPresentTime);
                Ok(Grab::Frame(r.cast()?, shown, info.AccumulatedFrames.max(1)))
            }
            Some(r) if moved => Ok(Grab::Pointer(r.cast()?)),
            _ => Ok(Grab::Same),
        }
    }

    pub fn release(&mut self) {
        if std::mem::take(&mut self.held) {
            // SAFETY: hay un fotograma adquirido y ya no se usa.
            unsafe {
                let _ = self.duplication.ReleaseFrame();
            }
        }
    }

    fn read_shape(&mut self, gpu: &Gpu, size: u32) -> Result<()> {
        self.shape.resize(size as usize, 0);
        let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
        let mut needed = 0;
        // SAFETY: el búfer mide exactamente `size` bytes.
        unsafe {
            self.duplication.GetFramePointerShape(
                size,
                self.shape.as_mut_ptr().cast(),
                &mut needed,
                &mut info,
            )?;
        }
        let Some((width, height, pixels)) = decode_shape(&info, &self.shape) else {
            self.cursor = None;
            return Ok(());
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            ..Default::default()
        };
        let texture = gpu.texture(&desc, Some(&pixels))?;
        self.cursor = Some(CursorImage { texture, width, height });
        Ok(())
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.release();
    }
}

/// Pasa los tres formatos de cursor de Windows a BGRA con transparencia.
fn decode_shape(
    info: &DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    data: &[u8],
) -> Option<(u32, u32, Vec<u8>)> {
    let (width, pitch) = (info.Width as usize, info.Pitch as usize);
    let mono = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    let masked = info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
    // El monocromo trae dos máscaras, una debajo de la otra.
    let height = info.Height as usize / if mono { 2 } else { 1 };
    if width == 0 || height == 0 || data.len() < pitch * info.Height as usize {
        return None;
    }
    // Media Foundation exige medidas pares.
    let (tw, th) = (width.next_multiple_of(2), height.next_multiple_of(2));
    let mut out = vec![0u8; tw * th * 4];
    for y in 0..height {
        for x in 0..width {
            let pixel = if mono {
                let bit = |row: usize| data[row * pitch + x / 8] & (0x80 >> (x % 8)) != 0;
                match (bit(y), bit(y + height)) {
                    (true, false) => [0; 4],
                    (false, false) => [0, 0, 0, 255],
                    // «Invertir lo de debajo» se aproxima con blanco.
                    (_, true) => [255; 4],
                }
            } else {
                let at = y * pitch + x * 4;
                let [b, g, r, a] = [data[at], data[at + 1], data[at + 2], data[at + 3]];
                match (masked, a) {
                    (false, a) => [b, g, r, a],
                    (true, 0) => [b, g, r, 255],
                    (true, _) if (b, g, r) == (0, 0, 0) => [0; 4],
                    (true, _) => [255; 4],
                }
            };
            let at = (y * tw + x) * 4;
            out[at..at + 4].copy_from_slice(&pixel);
        }
    }
    Some((tw as u32, th as u32, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cursor_monocromo() {
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32,
            Width: 8,
            Height: 4,
            Pitch: 1,
            ..Default::default()
        };
        // Máscara AND y luego XOR.
        let data = [0b0111_1111, 0xFF, 0b0000_0000, 0b0100_0000];
        let (w, h, px) = decode_shape(&info, &data).unwrap();
        assert_eq!((w, h), (8, 2));
        assert_eq!(px[0..4], [0, 0, 0, 255], "negro opaco");
        assert_eq!(px[4..8], [0; 4], "transparente");
        assert_eq!(px[8 * 4 + 4..8 * 4 + 8], [255; 4], "invertido");
    }

    #[test]
    fn un_cursor_truncado_se_descarta() {
        let info = DXGI_OUTDUPL_POINTER_SHAPE_INFO {
            Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32,
            Width: 32,
            Height: 32,
            Pitch: 128,
            ..Default::default()
        };
        assert!(decode_shape(&info, &[0; 100]).is_none());
    }
}
