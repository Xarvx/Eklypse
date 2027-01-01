//! Ver los clips dentro de la ventana y sacarles una miniatura.
//!
//! Se usa el reproductor que ya trae Windows, con la gráfica descodificando. El
//! fotograma se pide al tamaño exacto en que se va a ver.

use std::fs;
use std::path::Path;

use egui::ColorImage;
use image::DynamicImage;
use image::codecs::jpeg::JpegEncoder;

#[cfg(windows)]
pub use win::{Frames, Player};

const THUMB: (u32, u32) = (480, 270);

/// Reduce una imagen a miniatura y la deja guardada en `save`.
pub fn shrink(image: DynamicImage, save: &Path) -> ColorImage {
    let (w, h) = (image.width().max(1), image.height().max(1));
    let scale = (THUMB.0 as f32 / w as f32).min(THUMB.1 as f32 / h as f32).min(1.0);
    let (tw, th) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
    let small = image.thumbnail_exact(tw.max(1), th.max(1));
    let mut jpeg = Vec::new();
    if JpegEncoder::new_with_quality(&mut jpeg, 84).encode_image(&small.to_rgb8()).is_ok() {
        if let Some(dir) = save.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let _ = fs::write(save, jpeg);
    }
    let size = [small.width() as usize, small.height() as usize];
    ColorImage::from_rgba_unmultiplied(size, &small.to_rgba8())
}

#[cfg(windows)]
mod win {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use egui::{Color32, ColorImage, Context};
    use image::RgbaImage;
    use windows::Win32::Foundation::{HMODULE, RECT, S_OK};
    use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
    use windows::Win32::Graphics::Direct3D11::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    use windows::Win32::Media::MediaFoundation::*;
    use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::core::{BSTR, GUID, HSTRING, Interface, Result};
    use windows_core::implement;

    const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

    /// Saca fotogramas sueltos. Arranca Media Foundation la primera vez que hace
    /// falta y no antes: si las miniaturas ya están en disco, no se carga nada.
    #[derive(Default)]
    pub struct Frames {
        started: bool,
    }

    impl Frames {
        /// Fotograma representativo de un clip, guardado además en `save`.
        pub fn grab(&mut self, clip: &Path, save: &Path) -> Option<ColorImage> {
            if !self.started {
                // SAFETY: inicialización por hilo, equilibrada al acabar el proceso.
                unsafe {
                    let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
                    MFStartup(MF_VERSION, MFSTARTUP_LITE).ok()?;
                }
                self.started = true;
            }
            let image = match read_frame(clip) {
                Ok(image) => image?,
                Err(e) => {
                    log::debug!("sin miniatura: {e}");
                    return None;
                }
            };
            Some(super::shrink(image::DynamicImage::ImageRgba8(image), save))
        }
    }

