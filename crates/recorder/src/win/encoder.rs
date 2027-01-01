//! Codificador de vídeo por hardware a través de Media Foundation.
//!
//! Una sola interfaz para NVENC, Quick Sync y AMF, sin librerías de cada
//! fabricante ni FFmpeg.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;

use anyhow::{Context as _, Result, bail};
use eklypse_core::profile::Codec;
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Variant::VARIANT;
use windows::core::{GUID, Interface};

use super::gpu::Gpu;
use crate::nal::Params;

fn subtype(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
    }
}

/// Codificadores por hardware, preferentemente de una GPU concreta.
fn find(codec: Codec, gpu: Option<(LUID, u32)>) -> Vec<(String, IMFActivate)> {
    let output =
        MFT_REGISTER_TYPE_INFO { guidMajorType: MFMediaType_Video, guidSubtype: subtype(codec) };
    let flags = MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER;
    let mut list = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: Media Foundation devuelve una lista de `count` elementos que hay
    // que liberar con `CoTaskMemFree`; cada activador se saca una sola vez.
    unsafe {
        if let Some((luid, _)) = gpu {
            let mut filter = None;
            if MFCreateAttributes(&mut filter, 1).is_ok()
                && let Some(filter) = filter
            {
                let raw = std::slice::from_raw_parts((&raw const luid).cast(), size_of::<LUID>());
                let _ = filter.SetBlob(&MFT_ENUM_ADAPTER_LUID, raw);
                let _ = MFTEnum2(
                    MFT_CATEGORY_VIDEO_ENCODER,
                    flags,
                    None,
                    Some(&output),
                    &filter,
                    &mut list,
                    &mut count,
                );
            }
        }
        if count == 0 {
            let _ = MFTEnumEx(
                MFT_CATEGORY_VIDEO_ENCODER,
                flags,
                None,
                Some(&output),
                &mut list,
                &mut count,
            );
        }
        let mut found = Vec::new();
        for i in 0..count as usize {
            if let Some(activate) = (*list.add(i)).take() {
                let vendor = text(&activate, &MFT_ENUM_HARDWARE_VENDOR_ID_Attribute);
                // «VEN_10DE»: descarta los de otra GPU si el filtro no existía.
                let own = gpu.is_none_or(|(_, id)| {
                    vendor.is_empty() || vendor.eq_ignore_ascii_case(&format!("VEN_{id:04X}"))
                });
                if own {
                    found.push((text(&activate, &MFT_FRIENDLY_NAME_Attribute), activate));
                }
            }
        }
        if !list.is_null() {
            CoTaskMemFree(Some(list.cast()));
        }
        found
    }
}

fn text(attributes: &IMFAttributes, key: &GUID) -> String {
    let mut buffer = [0u16; 128];
    let mut len = 0;
    // SAFETY: Media Foundation no escribe más de lo que mide el búfer.
    match unsafe { attributes.GetString(key, &mut buffer, Some(&mut len)) } {
        Ok(()) => String::from_utf16_lossy(&buffer[..(len as usize).min(buffer.len())]),
        Err(_) => String::new(),
    }
}

/// Codificadores disponibles en este equipo, para enseñarlos en la interfaz.
pub fn encoders() -> Vec<(Codec, String)> {
    let Ok(_runtime) = super::Runtime::start() else { return Vec::new() };
    [Codec::H264, Codec::Hevc]
        .into_iter()
        .flat_map(|codec| find(codec, None).into_iter().map(move |(name, _)| (codec, name)))
        .collect()
}

pub struct Settings {
    pub codec: Codec,
    pub size: (u32, u32),
    pub fps: u32,
    pub bitrate: u32,
}

/// Fotograma ya comprimido, en formato Annex B.
pub struct Encoded<'a> {
    pub time: i64,
    pub key: bool,
    pub data: &'a [u8],
}

/// Qué ha sido de las imágenes.
#[derive(Clone, Copy, Default)]
pub struct Tally {
    pub fresh: u64,
    pub repeated: u64,
    /// Nuevas que no se han podido codificar a tiempo.
    pub dropped: u64,
}

