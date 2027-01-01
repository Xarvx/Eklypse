//! Lo poco que la ventana le pide al sistema.

use std::path::Path;

use eklypse_core::Rgb;

#[cfg(windows)]
pub use windows_impl::*;

#[cfg(windows)]
mod windows_impl {
    use std::io;
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    use windows::Win32::Foundation::{GlobalFree, HANDLE, HWND};
    use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::Win32::System::Ole::CF_HDROP;
    use windows::Win32::UI::Shell::{
        DROPFILES, FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SHFILEOPSTRUCTW, SHFileOperationW, ShellExecuteW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SW_SHOWNORMAL, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SystemParametersInfoW,
    };
    use windows::core::{BOOL, HSTRING, PCWSTR};

    use super::{Path, Rgb};

    /// Color de énfasis elegido en Windows.
    pub fn accent() -> Option<Rgb> {
        let (mut argb, mut opaque) = (0u32, BOOL::default());
        // SAFETY: escribe en dos variables locales.
        unsafe { DwmGetColorizationColor(&mut argb, &mut opaque) }.ok()?;
        Some(Rgb((argb >> 16) as u8, (argb >> 8) as u8, argb as u8))
    }

    pub fn animations() -> bool {
        let mut on = BOOL::from(true);
        // SAFETY: escribe un BOOL local.
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                Some((&raw mut on).cast()),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        on.as_bool()
    }

    /// Abre con el programa que tenga asociado.
    pub fn open(what: &Path) {
        // SAFETY: las cadenas viven durante la llamada.
        unsafe {
            ShellExecuteW(
                None,
                PCWSTR::null(),
                &HSTRING::from(what),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            );
        }
    }

    /// Enseña un archivo, ya seleccionado, en el Explorador.
    pub fn reveal(file: &Path) {
        let spawned =
            Command::new("explorer.exe").raw_arg(format!("/select,\"{}\"", file.display())).spawn();
        if let Err(e) = spawned {
            log::warn!("no se pudo abrir el Explorador: {e}");
        }
    }

    /// Manda a la papelera, de donde se puede recuperar.
    pub fn trash(file: &Path) -> io::Result<()> {
        // La lista de nombres termina en dos ceros.
        let from: Vec<u16> = HSTRING::from(file).iter().copied().chain([0, 0]).collect();
        let mut job = SHFILEOPSTRUCTW {
            wFunc: FO_DELETE,
            pFrom: PCWSTR(from.as_ptr()),
            fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
            ..Default::default()
        };
        // SAFETY: la estructura y la lista viven durante la llamada.
        let code = unsafe { SHFileOperationW(&mut job) };
        if code == 0 && !job.fAnyOperationsAborted.as_bool() {
            Ok(())
        } else {
            Err(io::Error::other(format!("la papelera ha respondido {code}")))
        }
    }

    /// Pone archivos en el portapapeles, listos para pegarlos en un chat.
    pub fn copy(files: &[&Path]) -> windows::core::Result<()> {
        // Cada nombre acaba en un cero, y la lista en otro.
        let ended = |f: &&Path| HSTRING::from(*f).iter().copied().chain([0]).collect::<Vec<_>>();
        let name: Vec<u16> = files.iter().flat_map(ended).chain([0]).collect();
        let head = size_of::<DROPFILES>();
        // SAFETY: se reserva justo lo que se escribe; si el portapapeles acepta
        // la memoria pasa a ser suya, y si no, se libera.
        unsafe {
            let memory = GlobalAlloc(GMEM_MOVEABLE, head + name.len() * 2)?;
            let place = GlobalLock(memory).cast::<u8>();
            let drop = DROPFILES { pFiles: head as u32, fWide: true.into(), ..Default::default() };
            place.cast::<DROPFILES>().write_unaligned(drop);
            std::ptr::copy_nonoverlapping(
                name.as_ptr().cast::<u8>(),
                place.add(head),
                name.len() * 2,
            );
            let _ = GlobalUnlock(memory);
            let put = OpenClipboard(None::<HWND>).and_then(|()| {
                let put = EmptyClipboard()
                    .and_then(|()| SetClipboardData(u32::from(CF_HDROP.0), Some(HANDLE(memory.0))));
                let _ = CloseClipboard();
                put
            });
            if put.is_err() {
                let _ = GlobalFree(Some(memory));
            }
            put.map(|_| ())
        }
    }
}

#[cfg(not(windows))]
mod other {
    use std::io;
    use std::process::Command;

    use super::{Path, Rgb};

    pub fn accent() -> Option<Rgb> {
        None
    }

    pub fn animations() -> bool {
        true
    }

    pub fn open(what: &Path) {
        let _ = Command::new("xdg-open").arg(what).spawn();
    }

    pub fn reveal(file: &Path) {
        open(file.parent().unwrap_or(file));
    }

    pub fn trash(file: &Path) -> io::Result<()> {
        let status = Command::new("gio").arg("trash").arg(file).status()?;
        if status.success() { Ok(()) } else { Err(io::Error::other("gio trash")) }
    }

    pub fn copy(_: &[&Path]) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

#[cfg(not(windows))]
pub use other::*;
