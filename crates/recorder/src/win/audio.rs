//! Sonido: captura con WASAPI, mezcla y compresión a AAC.
//!
//! Se mezcla y comprime por tandas de 80 ms en lugar de cada 10 ms, que es lo
//! normal en directo: para un búfer de repetición la latencia da igual. La
//! excepción es la lectura del audio de un proceso, que no puede esperar.

use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use eklypse_core::profile::{Audio, GameAudio};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::*;
use windows::Win32::Media::MediaFoundation::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{GUID, HSTRING, IUnknown, Interface, PWSTR, implement, w};

use super::session::{Shared, Sleeper};
use super::{Runtime, now};
use crate::SECOND;
use crate::save::{AUDIO_FRAME, AUDIO_RATE};

const CHANNELS: usize = 2;
const TICK: Duration = Duration::from_millis(80);
/// Windows solo guarda 30 ms del audio de un proceso, se pida lo que se pida, y
/// lo que no se recoja a tiempo se pierde.
const PROCESS_TICK: i64 = SECOND * 15 / 1000;
/// Lo que se espera a que lleguen los datos de un instante antes de mezclarlo.
const SETTLE: i64 = SECOND * 12 / 100;
/// Desfase por debajo del cual dos paquetes se consideran seguidos. Menor que un
/// paquete (10 ms) para que la pérdida de uno se note y se rellene en su sitio.
const JITTER: i64 = AUDIO_RATE as i64 / 125;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// Micrófonos conectados; el predeterminado, el primero.
pub fn microphones() -> Vec<Device> {
    let Ok(_runtime) = Runtime::start() else { return Vec::new() };
    list_microphones().unwrap_or_else(|e| {
        log::warn!("no se pudieron listar los micrófonos: {e:#}");
        Vec::new()
    })
}

fn list_microphones() -> Result<Vec<Device>> {
    const FRIENDLY_NAME: PROPERTYKEY =
        PROPERTYKEY { fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 14 };
    // SAFETY: llamadas COM; las cadenas devueltas se copian y se liberan.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let main = all.GetDefaultAudioEndpoint(eCapture, eConsole).and_then(|d| d.GetId());
        let main = main.map(|id| take_string(id)).unwrap_or_default();
        let devices = all.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..devices.GetCount()? {
            let device = devices.Item(i)?;
            let id = take_string(device.GetId()?);
            let value = device.OpenPropertyStore(STGM_READ)?.GetValue(&FRIENDLY_NAME)?;
            let name = PropVariantToStringAlloc(&value).map(|s| take_string(s)).unwrap_or_default();
            out.push(Device { id, name });
        }
        out.sort_by_key(|d| d.id != main);
        Ok(out)
    }
}

unsafe fn take_string(text: PWSTR) -> String {
    // SAFETY: lo garantiza quien llama: cadena válida asignada por COM.
    unsafe {
        let out = text.to_string().unwrap_or_default();
        CoTaskMemFree(Some(text.0.cast_const().cast()));
        out
    }
}

/// Qué escuchar.
#[derive(Clone, Debug)]
enum Input {
    Process(u32),
    System,
    Microphone(String),
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct Activated(Sender<()>);

impl IActivateAudioInterfaceCompletionHandler_Impl for Activated_Impl {
    fn ActivateCompleted(
        &self,
        _: windows::core::Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        let _ = self.0.send(());
        Ok(())
    }
}

fn open_process(pid: u32) -> Result<IAudioClient> {
    let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    };
    let blob = BLOB { cbSize: size_of_val(&params) as u32, pBlobData: (&raw mut params).cast() };
    let inner = PROPVARIANT_0_0 {
        vt: VT_BLOB,
        wReserved1: 0,
        wReserved2: 0,
        wReserved3: 0,
        Anonymous: PROPVARIANT_0_0_0 { blob },
    };
    // Sin destruir: el blob apunta a la pila, no a memoria de COM.
    let variant = ManuallyDrop::new(PROPVARIANT {
        Anonymous: PROPVARIANT_0 { Anonymous: ManuallyDrop::new(inner) },
    });
    let (done, wait) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(done).into();
    // SAFETY: `params` y `variant` viven hasta que la operación termina.
    unsafe {
        let operation = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&raw const *variant),
            &handler,
        )?;
        wait.recv_timeout(Duration::from_secs(3)).context("el audio del juego no responde")?;
        let (mut result, mut interface) = (windows::core::HRESULT(0), None::<IUnknown>);
        operation.GetActivateResult(&mut result, &mut interface)?;
        result.ok()?;
        Ok(interface.context("sin cliente de audio")?.cast()?)
    }
}