pub struct Encoder {
    pub name: String,
    pub params: Params,
    pub tally: Tally,
    codec: Codec,
    transform: IMFTransform,
    events: IMFMediaEventGenerator,
    api: Option<ICodecAPI>,
    pool: IMFVideoSampleAllocatorEx,
    spare: IMFVideoSampleAllocatorCallback,
    /// Texturas que ha llegado a crear el repartidor.
    made: u32,
    period: i64,
    /// Peticiones de imagen que el codificador tiene pendientes.
    credits: u32,
    queue: VecDeque<IMFSample>,
    /// La última imagen, por si hay que repetirla.
    last: Option<IMFSample>,
    _manager: IMFDXGIDeviceManager,
}

/// Texturas con las que se empieza y las que puede llegar a haber.
const START: u32 = 3;
const POOL: u32 = 10;
/// Imágenes que pueden esperar turno.
const QUEUE: usize = 4;

impl Encoder {
    pub fn new(gpu: &Gpu, s: &Settings) -> Result<Self> {
        let candidates = find(s.codec, Some((gpu.luid, gpu.vendor)));
        if candidates.is_empty() {
            bail!("la GPU no tiene codificador {}", s.codec.label());
        }
        let mut last = None;
        for (name, activate) in candidates {
            match Self::open(gpu, s, name.clone(), &activate) {
                Ok(encoder) => return Ok(encoder),
                Err(e) => {
                    log::warn!("{name} no arranca: {e:#}");
                    last = Some(e);
                }
            }
        }
        Err(last.context("sin codificadores")?)
    }

    fn open(gpu: &Gpu, s: &Settings, name: String, activate: &IMFActivate) -> Result<Self> {
        // SAFETY: secuencia de inicio documentada para un codificador asíncrono;
        // todos los punteros de salida son locales.
        unsafe {
            let transform: IMFTransform = activate.ActivateObject()?;
            let attributes = transform.GetAttributes()?;
            attributes.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)?;

            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.context("sin gestor de dispositivo")?;
            manager.ResetDevice(&gpu.device, token)?;
            transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager.as_raw() as usize)?;

            let api: Option<ICodecAPI> = transform.cast().ok();
            // Cada controlador admite un subconjunto: lo que falte se ignora.
            let set = |key: &GUID, value: VARIANT| {
                if let Some(api) = &api
                    && let Err(e) = api.SetValue(key, &value)
                {
                    log::debug!("{name}: ajuste {key:?} rechazado: {e}");
                }
            };
            set(
                &CODECAPI_AVEncCommonRateControlMode,
                (eAVEncCommonRateControlMode_PeakConstrainedVBR.0 as u32).into(),
            );
            set(&CODECAPI_AVEncCommonMeanBitRate, s.bitrate.into());
            set(&CODECAPI_AVEncCommonMaxBitRate, (s.bitrate / 2 * 3).into());
            set(&CODECAPI_AVEncMPVDefaultBPictureCount, 0u32.into());
            // La latencia da igual aquí, pero así el codificador retiene menos
            // imágenes: son decenas de MB menos.
            set(&CODECAPI_AVLowLatencyMode, true.into());
            // Dos claves por segundo: los clips y los recortes empiezan en una.
            let group = (s.fps / 2).max(1);
            set(&CODECAPI_AVEncMPVGOPSize, group.into());

            let output = media_type(&subtype(s.codec), s)?;
            output.SetUINT32(&MF_MT_AVG_BITRATE, s.bitrate)?;
            let profile = match s.codec {
                Codec::H264 => eAVEncH264VProfile_High.0,
                Codec::Hevc => eAVEncH265VProfile_Main_420_8.0,
            };
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
            transform.SetOutputType(0, &output, 0)?;
            let input = media_type(&MFVideoFormat_NV12, s)?;
            transform.SetInputType(0, &input, 0)?;
            // Algunos controladores olvidan los ajustes al fijar el formato.
            set(&CODECAPI_AVEncMPVGOPSize, group.into());

            let mut raw = std::ptr::null_mut();
            MFCreateVideoSampleAllocatorEx(&IMFVideoSampleAllocatorEx::IID, &mut raw)?;
            let pool = IMFVideoSampleAllocatorEx::from_raw(raw);
            pool.SetDirectXManager(&manager)?;
            let mut options = None;
            MFCreateAttributes(&mut options, 2)?;
            let options = options.context("sin atributos")?;
            let binds = D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_VIDEO_ENCODER.0;
            options.SetUINT32(&MF_SA_D3D11_BINDFLAGS, binds as u32)?;
            options.SetUINT32(&MF_SA_D3D11_USAGE, D3D11_USAGE_DEFAULT.0 as u32)?;
            // Si las texturas se pueden compartir, el codificador no hace copias.
            options.SetUINT32(&MF_SA_D3D11_SHARED_WITHOUT_MUTEX, 1)?;
            if pool.InitializeSampleAllocatorEx(START, POOL, &options, &input).is_err() {
                options.DeleteItem(&MF_SA_D3D11_SHARED_WITHOUT_MUTEX)?;
                pool.InitializeSampleAllocatorEx(START, POOL, &options, &input)?;
            }

