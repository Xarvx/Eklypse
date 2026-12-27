//! Lo que se puede saber del programa en primer plano sin tocarlo.

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GA_ROOT, GetAncestor, GetClientRect, GetForegroundWindow, GetWindowTextW,
    GetWindowThreadProcessId,
};
use windows::core::{PCWSTR, PWSTR, w};

use super::{stores, wide};
use crate::Sighting;

/// Datos de la ventana en primer plano. `skip` permite ahorrarse el resto de la
/// consulta si el ejecutable ya se conoce.
pub fn foreground(skip: impl FnOnce(&Path) -> bool) -> Option<Sighting> {
    // SAFETY: consulta sin parámetros.
    sighting(unsafe { GetForegroundWindow() }.0 as u64, skip)
}

/// Datos de una ventana concreta.
pub fn sighting(window: u64, skip: impl FnOnce(&Path) -> bool) -> Option<Sighting> {
    // SAFETY: todas estas consultas admiten identificadores ya inválidos.
    unsafe {
        let window = GetAncestor(HWND(window as usize as *mut _), GA_ROOT);
        if window.is_invalid() {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let exe = executable(pid)?;
        if skip(&exe) {
            return None;
        }
        let mut text = [0u16; 256];
        let len = GetWindowTextW(window, &mut text).max(0) as usize;
        let mut area = RECT::default();
        let _ = GetClientRect(window, &mut area);
        Some(Sighting {
            window: window.0 as u64,
            pid,
            title: String::from_utf16_lossy(&text[..len]),
            size: (area.right.max(0) as u32, area.bottom.max(0) as u32),
            product: product(&exe),
            listed: stores::listed(&exe),
            exe,
        })
    }
}

/// Ruta del ejecutable. Pide el permiso mínimo que existe, el mismo que usa el
/// administrador de tareas: ningún antitrampas lo considera sospechoso.
fn executable(pid: u32) -> Option<PathBuf> {
    // SAFETY: el búfer y su longitud coinciden; el handle se cierra siempre.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1024];
        let mut len = path.len() as u32;
        let found = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(path.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        found.ok()?;
        Some(OsString::from_wide(&path[..len as usize]).into())
    }
}

/// Nombre con el que se conoce un programa: el del producto o, en los de Windows,
/// que lo tienen todos igual, su descripción.
pub fn known_as(exe: &Path) -> Option<String> {
    let product = product(exe).filter(|name| !name.contains("Windows"));
    product.or_else(|| resource(exe, "FileDescription"))
}

/// Nombre del producto en los recursos del ejecutable.
fn product(exe: &Path) -> Option<String> {
    resource(exe, "ProductName")
}

fn resource(exe: &Path, key: &str) -> Option<String> {
    let path = wide(exe);
    // SAFETY: el bloque vive hasta que se han copiado los textos.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(path.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut block = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(path.as_ptr()), None, size, block.as_mut_ptr().cast()).ok()?;
        let (mut data, mut len) = (std::ptr::null_mut(), 0);
        let table = w!(r"\VarFileInfo\Translation");
        let found = VerQueryValueW(block.as_ptr().cast(), table, &mut data, &mut len);
        let (language, page) = if found.as_bool() && len >= 4 {
            let pair = data.cast::<[u16; 2]>().read_unaligned();
            (pair[0], pair[1])
        } else {
            (0x0409, 0x04B0)
        };
        let query = wide(format!(r"\StringFileInfo\{language:04x}{page:04x}\{key}"));
        let found =
            VerQueryValueW(block.as_ptr().cast(), PCWSTR(query.as_ptr()), &mut data, &mut len);
        if !found.as_bool() || len == 0 {
            return None;
        }
        let text = std::slice::from_raw_parts(data.cast::<u16>(), len as usize);
        let text = String::from_utf16_lossy(text);
        let text = text.trim_end_matches('\0').trim();
        (!text.is_empty()).then(|| text.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datos_de_un_programa_del_sistema() {
        let exe = executable(std::process::id()).unwrap();
        assert_eq!(exe.extension().unwrap(), "exe");
        let windows = std::env::var("SystemRoot").unwrap();
        let notepad = Path::new(&windows).join(r"System32\notepad.exe");
        let name = product(&notepad).unwrap();
        assert!(name.contains("Windows"), "{name}");
        // El nombre visible sí lo distingue de los demás.
        assert!(!known_as(&notepad).unwrap().contains("Windows"));
        assert_eq!(product(Path::new("no-existe.exe")), None);
    }
}
