//! El aspecto del escritorio, para cuando se graba entero.

use std::path::PathBuf;

use windows::Win32::UI::WindowsAndMessaging::{
    SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
};

/// La imagen que hace de fondo de pantalla. `None` si es un color liso.
pub fn wallpaper() -> Option<PathBuf> {
    let mut path = [0u16; 260];
    // SAFETY: el búfer mide lo que se dice y Windows lo termina en cero.
    unsafe {
        let into = Some(path.as_mut_ptr().cast());
        let none = SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0);
        SystemParametersInfoW(SPI_GETDESKWALLPAPER, path.len() as u32, into, none).ok()?;
    }
    let end = path.iter().position(|unit| *unit == 0).unwrap_or(path.len());
    let path = PathBuf::from(String::from_utf16_lossy(&path[..end]));
    path.is_file().then_some(path)
}