fn open_endpoint(input: &Input) -> Result<IAudioClient> {
    // SAFETY: llamadas COM con cadenas que viven durante la llamada.
    unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = match input {
            Input::Microphone(id) if !id.is_empty() => {
                let id = HSTRING::from(id.as_str());
                // Si el elegido está desenchufado se usa el predeterminado.
                all.GetDevice(&id)
                    .and_then(|d| {
                        (d.GetState()? == DEVICE_STATE_ACTIVE)
                            .then_some(d)
                            .ok_or_else(windows::core::Error::empty)
                    })
                    .or_else(|_| all.GetDefaultAudioEndpoint(eCapture, eConsole))?
            }
            Input::Microphone(_) => all.GetDefaultAudioEndpoint(eCapture, eConsole)?,
            _ => all.GetDefaultAudioEndpoint(eRender, eConsole)?,
        };
        Ok(device.Activate(CLSCTX_ALL, None)?)
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Un flujo de WASAPI con sus muestras colocadas en la línea de tiempo.
struct Source {
    input: Input,
    volume: f32,
    stream: Option<(IAudioClient, IAudioCaptureClient)>,
    retry: Instant,
    /// Muestras pendientes; la primera corresponde al índice `start`.
    pending: VecDeque<[f32; CHANNELS]>,
    start: i64,
}

impl Source {
    fn new(input: Input, volume: f32) -> Self {
        let retry = Instant::now();
        Self { input, volume, stream: None, retry, pending: VecDeque::new(), start: 0 }
    }

    fn open(&mut self) -> Result<()> {
        let client = match &self.input {
            Input::Process(pid) => match open_process(*pid) {
                Ok(client) => client,
                Err(e) => {
                    // Windows anterior a la 2004: se graba todo el sistema.
                    log::warn!("sin audio por proceso, se usa el del sistema: {e:#}");
                    self.input = Input::System;
                    open_endpoint(&self.input)?
                }
            },
            other => open_endpoint(other)?,
        };
        let format = WAVEFORMATEX {
            wFormatTag: 3, // WAVE_FORMAT_IEEE_FLOAT
            nChannels: CHANNELS as u16,
            nSamplesPerSec: AUDIO_RATE,
            nAvgBytesPerSec: AUDIO_RATE * 8,
            nBlockAlign: 8,
            wBitsPerSample: 32,
            cbSize: 0,
        };
        // Windows convierte frecuencia y canales: no hace falta remuestrear.
        let mut flags =
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        if !matches!(self.input, Input::Microphone(_)) {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        // SAFETY: `format` vive durante la llamada.
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND / 2, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            self.stream = Some((client, capture));
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.retry = Instant::now();
        if let Some((client, _)) = self.stream.take() {
            // SAFETY: cliente iniciado por nosotros.
            unsafe {
                let _ = client.Stop();
            }
        }
    }

    /// Lee todo lo que haya. Si el dispositivo desaparece, reintenta cada segundo.
    fn poll(&mut self, shared: &Shared) {
        if self.stream.is_none() {
            if Instant::now() < self.retry {
                return;
            }
            self.retry = Instant::now() + Duration::from_secs(1);
            if let Err(e) = self.open() {
                log::warn!("audio no disponible ({:?}): {e:#}", self.input);
                return;
            }
        }
        if let Err(e) = self.read(shared) {
            log::info!("el audio se reinicia ({:?}): {e}", self.input);
            self.stop();
        }
    }

    fn read(&mut self, shared: &Shared) -> windows::core::Result<()> {
        let Some((_, capture)) = &self.stream else { return Ok(()) };
        let capture = capture.clone();
        // SAFETY: WASAPI garantiza `frames` muestras en `data` hasta soltarlas.
        unsafe {
            while capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                let bad_time = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let at = if bad_time || at == 0 { now() } else { at as i64 };
                if let Some(time) = shared.timeline.at(at) {
                    let index = samples(time);
                    if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                        self.put(index, std::iter::repeat_n([0.0; CHANNELS], frames as usize));
                    } else {
                        let data: &[[f32; CHANNELS]] =
                            std::slice::from_raw_parts(data.cast(), frames as usize);
                        self.put(index, data.iter().copied());
                    }
                }
                capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }

    /// Coloca un paquete en su sitio: rellena los huecos y descarta solapes.
    fn put(&mut self, index: i64, data: impl Iterator<Item = [f32; CHANNELS]>) {
        let end = self.start + self.pending.len() as i64;
        let gap = index - end;
        if gap.abs() <= JITTER && !self.pending.is_empty() {
            self.pending.extend(data);
        } else if gap >= 0 {
            // Nunca más de 2 s de silencio de golpe: sería un salto de reloj.
            if self.pending.is_empty() || gap > 2 * i64::from(AUDIO_RATE) {
                self.pending.clear();
                self.start = index;
            } else {
                self.pending.extend(std::iter::repeat_n([0.0; CHANNELS], gap as usize));
            }
            self.pending.extend(data);
        } else {
            self.pending.extend(data.skip(-gap as usize));
        }
    }

    /// Suma a `out` lo que suena desde el índice `from`.
    fn mix(&mut self, from: i64, out: &mut [[f32; CHANNELS]]) {
        while self.start < from && self.pending.pop_front().is_some() {
            self.start += 1;
        }
        if self.pending.is_empty() {
            return;
        }
        let skip = (self.start - from).max(0) as usize;
        for slot in out.iter_mut().skip(skip) {
            let Some(s) = self.pending.pop_front() else { break };
            self.start += 1;
            for (o, v) in slot.iter_mut().zip(s) {
                *o += v * self.volume;
            }
        }
    }
}

fn samples(time: i64) -> i64 {
    time * i64::from(AUDIO_RATE) / SECOND
}

fn time_of(sample: i64) -> i64 {
    sample * SECOND / i64::from(AUDIO_RATE)
}

/// Codificador AAC de Windows.
struct Aac {
    transform: IMFTransform,
    packet: Vec<u8>,
}

/// Adelanto con el que se colocan los paquetes para compensar el arranque del
/// códec. El codificador mete 1024 muestras delante de la señal; casi todos los
/// reproductores las hacen sonar, pero el de Windows las descarta y adelanta el
/// resto. Con la mitad, en ambos queda a 11 ms de su sitio, que no se aprecia.
const PRIMING: i64 = 512;

impl Aac {
    fn new(kbps: u32) -> Result<Self> {
        const ENCODER: GUID = GUID::from_u128(0x93af0c51_2275_45d2_a35b_f2ba21caed00);
        // SAFETY: configuración estándar de un codificador síncrono.
        unsafe {
            let transform: IMFTransform = CoCreateInstance(&ENCODER, None, CLSCTX_INPROC_SERVER)?;
            let kind = |subtype: &GUID, bytes: u32| -> windows::core::Result<IMFMediaType> {
                let t = MFCreateMediaType()?;
                t.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
                t.SetGUID(&MF_MT_SUBTYPE, subtype)?;
                t.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
                t.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, AUDIO_RATE)?;
                t.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, CHANNELS as u32)?;
                t.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, bytes)?;
                Ok(t)
            };
            let input = kind(&MFAudioFormat_PCM, AUDIO_RATE * 4)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            transform.SetInputType(0, &input, 0)?;
            transform.SetOutputType(0, &kind(&MFAudioFormat_AAC, kbps * 125)?, 0)?;
            transform.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            Ok(Self { transform, packet: Vec::new() })
        }
    }

    /// Codifica un bloque de 1024 muestras y entrega lo que salga.
    fn encode(
        &mut self,
        block: &[[f32; CHANNELS]],
        time: i64,
        mut sink: impl FnMut(&[u8]),
    ) -> Result<()> {
        let bytes = size_of::<[i16; CHANNELS]>() * block.len();
        // SAFETY: el búfer se pide con el tamaño exacto que se escribe.
        unsafe {
            let buffer = MFCreateMemoryBuffer(bytes as u32)?;
            let mut data = std::ptr::null_mut();
            buffer.Lock(&mut data, None, None)?;
            let out = std::slice::from_raw_parts_mut(data, bytes);
            for (o, s) in out.as_chunks_mut::<2>().0.iter_mut().zip(block.as_flattened()) {
                o.copy_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
            }
            buffer.Unlock()?;
            buffer.SetCurrentLength(bytes as u32)?;
            let sample = MFCreateSample()?;
            sample.AddBuffer(&buffer)?;
            sample.SetSampleTime(time)?;
            sample.SetSampleDuration(time_of(block.len() as i64))?;
            self.transform.ProcessInput(0, &sample, 0)?;

            loop {
                let info = self.transform.GetOutputStreamInfo(0)?;
                let sample = MFCreateSample()?;
                sample.AddBuffer(&MFCreateMemoryBuffer(info.cbSize.max(2048))?)?;
                let mut slot = [MFT_OUTPUT_DATA_BUFFER::default()];
                slot[0].pSample = ManuallyDrop::new(Some(sample));
                let mut status = 0;
                let result = self.transform.ProcessOutput(0, &mut slot, &mut status);
                let sample = ManuallyDrop::take(&mut slot[0].pSample);
                drop(ManuallyDrop::take(&mut slot[0].pEvents));
                match result {
                    Ok(()) => {}
                    Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
                    Err(e) => return Err(e.into()),
                }
                let buffer = sample.context("AAC sin salida")?.ConvertToContiguousBuffer()?;
                let (mut data, mut len) = (std::ptr::null_mut(), 0);
                buffer.Lock(&mut data, None, Some(&mut len))?;
                self.packet.clear();
                self.packet.extend_from_slice(std::slice::from_raw_parts(data, len as usize));
                buffer.Unlock()?;
                if !self.packet.is_empty() {
                    sink(&self.packet);
                }
            }
        }
    }
}