    fn read_frame(clip: &Path) -> Result<Option<RgbaImage>> {
        // SAFETY: objetos de Media Foundation usados solo en este hilo; el búfer
        // se lee dentro de lo que mide mientras está bloqueado.
        unsafe {
            let mut options = None;
            MFCreateAttributes(&mut options, 1)?;
            let options = options.ok_or_else(windows::core::Error::empty)?;
            options.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(clip), &options)?;
            reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
            reader.SetStreamSelection(VIDEO, true)?;
            let wanted = MFCreateMediaType()?;
            wanted.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            wanted.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(VIDEO, None, &wanted)?;

            // Lo interesante de un clip suele estar cerca del final.
            let source = MF_SOURCE_READER_MEDIASOURCE.0 as u32;
            let length = reader.GetPresentationAttribute(source, &MF_PD_DURATION)?;
            let length = u64::try_from(&length).unwrap_or(0) as i64;
            reader.SetCurrentPosition(&GUID::zeroed(), &PROPVARIANT::from(length / 10 * 7))?;

            let mut sample: Option<IMFSample> = None;
            for _ in 0..64 {
                let mut flags = 0;
                reader.ReadSample(VIDEO, 0, None, Some(&mut flags), None, Some(&mut sample))?;
                let over = MF_SOURCE_READERF_ENDOFSTREAM.0 | MF_SOURCE_READERF_ERROR.0;
                if sample.is_some() || flags & over as u32 != 0 {
                    break;
                }
            }
            let Some(sample) = sample else { return Ok(None) };
            let kind = reader.GetCurrentMediaType(VIDEO)?;
            let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
            let (w, h) = ((size >> 32) as usize, size as u32 as usize);
            let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).map_or(w as i32 * 4, |s| s as i32);

            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let bytes = std::slice::from_raw_parts(data, len as usize);
            let row = stride.unsigned_abs() as usize;
            let mut out = Vec::with_capacity(w * h * 4);
            for y in 0..h {
                let line = if stride < 0 { h - 1 - y } else { y };
                let Some(pixels) = bytes.get(line * row..line * row + w * 4) else { break };
                out.extend(pixels.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]));
            }
            buffer.Unlock()?;
            Ok(RgbaImage::from_raw(w as u32, h as u32, out))
        }
    }

    #[derive(Default)]
    struct Signals {
        ready: AtomicBool,
        failed: AtomicBool,
    }

    /// Recibe los avisos del reproductor desde sus propios hilos.
    #[implement(IMFMediaEngineNotify)]
    struct Listener {
        signals: Arc<Signals>,
        ctx: Context,
    }

    impl IMFMediaEngineNotify_Impl for Listener_Impl {
        fn EventNotify(&self, event: u32, _: usize, _: u32) -> Result<()> {
            match MF_MEDIA_ENGINE_EVENT(event as i32) {
                MF_MEDIA_ENGINE_EVENT_FIRSTFRAMEREADY => {
                    self.signals.ready.store(true, Ordering::Release);
                }
                MF_MEDIA_ENGINE_EVENT_ERROR => self.signals.failed.store(true, Ordering::Release),
                MF_MEDIA_ENGINE_EVENT_SEEKED | MF_MEDIA_ENGINE_EVENT_ENDED => {}
                _ => return Ok(()),
            }
            self.ctx.request_repaint();
            Ok(())
        }
    }

    pub struct Player {
        engine: IMFMediaEngine,
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        /// Destino en la gráfica y su copia legible, del tamaño en pantalla.
        surface: Option<((u32, u32), ID3D11Texture2D, ID3D11Texture2D)>,
        signals: Arc<Signals>,
        // El reproductor lo usa mientras viva.
        _manager: IMFDXGIDeviceManager,
    }

    impl Player {
        pub fn open(clip: &Path, ctx: &Context) -> Result<Self> {
            // SAFETY: creación estándar de objetos COM; todos se quedan en `Self`.
            unsafe {
                MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
                let mut device = None;
                let mut context = None;
                D3D11CreateDevice(
                    None,
                    D3D_DRIVER_TYPE_HARDWARE,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut device),
                    None,
                    Some(&mut context),
                )?;
                let missing = windows::core::Error::empty;
                let device: ID3D11Device = device.ok_or_else(missing)?;
                let context: ID3D11DeviceContext = context.ok_or_else(missing)?;
                let _ = context.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);

                let (mut token, mut manager) = (0, None);
                MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
                let manager = manager.ok_or_else(missing)?;
                manager.ResetDevice(&device, token)?;

                let signals = Arc::new(Signals::default());
                let listener: IMFMediaEngineNotify =
                    Listener { signals: signals.clone(), ctx: ctx.clone() }.into();
                let mut options = None;
                MFCreateAttributes(&mut options, 3)?;
                let options = options.ok_or_else(missing)?;
                options.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &listener)?;
                options.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
                options.SetUINT32(
                    &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                    DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
                )?;
                let factory: IMFMediaEngineClassFactory =
                    CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
                let engine = factory.CreateInstance(0, &options)?;
                engine.SetPreload(MF_MEDIA_ENGINE_PRELOAD_AUTOMATIC)?;
                engine.SetSource(&BSTR::from(clip.to_string_lossy().as_ref()))?;
                Ok(Self { engine, device, context, surface: None, signals, _manager: manager })
            }
        }

        pub fn failed(&self) -> bool {
            self.signals.failed.load(Ordering::Acquire)
        }

        pub fn ready(&self) -> bool {
            self.signals.ready.load(Ordering::Acquire)
        }

        pub fn time(&self) -> f32 {
            // SAFETY: consulta sin parámetros.
            unsafe { self.engine.GetCurrentTime() as f32 }
        }

        pub fn seek(&self, time: f32) {
            // SAFETY: llamada sin punteros.
            unsafe {
                let _ = self.engine.SetCurrentTime(f64::from(time));
            }
        }

        /// Va de camino a otro momento.
        pub fn seeking(&self) -> bool {
            // SAFETY: consulta sin parámetros.
            unsafe { self.engine.IsSeeking().as_bool() }
        }

        pub fn playing(&self) -> bool {
            // SAFETY: consultas sin parámetros.
            unsafe { !self.engine.IsPaused().as_bool() && !self.engine.IsEnded().as_bool() }
        }

        pub fn play(&self) {
            // SAFETY: llamada sin punteros.
            unsafe {
                let _ = self.engine.Play();
            }
        }

        pub fn pause(&self) {
            // SAFETY: llamada sin punteros.
            unsafe {
                let _ = self.engine.Pause();
            }
        }

        /// De 0 a 1.
        pub fn set_volume(&self, volume: f32) {
            // SAFETY: llamada sin punteros.
            unsafe {
                let _ = self.engine.SetVolume(f64::from(volume.clamp(0.0, 1.0)));
            }
        }

        /// El fotograma actual a `size` píxeles, o `None` si no ha cambiado.
        pub fn frame(&mut self, size: (u32, u32)) -> Option<ColorImage> {
            if !self.ready() || size.0 < 2 || size.1 < 2 {
                return None;
            }
            let resized = self.surface.as_ref().is_none_or(|s| s.0 != size);
            if resized {
                self.surface = self.surface(size).ok();
            }
            let (_, target, copy) = self.surface.as_ref()?;
            // SAFETY: las texturas miden `size`; se lee dentro de cada fila.
            unsafe {
                let mut time = 0;
                let tick =
                    (self.engine.vtable().OnVideoStreamTick)(self.engine.as_raw(), &mut time);
                if tick != S_OK && !resized {
                    return None;
                }
                let place =
                    RECT { right: size.0 as i32, bottom: size.1 as i32, ..Default::default() };
                self.engine.TransferVideoFrame(target, None, &place, None).ok()?;
                self.context.CopyResource(copy, target);
                let mut map = D3D11_MAPPED_SUBRESOURCE::default();
                self.context.Map(copy, 0, D3D11_MAP_READ, 0, Some(&mut map)).ok()?;
                let (w, h) = (size.0 as usize, size.1 as usize);
                let mut pixels = Vec::with_capacity(w * h);
                for y in 0..h {
                    let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
                    let row = std::slice::from_raw_parts(row, w * 4);
                    pixels.extend(
                        row.as_chunks::<4>().0.iter().map(|p| Color32::from_rgb(p[2], p[1], p[0])),
                    );
                }
                self.context.Unmap(copy, 0);
                Some(ColorImage::new([w, h], pixels))
            }
        }

        #[allow(clippy::type_complexity)]
        fn surface(
            &self,
            size: (u32, u32),
        ) -> Result<((u32, u32), ID3D11Texture2D, ID3D11Texture2D)> {
            let target = D3D11_TEXTURE2D_DESC {
                Width: size.0,
                Height: size.1,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: (D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
                ..Default::default()
            };
            let copy = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..target
            };
            let create = |desc: &D3D11_TEXTURE2D_DESC| {
                let mut texture = None;
                // SAFETY: la descripción es válida y el resultado se comprueba.
                unsafe { self.device.CreateTexture2D(desc, None, Some(&mut texture))? };
                texture.ok_or_else(windows::core::Error::empty)
            };
            Ok((size, create(&target)?, create(&copy)?))
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            // SAFETY: apaga el reproductor antes de soltar lo que usa.
            unsafe {
                let _ = self.engine.Shutdown();
            }
        }
    }
}

