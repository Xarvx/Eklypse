//! Captura de ventana con Windows Graphics Capture.
//!
//! Solo ve la ventana del juego aunque haya otras delante. En Windows 10 pinta
//! un borde amarillo que no se puede quitar, así que allí no es la opción por
//! defecto.

use anyhow::Result;
use windows::Foundation::Metadata::ApiInformation;
use windows::Graphics::Capture::*;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{Interface, h};

use super::gpu::Gpu;
use super::now;
use super::screen::Grab;

const SESSION: &windows::core::HSTRING = h!("Windows.Graphics.Capture.GraphicsCaptureSession");

/// El sistema deja capturar sin borde (Windows 11).
pub fn borderless() -> bool {
    ApiInformation::IsPropertyPresent(SESSION, h!("IsBorderRequired")).unwrap_or(false)
}

pub struct Window {
    device: IDirect3DDevice,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    held: Option<Direct3D11CaptureFrame>,
}

impl Window {
    pub fn new(gpu: &Gpu, window: HWND, cursor: bool) -> Result<Self> {
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
        // SAFETY: `window` se comprueba dentro; si ya no existe, da error.
        let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(window)? };
        let dxgi: IDXGIDevice = gpu.device.cast()?;
        // SAFETY: llamada COM con un dispositivo válido.
        let device: IDirect3DDevice =
            unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi)?.cast()? };
        let size = item.Size()?;
        let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&device, format, 2, size)?;
        let session = pool.CreateCaptureSession(&item)?;
        // Cada una existe solo a partir de cierta versión de Windows.
        let _ = session.SetIsCursorCaptureEnabled(cursor);
        if borderless() {
            let _ = session.SetIsBorderRequired(false);
        }
        session.StartCapture()?;
        Ok(Self { device, pool, session, size, held: None })
    }

    /// Tamaño actual del contenido.
    pub fn size(&self) -> (u32, u32) {
        (self.size.Width.max(2) as u32, self.size.Height.max(2) as u32)
    }

    pub fn next(&mut self) -> windows::core::Result<Grab> {
        self.release();
        // Se vacía la cola y se queda el último: lo anterior ya es pasado.
        let mut count = 0;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            self.release();
            self.held = Some(frame);
            count += 1;
        }
        let Some(frame) = &self.held else { return Ok(Grab::Same) };
        let size = frame.ContentSize()?;
        let access: IDirect3DDxgiInterfaceAccess = frame.Surface()?.cast()?;
        // SAFETY: la superficie de WGC siempre es una textura 2D.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface()? };
        if size != self.size {
            self.size = size;
            let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
            self.release();
            self.pool.Recreate(&self.device, format, 2, size)?;
            return Ok(Grab::Same);
        }
        // Tras un cambio de tamaño aún llega alguna en una textura de las de antes,
        // donde no cabe entera.
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: rellena un descriptor local.
        unsafe { texture.GetDesc(&mut desc) };
        if (desc.Width as i32) < size.Width || (desc.Height as i32) < size.Height {
            return Ok(Grab::Same);
        }
        // El mismo reloj que `now`, pero del momento en que se compuso.
        let shown = frame.SystemRelativeTime().map_or_else(|_| now(), |t| t.duration);
        Ok(Grab::Frame(texture, shown, count))
    }

    pub fn release(&mut self) {
        if let Some(frame) = self.held.take() {
            let _ = frame.Close();
        }
    }
}

impl Drop for Window {
    fn drop(&mut self) {
        self.release();
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}
