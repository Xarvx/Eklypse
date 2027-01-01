//! Implementación para Windows: DXGI/WGC → D3D11 → Media Foundation → WASAPI.

mod aac;
mod apps;
mod audio;
mod call;
mod encoder;
mod gpu;
mod hands;
mod layer;
mod outputs;
mod remix;
mod scout;
mod screen;
mod session;
mod shot;
mod stream;
pub mod text;
mod window;

use std::sync::mpsc::Receiver;

use eklypse_core::Rgb;
use eklypse_core::controls::Scene;
use eklypse_core::profile::Controls;
use eklypse_core::protocol::{Order, Report};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Media::MediaFoundation::{MF_VERSION, MFSTARTUP_LITE, MFShutdown, MFStartup};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

pub use apps::{Program, Sound, programs};
pub use encoder::encoders;
pub use hands::Pads;
pub use remix::{Listener, remix, voices};
pub use shot::shoot;
pub use stream::{Device, Ear, microphones};

/// El teclado, el ratón y el mando, como saldrían en un vídeo de ese tamaño.
pub fn controls(style: &Controls, accent: Rgb, frame: (u32, u32)) -> Scene {
    layer::scene(style, accent, frame, HWND::default())
}

/// COM y Media Foundation para el hilo actual.
pub(crate) struct Runtime;

impl Runtime {
    pub fn start() -> windows::core::Result<Self> {
        // SAFETY: cada inicio se compensa en `drop`, en el mismo hilo.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            MFStartup(MF_VERSION, MFSTARTUP_LITE).inspect_err(|_| CoUninitialize())?;
        }
        Ok(Self)
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        // SAFETY: empareja con `start`.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

/// Handle que se cierra solo.
pub(crate) struct Owned(pub HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: el handle es nuestro y no se usa después.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

// SAFETY: un HANDLE del núcleo se puede usar desde cualquier hilo.
unsafe impl Send for Owned {}
// SAFETY: ídem.
unsafe impl Sync for Owned {}

/// Reloj del sistema en unidades de 100 ns, el mismo que sellan DXGI y WASAPI.
pub(crate) fn now() -> i64 {
    let mut ticks = 0;
    // SAFETY: escribe en una variable local; no puede fallar desde Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut ticks);
    }
    from_ticks(ticks)
}

pub(crate) fn from_ticks(ticks: i64) -> i64 {
    static FREQUENCY: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    let frequency = *FREQUENCY.get_or_init(|| {
        let mut f = 0;
        // SAFETY: igual que en `now`.
        unsafe {
            let _ = QueryPerformanceFrequency(&mut f);
        }
        f.max(1)
    });
    (i128::from(ticks) * i128::from(crate::SECOND) / i128::from(frequency)) as i64
}

/// Atiende órdenes hasta que llega `Stop` o se cierra el canal.
pub fn run(orders: Receiver<Order>, report: impl Fn(Report) + Send + Sync + 'static) {
    // SAFETY: se llama antes de crear ninguna ventana. Sin esto, Windows
    // mentiría sobre el tamaño del juego en pantallas con escala.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    match Runtime::start() {
        Ok(_runtime) => session::serve(&orders, &std::sync::Arc::new(report)),
        Err(e) => {
            log::error!("no se pudo iniciar Media Foundation: {e}");
            report(Report::Failed(eklypse_core::protocol::Problem::NoEncoder));
        }
    }
}
