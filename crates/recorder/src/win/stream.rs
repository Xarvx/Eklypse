//! Abrir y leer los flujos de sonido de Windows (WASAPI).

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Weak};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use windows::Win32::Foundation::{E_ACCESSDENIED, PROPERTYKEY};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{GUID, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, implement, w};

use super::{Runtime, now};
use crate::SECOND;
use crate::mix::{CHANNELS, Stereo};
use crate::save::AUDIO_RATE;

pub fn samples(time: i64) -> i64 {
    time * i64::from(AUDIO_RATE) / SECOND
}

pub fn time_of(sample: i64) -> i64 {
    sample * SECOND / i64::from(AUDIO_RATE)
}

/// Qué escuchar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// Un proceso y todo lo que cuelga de él, también lo que abra más tarde.
    Process(u32),
    /// Todo lo que suena en el equipo.
    System,
    /// Por identificador; vacío es el predeterminado.
    Microphone(String),
}

/// Un flujo en marcha. Windows lo entrega ya en estéreo y a 48 kHz.
pub struct Stream {
    client: IAudioClient,
    capture: IAudioCaptureClient,
    running: bool,
}

// SAFETY: se abre en un hilo y se lee en otro, ambos en el apartamento multihilo
// de COM, donde los objetos se comparten sin intermediarios.
unsafe impl Send for Stream {}

impl Stream {
    pub fn open(input: &Input) -> Result<Self> {
        let client = match input {
            Input::Process(pid) => open_process(*pid)?,
            Input::Microphone(id) if !id.is_empty() => open_microphone(id)?,
            _ => open_default(input)?,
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
        if !matches!(input, Input::Microphone(_)) {
            flags |= AUDCLNT_STREAMFLAGS_LOOPBACK;
        }
        // SAFETY: `format` vive durante la llamada.
        unsafe {
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, SECOND / 2, 0, &format, None)?;
            let capture = client.GetService()?;
            client.Start()?;
            Ok(Self { client, capture, running: true })
        }
    }

    /// Deja de escuchar sin soltar el dispositivo. El sonido de un proceso es mejor
    /// cerrarlo: al reanudarlo llega tarde.
    pub fn stop(&mut self) -> windows::core::Result<()> {
        // Parar dos veces seguidas el sonido de un proceso lo deja mudo para
        // siempre, y Windows no da ningún error.
        if std::mem::replace(&mut self.running, false) {
            // SAFETY: llamada sin punteros.
            unsafe { self.client.Stop()? };
        }
        Ok(())
    }

    /// Sigue escuchando desde ahora.
    pub fn resume(&mut self) -> windows::core::Result<()> {
        if !std::mem::replace(&mut self.running, true) {
            // SAFETY: ídem.
            unsafe { self.client.Start()? };
        }
        Ok(())
    }

