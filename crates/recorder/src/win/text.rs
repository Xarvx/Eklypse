//! Texto dibujado con GDI, para lo que se pinta fuera de la ventana.
//!
//! Usa la letra del propio Windows: así no hay que llevar ninguna ni cargar un dibujante
//! de texto en procesos que están siempre abiertos.

use eklypse_core::raster::Stamp;
use windows::Win32::Foundation::{COLORREF, RECT};
use windows::Win32::Graphics::Gdi::*;

/// Mapa de bits de 32 bits en el que GDI puede dibujar y nosotros escribir.
///
/// # Safety
///
/// Los píxeles viven tanto como el mapa de bits: no se pueden tocar después de borrarlo.
pub unsafe fn surface(w: i32, h: i32) -> windows::core::Result<(HDC, HBITMAP, &'static mut [u8])> {
    let header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: el mapa de bits mide justo eso; lo demás lo promete quien llama.
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &header, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let memory = CreateCompatibleDC(None);
        SelectObject(memory, bitmap.into());
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (w * h * 4) as usize);
        Ok((memory, bitmap, pixels))
    }
}

/// Dibuja un renglón. Si no cabe en `limit` píxeles, acaba en puntos suspensivos.
pub fn line(text: &str, size: f32, weight: i32, limit: i32) -> windows::core::Result<Stamp> {
    let mut font = LOGFONTW {
        lfHeight: -size.round() as i32,
        lfWeight: weight,
        lfQuality: ANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (slot, unit) in font.lfFaceName.iter_mut().zip("Bahnschrift".encode_utf16()) {
        *slot = unit;
    }
    let mut text: Vec<u16> = text.encode_utf16().collect();
    if text.is_empty() {
        return Ok(Stamp { width: 1, pixels: vec![0; 1] });
    }
    // SAFETY: todos los objetos de GDI se crean y se borran aquí.
    unsafe {
        let font = CreateFontIndirectW(&font);
        let probe = CreateCompatibleDC(None);
        SelectObject(probe, font.into());
        let mut area = RECT { right: limit, ..Default::default() };
        let flags = DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
        DrawTextW(probe, &mut text, &mut area, flags | DT_CALCRECT);
        let _ = DeleteDC(probe);
        let (w, h) = (area.right.clamp(1, limit), area.bottom.max(1));
        let (memory, bitmap, pixels) = surface(w, h)?;
        SelectObject(memory, font.into());
        SetTextColor(memory, COLORREF(0x00FF_FFFF));
        SetBkMode(memory, TRANSPARENT);
        let mut area = RECT { right: w, bottom: h, ..Default::default() };
        DrawTextW(memory, &mut text, &mut area, flags);
        let _ = GdiFlush();
        // Blanco sobre negro: cualquier canal es la cobertura.
        let coverage = pixels.iter().skip(1).step_by(4).copied().collect();
        let _ = DeleteDC(memory);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteObject(font.into());
        Ok(Stamp { width: w as usize, pixels: coverage })
    }
}
