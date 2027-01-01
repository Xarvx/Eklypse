//! Dispositivo D3D11 y conversión de color sin pasar por la CPU.

use std::mem::ManuallyDrop;

use anyhow::{Context as _, Result, bail};
use windows::Win32::Foundation::{HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::HMONITOR;
use windows::core::Interface;

use super::layer::Layer;

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub output: IDXGIOutput,
    pub luid: LUID,
    pub vendor: u32,
    /// Rectángulo del monitor en el escritorio.
    pub desktop: RECT,
}

impl Gpu {
    /// La GPU a la que está enchufado el monitor. Es la que ya tiene la imagen
    /// en su memoria: capturar y codificar en ella evita copias, y en portátiles
    /// híbridos deja la del juego completamente libre.
    pub fn for_monitor(monitor: HMONITOR) -> Result<Self> {
        // SAFETY: llamadas COM normales; los punteros de salida son locales.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
            for a in 0.. {
                let Ok(adapter) = factory.EnumAdapters1(a) else { break };
                for o in 0.. {
                    let Ok(output) = adapter.EnumOutputs(o) else { break };
                    let desc = output.GetDesc()?;
                    if desc.Monitor == monitor {
                        return Self::open(&adapter, output, desc.DesktopCoordinates);
                    }
                }
            }
        }
        bail!("ninguna GPU tiene conectado ese monitor")
    }

    unsafe fn open(adapter: &IDXGIAdapter1, output: IDXGIOutput, desktop: RECT) -> Result<Self> {
        let (mut device, mut context) = (None, None);
        // SAFETY: igual que en `for_monitor`.
        unsafe {
            D3D11CreateDevice(
                adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            let device = device.context("D3D11 sin dispositivo")?;
            let context = context.context("D3D11 sin contexto")?;
            // Media Foundation usa el dispositivo desde sus propios hilos.
            let threads: ID3D11Multithread = context.cast()?;
            let _ = threads.SetMultithreadProtected(true);
            // Con la GPU al 100 % el juego podría dejar sin turno a la captura.
            // Necesita privilegios que casi nunca hay: si no se puede, da igual.
            let dxgi: IDXGIDevice = device.cast()?;
            let _ = dxgi.SetGPUThreadPriority(7);
            let desc = adapter.GetDesc1()?;
            Ok(Self {
                device,
                context,
                output,
                luid: desc.AdapterLuid,
                vendor: desc.VendorId,
                desktop,
            })
        }
    }

    pub fn texture(
        &self,
        desc: &D3D11_TEXTURE2D_DESC,
        data: Option<&[u8]>,
    ) -> Result<ID3D11Texture2D> {
        let mut texture = None;
        let initial = data.map(|d| D3D11_SUBRESOURCE_DATA {
            pSysMem: d.as_ptr().cast(),
            SysMemPitch: desc.Width * 4,
            SysMemSlicePitch: 0,
        });
        // SAFETY: si hay datos, cubren `Width × Height` píxeles de 4 bytes.
        unsafe {
            self.device.CreateTexture2D(
                desc,
                initial.as_ref().map(std::ptr::from_ref),
                Some(&mut texture),
            )?;
        }
        texture.context("textura vacía")
    }
}

/// Puntero del ratón para dibujarlo encima de la captura.
pub struct CursorImage {
    pub texture: ID3D11Texture2D,
    pub width: u32,
    pub height: u32,
}

/// Lo que se puede llegar a poner encima del vídeo: los controles y el cursor.
const LAYERS: usize = 2;

/// Convierte y escala BGRA → NV12 con el hardware de vídeo de la GPU.
pub struct Converter {
    video: ID3D11VideoDevice,
    context: ID3D11VideoContext,
    pool: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    output: (u32, u32),
    /// Cuántas imágenes con transparencia sabe poner encima el hardware, sin contar más
    /// de las que hacen falta.
    layers: usize,
    /// Últimas vistas creadas: las texturas se repiten en cada fotograma.
    views: Vec<(*mut core::ffi::c_void, u32, ID3D11VideoProcessorInputView)>,
    /// Lo mismo para las de salida, que también distinguen la capa.
    targets: Vec<(*mut core::ffi::c_void, u32, ID3D11VideoProcessorOutputView)>,
}

