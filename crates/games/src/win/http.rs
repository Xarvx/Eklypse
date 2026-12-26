//! Descargas con WinHTTP, el cliente que ya trae Windows: usa sus certificados y
//! su proxy, y evita cargar con una pila TLS propia para bajar una imagen.

use std::ffi::c_void;

use windows::Win32::Networking::WinHttp::*;
use windows::core::{PCWSTR, w};

use super::wide;

struct Handle(*mut c_void);

impl Handle {
    fn new(raw: *mut c_void) -> Option<Self> {
        (!raw.is_null()).then_some(Self(raw))
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: handle propio, cerrado una sola vez.
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

/// Contenido de `https://host/path`, si responde 200 y no pasa de `limit`.
pub fn get(host: &str, path: &str, limit: usize) -> Option<Vec<u8>> {
    let (host, path) = (wide(host), wide(path));
    // SAFETY: las cadenas terminan en cero y viven toda la función; cada handle
    // se cierra después de los que dependen de él.
    unsafe {
        let session = Handle::new(WinHttpOpen(
            // Genérico a propósito: no dice nada de quien lo usa.
            w!("Eklypse"),
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ))?;
        let _ = WinHttpSetTimeouts(session.0, 5000, 5000, 5000, 10_000);
        let server = Handle::new(WinHttpConnect(session.0, PCWSTR(host.as_ptr()), 443, 0))?;
        let request = Handle::new(WinHttpOpenRequest(
            server.0,
            w!("GET"),
            PCWSTR(path.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        WinHttpSendRequest(request.0, None, None, 0, 0, 0).ok()?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).ok()?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some((&raw mut status).cast()),
            &mut size,
            std::ptr::null_mut(),
        )
        .ok()?;
        if status != 200 {
            return None;
        }
        let mut out = Vec::new();
        let mut chunk = [0u8; 16 * 1024];
        loop {
            let mut read = 0;
            let space = chunk.len() as u32;
            WinHttpReadData(request.0, chunk.as_mut_ptr().cast(), space, &mut read).ok()?;
            if read == 0 {
                return Some(out);
            }
            out.extend_from_slice(&chunk[..read as usize]);
            if out.len() > limit {
                return None;
            }
        }
    }
}