#[cfg(not(windows))]
pub use other::{Frames, Player};

#[cfg(not(windows))]
mod other {
    use std::io;
    use std::path::Path;

    use egui::{ColorImage, Context};

    #[derive(Default)]
    pub struct Frames;

    impl Frames {
        pub fn grab(&mut self, _: &Path, _: &Path) -> Option<ColorImage> {
            None
        }
    }

    /// Aún no hay reproductor fuera de Windows.
    pub enum Player {}

    impl Player {
        pub fn open(_: &Path, _: &Context) -> io::Result<Self> {
            Err(io::ErrorKind::Unsupported.into())
        }

        pub fn failed(&self) -> bool {
            match *self {}
        }

        pub fn ready(&self) -> bool {
            match *self {}
        }

        pub fn time(&self) -> f32 {
            match *self {}
        }

        pub fn seek(&self, _: f32) {
            match *self {}
        }

        pub fn seeking(&self) -> bool {
            match *self {}
        }

        pub fn playing(&self) -> bool {
            match *self {}
        }

        pub fn play(&self) {
            match *self {}
        }

        pub fn pause(&self) {
            match *self {}
        }

        pub fn set_volume(&self, _: f32) {
            match *self {}
        }

        pub fn frame(&mut self, _: (u32, u32)) -> Option<ColorImage> {
            match *self {}
        }
    }
}