impl Converter {
    pub fn new(gpu: &Gpu, input: (u32, u32), output: (u32, u32), fps: u32) -> Result<Self> {
        let rate = DXGI_RATIONAL { Numerator: fps, Denominator: 1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: input.0,
            InputHeight: input.1,
            OutputFrameRate: rate,
            OutputWidth: output.0,
            OutputHeight: output.1,
            Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
        };
        // SAFETY: llamadas COM; los descriptores viven durante la llamada.
        unsafe {
            let video: ID3D11VideoDevice = gpu.device.cast()?;
            let context: ID3D11VideoContext = gpu.context.cast()?;
            let pool = video.CreateVideoProcessorEnumerator(&desc)?;
            let processor = video.CreateVideoProcessor(&pool, 0)?;
            let mut caps = D3D11_VIDEO_PROCESSOR_CAPS::default();
            pool.GetVideoProcessorCaps(&mut caps)?;

            let extended: ID3D11VideoContext1 = context.cast()?;
            extended.VideoProcessorSetOutputColorSpace1(
                &processor,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
            for stream in 0..=LAYERS as u32 {
                extended.VideoProcessorSetStreamColorSpace1(
                    &processor,
                    stream,
                    DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
                );
                context.VideoProcessorSetStreamFrameFormat(
                    &processor,
                    stream,
                    D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                );
                // Sin «mejoras» del controlador: ni realce ni contraste automático.
                context.VideoProcessorSetStreamAutoProcessingMode(&processor, stream, false);
                context.VideoProcessorSetStreamAlpha(&processor, stream, stream > 0, 1.0);
            }
            let layers = (caps.MaxInputStreams.saturating_sub(1) as usize).min(LAYERS);
            Ok(Self {
                video,
                context,
                pool,
                processor,
                output,
                layers,
                views: Vec::new(),
                targets: Vec::new(),
            })
        }
    }

    /// Para poner algo encima de una imagen ya convertida, sin cambiarle nada más.
    pub fn over(gpu: &Gpu, size: (u32, u32), fps: u32) -> Result<Self> {
        let converter = Self::new(gpu, size, size, fps)?;
        // SAFETY: llamada COM corriente.
        unsafe {
            converter.context.cast::<ID3D11VideoContext1>()?.VideoProcessorSetStreamColorSpace1(
                &converter.processor,
                0,
                DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
            );
        }
        Ok(converter)
    }

    /// Se puede poner algo encima del vídeo.
    pub fn can_layer(&self) -> bool {
        self.layers > 0
    }

    fn input_view(
        &mut self,
        texture: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<ID3D11VideoProcessorInputView> {
        let key = texture.as_raw();
        if let Some((.., view)) = self.views.iter().find(|(k, s, _)| (*k, *s) == (key, slice)) {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
            FourCC: 0,
            ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
            Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice },
            },
        };
        let mut view = None;
        // SAFETY: la vista retiene la textura, así que la clave no se recicla
        // mientras siga en la lista.
        unsafe {
            self.video.CreateVideoProcessorInputView(
                texture,
                &self.pool,
                &desc,
                Some(&mut view),
            )?;
        }
        let view = view.context("vista de entrada vacía")?;
        if self.views.len() >= 8 {
            self.views.remove(0);
        }
        self.views.push((key, slice, view.clone()));
        Ok(view)
    }