/// Una pista del archivo: una o más fuentes mezcladas.
struct Track {
    number: u8,
    sources: Vec<Source>,
    encoder: Aac,
    /// Siguiente muestra que falta por mezclar.
    next: Option<i64>,
    /// Muestra con la que empieza el próximo paquete comprimido.
    packet: i64,
    block: Vec<[f32; CHANNELS]>,
    meter: bool,
    loudness: Loudness,
}

impl Track {
    fn step(&mut self, shared: &Shared, horizon: i64) -> Result<()> {
        for source in &mut self.sources {
            source.poll(shared);
        }
        let frame = i64::from(AUDIO_FRAME);
        let next = self.next.get_or_insert_with(|| {
            // Alineado a bloques desde el origen de la línea de tiempo.
            let first = horizon.max(0) / frame * frame;
            self.packet = first - PRIMING;
            first
        });
        while *next + frame <= horizon {
            self.block.clear();
            self.block.resize(AUDIO_FRAME as usize, [0.0; CHANNELS]);
            for source in &mut self.sources {
                source.mix(*next, &mut self.block);
            }
            if self.meter
                && let Some((at, level)) = self.loudness.add(*next, &self.block)
            {
                shared.push_level(time_of(at), level);
            }
            let (number, packet) = (self.number, &mut self.packet);
            self.encoder.encode(&self.block, time_of(*next), |data| {
                shared.push(number, time_of(*packet), data);
                *packet += frame;
            })?;
            *next += frame;
        }
        Ok(())
    }
}