    /// Entrega todo lo que haya, con el instante real en que sonó.
    pub fn read(&self, mut sink: impl FnMut(i64, &[Stereo])) -> windows::core::Result<()> {
        static QUIET: [Stereo; 1024] = [[0.0; CHANNELS]; 1024];
        // SAFETY: WASAPI garantiza `frames` muestras en `data` hasta soltarlas.
        unsafe {
            while self.capture.GetNextPacketSize()? > 0 {
                let (mut data, mut frames, mut flags, mut at) = (std::ptr::null_mut(), 0, 0, 0);
                self.capture.GetBuffer(&mut data, &mut frames, &mut flags, None, Some(&mut at))?;
                let bad_time = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
                let at = if bad_time || at == 0 { now() } else { at as i64 };
                if flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 || data.is_null() {
                    let mut done = 0;
                    while done < frames as usize {
                        let count = (frames as usize - done).min(QUIET.len());
                        sink(at + time_of(done as i64), &QUIET[..count]);
                        done += count;
                    }
                } else {
                    sink(at, std::slice::from_raw_parts(data.cast(), frames as usize));
                }
                self.capture.ReleaseBuffer(frames)?;
            }
        }
        Ok(())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

/// ¿Es que Windows tiene cerrado el micrófono en sus ajustes de privacidad?
pub fn denied(error: &anyhow::Error) -> bool {
    error.downcast_ref::<windows::core::Error>().is_some_and(|e| e.code() == E_ACCESSDENIED)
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
    // SAFETY: `params` y `variant` viven hasta que la operación termina.
    unsafe { activate(VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, Some(&variant)) }
}

/// Pide un flujo por su nombre y espera a que Windows lo dé.
///
/// # Safety
/// Lo que señale `about` tiene que seguir vivo durante la llamada.
unsafe fn activate(name: PCWSTR, about: Option<&PROPVARIANT>) -> Result<IAudioClient> {
    let (done, wait) = channel();
    let handler: IActivateAudioInterfaceCompletionHandler = Activated(done).into();
    // SAFETY: los punteros viven hasta que la operación termina, y se espera a ella.
    unsafe {
        let about = about.map(std::ptr::from_ref);
        let operation = ActivateAudioInterfaceAsync(name, &IAudioClient::IID, about, &handler)?;
        wait.recv_timeout(Duration::from_secs(3)).context("Windows no contesta")?;
        let (mut result, mut interface) = (windows::core::HRESULT(0), None::<IUnknown>);
        operation.GetActivateResult(&mut result, &mut interface)?;
        result.ok()?;
        Ok(interface.context("sin cliente de audio")?.cast()?)
    }
}

/// El dispositivo predeterminado, sea cual sea en cada momento: si se enchufan
/// unos cascos a mitad de partida, el flujo se pasa a ellos solo.
fn open_default(input: &Input) -> Result<IAudioClient> {
    // Las clases de dispositivo de Windows para micrófonos y altavoces.
    let name = match input {
        Input::Microphone(_) => w!("{2EEF81BE-33FA-4800-9670-1CD474972C3F}"),
        _ => w!("{E6327CAD-DCEC-4949-AE8A-991E976A79D2}"),
    };
    // SAFETY: el nombre es una constante y no hay más datos.
    unsafe { activate(name, None) }
}

/// Un micrófono concreto o, si está desenchufado, el predeterminado.
fn open_microphone(id: &str) -> Result<IAudioClient> {
    let id = HSTRING::from(id);
    // SAFETY: llamadas COM con cadenas que viven durante la llamada.
    let chosen = unsafe {
        let all: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        all.GetDevice(&id)
            .and_then(|d| if d.GetState()? == DEVICE_STATE_ACTIVE { Ok(Some(d)) } else { Ok(None) })
    };
    match chosen {
        // SAFETY: ídem.
        Ok(Some(device)) => Ok(unsafe { device.Activate(CLSCTX_ALL, None)? }),
        _ => open_default(&Input::Microphone(String::new())),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
    /// El de unos auriculares Bluetooth. Mientras se usa, suenan peor.
    pub wireless: bool,
}

/// Micrófonos conectados; el predeterminado, el primero. Como `programs`, desde
/// un hilo que no sea el de una ventana.
pub fn microphones() -> Vec<Device> {
    list_microphones().unwrap_or_else(|e| {
        log::warn!("no se pudieron listar los micrófonos: {e:#}");
        Vec::new()
    })
}

fn list_microphones() -> Result<Vec<Device>> {
    const ABOUT: GUID = GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0);
    const FRIENDLY_NAME: PROPERTYKEY = PROPERTYKEY { fmtid: ABOUT, pid: 14 };
    const ENUMERATOR: PROPERTYKEY = PROPERTYKEY { fmtid: ABOUT, pid: 24 };
    let _runtime = Runtime::start()?;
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
            let about = device.OpenPropertyStore(STGM_READ)?;
            let read = |key| {
                let text = about.GetValue(key).and_then(|v| PropVariantToStringAlloc(&v));
                text.map(|s| take_string(s)).unwrap_or_default()
            };
            let wireless = read(&ENUMERATOR).starts_with("BTH");
            out.push(Device { id, name: read(&FRIENDLY_NAME), wireless });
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

/// Un micrófono abierto solo para ver si capta algo. No guarda nada, y se cierra
/// al soltarlo o al medio minuto, por si la ventana se queda olvidada.
pub struct Ear(Arc<Heard>);

#[derive(Default)]
struct Heard {
    /// Los bits de un `f32` sin signo, que ordenan igual que el número.
    peak: AtomicU32,
    closed: AtomicBool,
}

impl Ear {
    pub fn open(device: &str) -> Self {
        let heard = Arc::new(Heard::default());
        let (input, link) = (Input::Microphone(device.to_owned()), Arc::downgrade(&heard));
        thread::spawn(move || {
            if let Err(e) = Self::listen(&input, &link) {
                log::warn!("no se puede probar el micrófono: {e:#}");
            }
            if let Some(heard) = link.upgrade() {
                heard.closed.store(true, Ordering::Relaxed);
            }
        });
        Self(heard)
    }

    fn listen(input: &Input, link: &Weak<Heard>) -> Result<()> {
        let _runtime = Runtime::start()?;
        let stream = Stream::open(input)?;
        let end = Instant::now() + Duration::from_secs(30);
        while Instant::now() < end {
            let Some(heard) = link.upgrade() else { break };
            stream.read(|_, data| {
                let peak = data.as_flattened().iter().fold(0.0f32, |p, s| p.max(s.abs()));
                heard.peak.fetch_max(peak.to_bits(), Ordering::Relaxed);
            })?;
            drop(heard);
            thread::sleep(Duration::from_millis(30));
        }
        Ok(())
    }

    /// Lo más fuerte que ha sonado desde la última vez, de 0 a 1. `None` si ya no
    /// se escucha.
    pub fn peak(&self) -> Option<f32> {
        let peak = f32::from_bits(self.0.peak.swap(0, Ordering::Relaxed));
        (!self.0.closed.load(Ordering::Relaxed)).then_some(peak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ¿Entrega algo, aunque sea silencio?
    fn alive(stream: &Stream) -> bool {
        (0..100).any(|_| {
            thread::sleep(Duration::from_millis(10));
            let mut frames = 0;
            stream.read(|_, sound| frames += sound.len()).unwrap();
            frames > 0
        })
    }

    #[test]
    fn una_pausa_no_deja_mudo_un_proceso() {
        let _runtime = Runtime::start().unwrap();
        let me = Input::Process(std::process::id());
        // En un equipo sin sonido, como los de GitHub, no hay nada que probar.
        let Some(mut stream) = Stream::open(&me).ok().filter(alive) else { return };
        for _ in 0..2 {
            stream.stop().unwrap();
            stream.stop().unwrap();
            stream.resume().unwrap();
            assert!(alive(&stream));
        }
    }
}
