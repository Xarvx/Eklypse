//! El icono de un ejecutable, como último recurso cuando no hay carátula.

use std::path::Path;

use image::RgbaImage;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetIconInfo, HICON, ICONINFO, PrivateExtractIconsW,
};

pub fn of(exe: &Path) -> Option<RgbaImage> {
    let text = super::wide(exe);
    let mut path = [0u16; 260];
    path.get_mut(..text.len())?.copy_from_slice(&text);
    // SAFETY: cada recurso de GDI obtenido se libera antes de salir.
    unsafe {
        let mut icons = [HICON::default()];
        let count = PrivateExtractIconsW(&path, 0, 256, 256, Some(&mut icons), None, 0);
        if count == 0 || count == u32::MAX || icons[0].is_invalid() {
            return None;
        }
        let mut info = ICONINFO::default();
        let loaded = GetIconInfo(icons[0], &mut info).is_ok();
        let image = if loaded { pixels(info.hbmColor) } else { None };
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        let _ = DestroyIcon(icons[0]);
        image
    }
}

unsafe fn pixels(bitmap: HBITMAP) -> Option<RgbaImage> {
    let mut info = BITMAP::default();
    // SAFETY: tamaños tomados del propio mapa de bits.
    unsafe {
        let size = size_of::<BITMAP>() as i32;
        if GetObjectW(bitmap.into(), size, Some((&raw mut info).cast())) == 0 {
            return None;
        }
        let (width, height) = (info.bmWidth, info.bmHeight);
        if !(8..=1024).contains(&width) || !(8..=1024).contains(&height) {
            return None;
        }
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negativo: de arriba abajo.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut data = vec![0u8; (width * height * 4) as usize];
        let screen = GetDC(None);
        let lines = GetDIBits(
            screen,
            bitmap,
            0,
            height as u32,
            Some(data.as_mut_ptr().cast()),
            &mut header,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        if lines != height {
            return None;
        }
        // Los iconos antiguos no traen transparencia: se dan por opacos.
        let opaque = data.iter().skip(3).step_by(4).all(|a| *a == 0);
        for px in data.as_chunks_mut::<4>().0.iter_mut() {
            px.swap(0, 2);
            if opaque {
                px[3] = 255;
            }
        }
        RgbaImage::from_raw(width as u32, height as u32, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icono_de_un_programa_del_sistema() {
        let windows = std::env::var("SystemRoot").unwrap();
        let icon = of(&Path::new(&windows).join("explorer.exe")).unwrap();
        assert!(icon.width() >= 32);
        assert!(icon.pixels().any(|p| p[3] > 0) && icon.pixels().any(|p| p[3] == 0));
        assert!(of(Path::new("no-existe.exe")).is_none());
    }
}