            let events: IMFMediaEventGenerator = transform.cast()?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let mut encoder = Self {
                name,
                params: Params::default(),
                tally: Tally::default(),
                codec: s.codec,
                transform,
                events,
                api,
                spare: pool.cast()?,
                pool,
                made: START,
                period: crate::SECOND / i64::from(s.fps.max(1)),
                credits: 0,
                queue: VecDeque::new(),
                last: None,
                _manager: manager,
            };
            encoder.read_header();
            Ok(encoder)
        }
    }

    /// Algunos codificadores publican SPS y PPS aparte en vez de repetirlos.
    fn read_header(&mut self) {
        // SAFETY: el búfer se dimensiona con el tamaño que da el propio tipo.
        unsafe {
            let Ok(kind) = self.transform.GetOutputCurrentType(0) else { return };
            let Ok(size) = kind.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER) else { return };
            let mut header = vec![0; size as usize];
            if kind.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut header, None).is_ok() {
                self.params.collect(self.codec, &header);
            }
        }
    }

    /// Textura libre donde dibujar la siguiente imagen. `None` si el
    /// codificador no da abasto: esa imagen se pierde.
    pub fn blank(&mut self) -> Option<(IMFSample, ID3D11Texture2D, u32)> {
        // SAFETY: las muestras del repartidor siempre envuelven una textura.
        unsafe {
            // Pedir una cuando no quedan detiene este hilo hasta un segundo. Y es
            // este hilo el que atiende al codificador, que es quien las devuelve.
            let empty = self.spare.GetFreeSampleCount().is_ok_and(|free| free == 0);
            if self.queue.len() >= QUEUE || (empty && self.made >= POOL) {
                self.tally.dropped += 1;
                return None;
            }
            self.made += u32::from(empty);
            let sample = self.pool.AllocateSample().ok()?;
            let (texture, slice) = texture_of(&sample).ok()?;
            Some((sample, texture, slice))
        }
    }

    /// La última imagen entregada. Mientras se tenga, nadie escribe encima.
    pub fn last(&self) -> Option<Still> {
        let sample = self.last.clone()?;
        let (texture, slice) = texture_of(&sample).ok()?;
        Some(Still { texture, slice, _sample: sample })
    }

    /// Entrega una imagen nueva.
    pub fn feed(&mut self, sample: IMFSample, time: i64) -> Result<()> {
        self.tally.fresh += 1;
        self.push(&sample, time)?;
        self.last = Some(sample);
        self.submit()
    }

    /// Vuelve a entregar la última. Si el codificador va justo no merece la pena:
    /// al guardar, la anterior dura lo que haga falta.
    pub fn repeat(&mut self, time: i64) -> Result<()> {
        if self.queue.len() < QUEUE / 2
            && let Some(last) = self.last.clone()
        {
            self.tally.repeated += 1;
            self.push(&last, time)?;
        }
        self.submit()
    }

    /// Quedan imágenes esperando a que el codificador las pida.
    pub fn behind(&self) -> bool {
        !self.queue.is_empty()
    }

    fn push(&mut self, sample: &IMFSample, time: i64) -> Result<()> {
        // SAFETY: se comparte el búfer de la imagen, que nadie vuelve a tocar
        // hasta que el repartidor la recupera.
        unsafe {
            let copy = MFCreateSample()?;
            copy.AddBuffer(&sample.GetBufferByIndex(0)?)?;
            copy.SetSampleTime(time)?;
            copy.SetSampleDuration(self.period)?;
            // Mantiene viva la muestra original mientras se codifica.
            copy.SetUnknown(&HOLD, sample)?;
            self.queue.push_back(copy);
        }
        Ok(())
    }

    fn submit(&mut self) -> Result<()> {
        while self.credits > 0 {
            let Some(sample) = self.queue.pop_front() else { break };
            // SAFETY: el codificador ha pedido esta entrada.
            unsafe { self.transform.ProcessInput(0, &sample, 0)? };
            self.credits -= 1;
        }
        Ok(())
    }

    /// Pide que la próxima imagen sea un fotograma clave.
    pub fn force_key(&self) {
        if let Some(api) = &self.api {
            // SAFETY: valor local.
            unsafe {
                let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
            }
        }
    }

    /// Atiende los avisos pendientes sin esperar y entrega lo ya comprimido.
    pub fn drain(&mut self, mut sink: impl FnMut(Encoded<'_>) -> Result<()>) -> Result<()> {
        loop {
            // SAFETY: lectura de la cola de eventos del propio codificador.
            let event = match unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(event) => event,
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
                Err(e) => return Err(e.into()),
            };
            // SAFETY: consultas simples sobre el evento recibido.
            let kind = unsafe {
                event.GetStatus()?.ok()?;
                MF_EVENT_TYPE(event.GetType()? as i32)
            };
            if kind == METransformNeedInput {
                self.credits += 1;
                self.submit()?;
            } else if kind == METransformHaveOutput {
                self.take_output(&mut sink)?;
            }
        }
    }

    fn take_output(&mut self, sink: &mut impl FnMut(Encoded<'_>) -> Result<()>) -> Result<()> {
        // SAFETY: el codificador anuncia que hay salida. Los campos de la
        // estructura se liberan justo después, pase lo que pase.
        unsafe {
            let mut slot = [MFT_OUTPUT_DATA_BUFFER::default()];
            let info = self.transform.GetOutputStreamInfo(0)?;
            let provides =
                MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
            if info.dwFlags & provides as u32 == 0 {
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize)?)?;
                slot[0].pSample = ManuallyDrop::new(Some(sample));
            }
            let mut status = 0;
            let result = self.transform.ProcessOutput(0, &mut slot, &mut status);
            let sample = ManuallyDrop::take(&mut slot[0].pSample);
            drop(ManuallyDrop::take(&mut slot[0].pEvents));
            match result {
                Ok(()) => {}
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    let kind = self.transform.GetOutputAvailableType(0, 0)?;
                    self.transform.SetOutputType(0, &kind, 0)?;
                    self.read_header();
                    return Ok(());
                }
                Err(e) => return Err(e.into()),
            }
            let sample = sample.context("salida vacía")?;
            let key = sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0;
            let time = sample.GetSampleTime()?;
            let buffer = sample.ConvertToContiguousBuffer()?;
            let (mut data, mut len) = (std::ptr::null_mut(), 0);
            buffer.Lock(&mut data, None, Some(&mut len))?;
            let data = std::slice::from_raw_parts(data, len as usize);
            if key || !self.params.complete(self.codec) {
                self.params.collect(self.codec, data);
            }
            let result = sink(Encoded { time, key, data });
            buffer.Unlock()?;
            result
        }
    }
}