/// Volumen percibido por cuartos de segundo, de 0 a 255.
#[derive(Default)]
struct Loudness {
    energy: f64,
    count: u32,
}

impl Loudness {
    fn add(&mut self, at: i64, block: &[[f32; CHANNELS]]) -> Option<(i64, u8)> {
        self.energy += block.as_flattened().iter().map(|s| f64::from(s * s)).sum::<f64>();
        self.count += block.len() as u32;
        if self.count < AUDIO_RATE / eklypse_mp4::Tags::WAVE_RATE {
            return None;
        }
        let rms = (self.energy / f64::from(self.count) / CHANNELS as f64).sqrt();
        let start = at + block.len() as i64 - i64::from(self.count);
        *self = Self::default();
        // De −48 dB (casi silencio) a −8 dB (una explosión).
        let level = ((20.0 * rms.max(1e-6).log10() + 48.0) / 40.0).clamp(0.0, 1.0);
        Some((start.max(0), (level * 255.0) as u8))
    }
}

/// Pistas que tendrá el archivo: nombre y caudal.
pub fn layout(audio: &Audio) -> Vec<(String, u32)> {
    let game = audio.game != GameAudio::Off;
    let names: &[&str] = match (game, audio.mic) {
        (false, false) => &[],
        (true, true) if audio.separate => &["Juego", "Micrófono"],
        (true, true) => &["Juego y micrófono"],
        (true, false) => &["Juego"],
        (false, true) => &["Micrófono"],
    };
    names.iter().map(|n| ((*n).to_owned(), audio.kbps)).collect()
}

