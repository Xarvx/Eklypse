//! La capa de Windows del proceso central.

pub mod install;
mod overlay;
mod shell;
mod sound;
mod tray;

use std::path::Path;

use eklypse_core::game::fnv1a;
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM,
};
use windows::Win32::Globalization::GetUserDefaultLocaleName;
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    ASFW_ANY, AllowSetForegroundWindow, FindWindowW, PostMessageW,
};
use windows::core::{HSTRING, PCWSTR};

pub use shell::run;

/// Nombre propio de esta instalación: una copia portátil convive con la normal.
fn instance(config: &Path) -> String {
    let path = config.to_string_lossy().to_lowercase();
    format!("Eklypse-{:08x}", fnv1a(path.as_bytes()))
}

/// Guarda mientras viva la señal de que ya hay un Eklypse en marcha.
pub struct Single(HANDLE);

impl Drop for Single {
    fn drop(&mut self) {
        // SAFETY: handle propio, cerrado una sola vez.
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// `None` si ya hay otro; en ese caso se le pide que abra su ventana.
pub fn claim(config: &Path, open: bool) -> Option<Single> {
    let name = instance(config);
    // SAFETY: cadenas válidas durante las llamadas. El mutex se libera solo al
    // terminar el proceso, incluso si se cuelga.
    unsafe {
        let mutex = CreateMutexW(None, false, &HSTRING::from(format!("Local\\{name}"))).ok()?;
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return Some(Single(mutex));
        }
        if open && let Ok(window) = FindWindowW(&HSTRING::from(name), PCWSTR::null()) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = PostMessageW(Some(window), shell::OPEN, WPARAM(0), LPARAM(0));
        }
        let _ = CloseHandle(mutex);
        None
    }
}

/// Idioma de Windows, como `es-ES`.
pub fn locale() -> String {
    let mut name = [0u16; 85];
    // SAFETY: el búfer mide lo que documenta la función.
    let len = unsafe { GetUserDefaultLocaleName(&mut name) }.max(1) as usize;
    String::from_utf16_lossy(&name[..len - 1])
}

/// Eklypse no tiene consola propia; si lo lanzan desde una, escribe en ella.
pub fn console() {
    // SAFETY: sin parámetros en memoria; falla sin más si no hay consola.
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}