/// Una imagen ya convertida.
pub struct Still {
    pub texture: ID3D11Texture2D,
    pub slice: u32,
    _sample: IMFSample,
}

/// La textura que lleva dentro una muestra del repartidor, y en qué parte de ella está.
fn texture_of(sample: &IMFSample) -> windows::core::Result<(ID3D11Texture2D, u32)> {
    // SAFETY: las muestras del repartidor siempre envuelven una textura.
    unsafe {
        let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
        let mut raw = std::ptr::null_mut();
        buffer.GetResource(&ID3D11Texture2D::IID, &mut raw)?;
        Ok((ID3D11Texture2D::from_raw(raw), buffer.GetSubresourceIndex()?))
    }
}

/// Atributo privado que ata la muestra del repartidor a su copia.
const HOLD: GUID = GUID::from_u128(0x6d2a4c1e_7f0b_4f7e_9a55_1ec1ab5e0001);

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: cierre ordenado; los errores ya no importan.
        unsafe {
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
            if let Ok(shutdown) = self.transform.cast::<IMFShutdown>() {
                let _ = shutdown.Shutdown();
            }
        }
    }
}

fn media_type(subtype: &GUID, s: &Settings) -> Result<IMFMediaType> {
    let pair = |a: u32, b: u32| u64::from(a) << 32 | u64::from(b);
    // SAFETY: atributos de un tipo recién creado.
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, subtype)?;
        kind.SetUINT64(&MF_MT_FRAME_SIZE, pair(s.size.0, s.size.1))?;
        kind.SetUINT64(&MF_MT_FRAME_RATE, pair(s.fps, 1))?;
        kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pair(1, 1))?;
        kind.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        kind.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0 as u32)?;
        kind.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        Ok(kind)
    }
}