    fn output_view(
        &mut self,
        texture: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<ID3D11VideoProcessorOutputView> {
        let key = texture.as_raw();
        if let Some((.., view)) = self.targets.iter().find(|(k, s, _)| (*k, *s) == (key, slice)) {
            return Ok(view.clone());
        }
        let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
            ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                Texture2DArray: D3D11_TEX2D_ARRAY_VPOV {
                    MipSlice: 0,
                    FirstArraySlice: slice,
                    ArraySize: 1,
                },
            },
        };
        let mut view = None;
        // SAFETY: igual que las de entrada, la vista retiene su textura.
        unsafe {
            self.video.CreateVideoProcessorOutputView(
                texture,
                &self.pool,
                &desc,
                Some(&mut view),
            )?;
        }
        let view = view.context("vista de salida vacía")?;
        // Dos codificadores con diez texturas cada uno, y algo de margen.
        if self.targets.len() >= 24 {
            self.targets.remove(0);
        }
        self.targets.push((key, slice, view.clone()));
        Ok(view)
    }

    /// Dibuja `source` (una parte de la textura, recortada a `crop`) y encima lo que toque: los controles y el
    /// cursor.
    pub fn convert(
        &mut self,
        (source, part): (&ID3D11Texture2D, u32),
        crop: RECT,
        controls: Option<&Layer>,
        cursor: Option<(&CursorImage, (i32, i32))>,
        target: &ID3D11Texture2D,
        slice: u32,
    ) -> Result<()> {
        let (cw, ch) = ((crop.right - crop.left).max(1), (crop.bottom - crop.top).max(1));
        let (ow, oh) = (self.output.0 as i32, self.output.1 as i32);
        // Encaja sin deformar; las bandas que queden salen negras.
        let scale = (ow as f32 / cw as f32).min(oh as f32 / ch as f32);
        let (dw, dh) = ((cw as f32 * scale).round() as i32, (ch as f32 * scale).round() as i32);
        let (dw, dh) = (if ow - dw < 4 { ow } else { dw }, if oh - dh < 4 { oh } else { dh });
        let (dx, dy) = (((ow - dw) / 2) & !1, ((oh - dh) / 2) & !1);
        let dest = RECT { left: dx, top: dy, right: dx + dw, bottom: dy + dh };

        // De abajo arriba. Si no caben todas, se queda sin sitio el cursor.
        let mut layers = vec![(self.input_view(source, part)?, crop, dest)];
        if let Some(layer) = controls.filter(|_| layers.len() <= self.layers) {
            layers.push((self.input_view(&layer.texture, 0)?, layer.from, layer.to));
        }
        if let Some((image, at)) = cursor.filter(|_| layers.len() <= self.layers)
            && let Some((from, to)) = place_cursor(image, at, crop, dest, scale)
        {
            layers.push((self.input_view(&image.texture, 0)?, from, to));
        }
        let out = self.output_view(target, slice)?;
        let (context, processor) = (&self.context, &self.processor);
        let mut streams = Vec::with_capacity(layers.len());
        for (view, from, to) in layers {
            let number = streams.len() as u32;
            // SAFETY: los rectángulos viven durante cada llamada.
            unsafe {
                context.VideoProcessorSetStreamSourceRect(processor, number, true, Some(&from));
                context.VideoProcessorSetStreamDestRect(processor, number, true, Some(&to));
            }
            streams.push(stream(view));
        }
        // SAFETY: las vistas y los descriptores viven durante la llamada.
        let result = unsafe { context.VideoProcessorBlt(processor, &out, 0, &streams) };
        for s in &mut streams {
            // SAFETY: cada vista se clonó para esta llamada y se libera una vez.
            unsafe { ManuallyDrop::drop(&mut s.pInputSurface) };
        }
        Ok(result?)
    }
}

fn stream(view: ID3D11VideoProcessorInputView) -> D3D11_VIDEO_PROCESSOR_STREAM {
    D3D11_VIDEO_PROCESSOR_STREAM {
        Enable: true.into(),
        pInputSurface: ManuallyDrop::new(Some(view)),
        ..Default::default()
    }
}

/// Recorta el cursor a la zona visible: el hardware no admite salirse.
fn place_cursor(
    image: &CursorImage,
    (x, y): (i32, i32),
    crop: RECT,
    dest: RECT,
    scale: f32,
) -> Option<(RECT, RECT)> {
    let (left, top) = (x.max(crop.left), y.max(crop.top));
    let right = (x + image.width as i32).min(crop.right);
    let bottom = (y + image.height as i32).min(crop.bottom);
    if right - left < 2 || bottom - top < 2 {
        return None;
    }
    let from = RECT { left: left - x, top: top - y, right: right - x, bottom: bottom - y };
    let sx = |v: i32| dest.left + ((v - crop.left) as f32 * scale).round() as i32;
    let sy = |v: i32| dest.top + ((v - crop.top) as f32 * scale).round() as i32;
    let to = RECT {
        left: sx(left),
        top: sy(top),
        right: sx(right).min(dest.right),
        bottom: sy(bottom).min(dest.bottom),
    };
    (to.right - to.left >= 2 && to.bottom - to.top >= 2).then_some((from, to))
}