/// Hilo de audio; se detiene al soltarlo.
pub struct Listener {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub fn start(audio: &Audio, pid: u32, shared: Arc<Shared>) -> Option<Self> {
        let tracks = layout(audio).len();
        if tracks == 0 {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let (audio, flag) = (audio.clone(), stop.clone());
        let thread = thread::Builder::new()
            .name("audio".into())
            .stack_size(256 * 1024)
            .spawn(move || {
                if let Err(e) = listen(&audio, pid, &shared, &flag) {
                    log::error!("el audio se ha detenido: {e:#}");
                }
            })
            .ok()?;
        Some(Self { stop, thread: Some(thread) })
    }
}

impl Listener {
    /// Avisa de que la captura se ha pausado o reanudado.
    pub fn wake(&self) {
        if let Some(thread) = &self.thread {
            thread.thread().unpark();
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn listen(audio: &Audio, pid: u32, shared: &Shared, stop: &AtomicBool) -> Result<()> {
    let _runtime = Runtime::start()?;
    let game = match audio.game {
        GameAudio::Off => None,
        GameAudio::Game if pid != 0 => Some(Input::Process(pid)),
        _ => Some(Input::System),
    };
    let game = game.map(|input| Source::new(input, audio.game_volume));
    let mic = audio
        .mic
        .then(|| Source::new(Input::Microphone(audio.mic_device.clone()), audio.mic_volume));
    let groups: Vec<Vec<Source>> = if audio.separate {
        game.into_iter().chain(mic).map(|s| vec![s]).collect()
    } else {
        vec![game.into_iter().chain(mic).collect()]
    };
    let mut tracks = Vec::new();
    for (i, sources) in groups.into_iter().filter(|g| !g.is_empty()).enumerate() {
        tracks.push(Track {
            number: i as u8 + 1,
            sources,
            encoder: Aac::new(audio.kbps)?,
            next: None,
            packet: 0,
            block: Vec::new(),
            // La corona enseña el sonido del juego, no la voz.
            meter: i == 0,
            loudness: Loudness::default(),
        });
    }
    // Prioridad de audio: con el juego a tope, un retraso de 15 ms es un corte.
    let mut task = 0;
    // SAFETY: afecta solo a este hilo y termina con él.
    let urgent = unsafe { AvSetMmThreadCharacteristicsW(w!("Audio"), &mut task) };
    if let Err(e) = urgent {
        log::debug!("sin prioridad de audio: {e}");
    }
    let sleeper = Sleeper::new();
    let (mut quiet, mut next_mix) = (0, 0);
    while !stop.load(Ordering::Relaxed) {
        let mut hurry = false;
        for source in tracks.iter_mut().flat_map(|t| &mut t.sources) {
            if matches!(source.input, Input::Process(_)) {
                source.poll(shared);
                hurry = true;
            }
        }
        if now() >= next_mix {
            next_mix = now() + TICK.as_micros() as i64 * 10;
            quiet = if shared.timeline.is_paused() { quiet + 1 } else { 0 };
            let horizon = samples((shared.timeline.current() - SETTLE).max(0));
            for track in &mut tracks {
                track.step(shared, horizon)?;
            }
        }
        // Al pausar se recoge lo que quedaba en camino y luego se duerme del
        // todo, sin mantener despierto el motor de audio de Windows.
        if quiet > 2 {
            for source in tracks.iter_mut().flat_map(|t| &mut t.sources) {
                source.stop();
            }
            while shared.timeline.is_paused() && !stop.load(Ordering::Relaxed) {
                thread::park();
            }
            quiet = 0;
        } else if hurry {
            sleeper.until(now() + PROCESS_TICK);
        } else {
            thread::park_timeout(TICK);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> Source {
        Source::new(Input::System, 1.0)
    }

    fn mixed(s: &mut Source, from: i64, n: usize) -> Vec<f32> {
        let mut out = vec![[0.0; CHANNELS]; n];
        s.mix(from, &mut out);
        out.iter().map(|f| f[0]).collect()
    }

    #[test]
    fn los_huecos_se_rellenan_con_silencio() {
        let mut s = source();
        s.put(100, std::iter::repeat_n([0.5; 2], 10));
        s.put(100 + 10 + 3000, std::iter::repeat_n([0.25; 2], 10));
        let out = mixed(&mut s, 90, 3040);
        assert_eq!(out[..10], [0.0; 10]);
        assert_eq!(out[10..20], [0.5; 10]);
        assert_eq!(out[20..3020], [0.0; 3000]);
        assert_eq!(out[3020..3030], [0.25; 10]);
        assert_eq!(out[3030..], [0.0; 10]);
    }

    #[test]
    fn el_temblor_de_reloj_no_corta_el_sonido() {
        let mut s = source();
        for (i, jitter) in [0i64, 30, -40, 120, -5].into_iter().enumerate() {
            s.put(i as i64 * 480 + jitter, std::iter::repeat_n([1.0; 2], 480));
        }
        assert_eq!(mixed(&mut s, 0, 2400), vec![1.0; 2400]);
    }

    #[test]
    fn las_fuentes_se_suman_con_su_volumen() {
        let (mut a, mut b) = (source(), source());
        b.volume = 0.5;
        a.put(0, std::iter::repeat_n([0.2; 2], 8));
        b.put(4, std::iter::repeat_n([0.4; 2], 4));
        let mut out = vec![[0.0; CHANNELS]; 8];
        a.mix(0, &mut out);
        b.mix(0, &mut out);
        assert!((out[0][0] - 0.2).abs() < 1e-6);
        assert!((out[6][1] - 0.4).abs() < 1e-6);
    }

    #[test]
    fn el_medidor_distingue_silencio_y_ruido() {
        let quarter = (AUDIO_RATE / 4) as usize;
        let level = |v: f32| Loudness::default().add(0, &vec![[v; 2]; quarter]).unwrap().1;
        assert_eq!(level(0.0), 0);
        assert!(level(0.05) > 60 && level(0.05) < 180);
        assert_eq!(level(0.9), 255);
    }

    #[test]
    fn el_codificador_aac_funciona() {
        let _runtime = Runtime::start().unwrap();
        let mut aac = Aac::new(160).unwrap();
        let (mut packets, mut bytes) = (0, 0);
        for i in 0..100i64 {
            let block: Vec<_> =
                (0..1024).map(|n| [((i * 1024 + n) as f32 * 0.05).sin() * 0.5; CHANNELS]).collect();
            aac.encode(&block, time_of(i * 1024), |d| {
                packets += 1;
                bytes += d.len();
            })
            .unwrap();
        }
        assert!((95..=100).contains(&packets), "{packets}");
        // 160 kbps son unos 427 bytes por bloque.
        assert!((200..600).contains(&(bytes / packets)), "{}", bytes / packets);
    }

    /// Instante en que Windows reproduce un chasquido situado en la muestra
    /// `click`, dentro de un MP4 cuya pista empieza en `start` o con `delay`.
    fn heard(click: usize, start: u64, delay: u64) -> f64 {
        use eklypse_mp4::{Kind, Sample, Tags, Track, codec};
        let mut aac = Aac::new(192).unwrap();
        let mut packets = Vec::new();
        for i in 0..40usize {
            let mut block = vec![[0.0; CHANNELS]; 1024];
            if i == click / 1024 {
                block[click % 1024] = [0.9; CHANNELS];
            }
            aac.encode(&block, time_of(i as i64 * 1024), |d| packets.push(d.to_vec())).unwrap();
        }
        let track = Track {
            kind: Kind::Audio,
            name: String::new(),
            timescale: AUDIO_RATE,
            size: (0, 0),
            entry: codec::mp4a(AUDIO_RATE, 2, 192_000, &[0x11, 0x90]),
            samples: packets
                .iter()
                .map(|p| Sample { size: p.len() as u32, duration: 1024, shift: 0, sync: true })
                .collect(),
            start,
            delay,
            length: None,
        };
        let name = format!("ek-clic-{}-{click}-{start}-{delay}.mp4", std::process::id());
        let path = std::env::temp_dir().join(name);
        let mut file = std::fs::File::create(&path).unwrap();
        eklypse_mp4::write(&mut file, &[track], &Tags::default(), |out, _, i| {
            std::io::Write::write_all(out, &packets[i])
        })
        .unwrap();
        drop(file);
        let mut peak = (0.0f32, 0.0f64);
        // SAFETY: lectura estándar con Media Foundation.
        unsafe {
            let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_path()), None).unwrap();
            let kind = MFCreateMediaType().unwrap();
            kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio).unwrap();
            kind.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float).unwrap();
            let stream = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
            reader.SetCurrentMediaType(stream, None, &kind).unwrap();
            loop {
                let (mut flags, mut time, mut sample) = (0, 0, None);
                reader
                    .ReadSample(
                        stream,
                        0,
                        None,
                        Some(&mut flags),
                        Some(&mut time),
                        Some(&mut sample),
                    )
                    .unwrap();
                if let Some(sample) = sample {
                    let buffer = sample.ConvertToContiguousBuffer().unwrap();
                    let (mut data, mut len) = (std::ptr::null_mut(), 0);
                    buffer.Lock(&mut data, None, Some(&mut len)).unwrap();
                    let data =
                        std::slice::from_raw_parts(data.cast::<[f32; 2]>(), len as usize / 8);
                    for (i, s) in data.iter().enumerate() {
                        if s[0].abs() > peak.0 {
                            peak = (s[0].abs(), time as f64 * 0.0048 + i as f64);
                        }
                    }
                    buffer.Unlock().unwrap();
                }
                if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                    break;
                }
            }
        }
        let _ = std::fs::remove_file(path);
        peak.1
    }

    #[test]
    fn windows_reproduce_el_sonido_en_su_sitio() {
        let _runtime = Runtime::start().unwrap();
        for delay in [0, 700, 5000] {
            let at = heard(12_000, 0, delay);
            assert!((at - 12_000.0 - delay as f64).abs() < 30.0, "retardo {delay}: {at}");
        }
        // Windows 10 no hace caso a un inicio oculto y las versiones recientes sí.
        // Como el mismo clip sonaría distinto en cada una, Eklypse no los usa.
        let at = heard(12_000, 3000, 0);
        let (ignored, honored) = (at - 15_000.0, at - 9000.0);
        assert!(ignored.abs() < 30.0 || honored.abs() < 30.0, "{at}");
    }
}
