//! El aviso que aparece sobre el juego.
//!
//! Una ventana pintada por software: no carga ninguna API gráfica, no recibe
//! clics ni foco, y Windows la excluye de las capturas, así que nunca sale en un
//! clip. Lo habitual para esto sería `UpdateLayeredWindow`, pero Windows 10 no
//! sabe excluir esas ventanas; la transparencia la pone el compositor.

use std::cell::RefCell;

use eklypse_core::color::Rgb;
use eklypse_core::profile::{Corner, MotionKind};
use eklypse_core::raster::{self, Canvas, Mark, Mask};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{
    DWM_BB_BLURREGION, DWM_BB_ENABLE, DWM_BLURBEHIND, DwmEnableBlurBehindWindow,
};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, w};

use super::wide;
use crate::brain::{Alert, Tone};

const CLASS: PCWSTR = w!("EklypseAviso");
const TIMER: usize = 1;
/// Milisegundos a la vista.
const STAY: u64 = 2600;
const STAY_PROBLEM: u64 = 5200;
/// Recorrido de la entrada, en píxeles a escala 1.
const SLIDE: f32 = 14.0;

struct Shown {
    window: HWND,
    memory: HDC,
    bitmap: HBITMAP,
    size: SIZE,
    /// Posición final y desplazamiento con el que entra.
    at: POINT,
    slide: i32,
    started: u64,
    fade: u64,
    stay: u64,
}

thread_local! {
    static SHOWN: RefCell<Option<Shown>> = const { RefCell::new(None) };
}

impl Drop for Shown {
    fn drop(&mut self) {
        // SAFETY: recursos propios, liberados una sola vez.
        unsafe {
            let _ = DestroyWindow(self.window);
            let _ = DeleteDC(self.memory);
            let _ = DeleteObject(self.bitmap.into());
        }
    }
}

extern "system" fn procedure(window: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if message == WM_TIMER {
        let done =
            SHOWN.with(|s| s.try_borrow().is_ok_and(|s| s.as_ref().is_some_and(|s| !s.step())));
        if done {
            hide();
        }
        return LRESULT(0);
    }
    if message == WM_PAINT {
        SHOWN.with(|s| {
            if let Ok(Some(shown)) = s.try_borrow().as_deref().map(Option::as_ref) {
                shown.paint();
            }
        });
    }
    if message == WM_ERASEBKGND {
        return LRESULT(1);
    }
    // SAFETY: tratamiento por defecto.
    unsafe { DefWindowProcW(window, message, w, l) }
}

pub fn hide() {
    // Se saca antes de destruirlo: la destrucción envía mensajes a la ventana.
    drop(SHOWN.with(|s| s.try_borrow_mut().ok().and_then(|mut s| s.take())));
}

/// Enseña un aviso en la pantalla donde está `near`, en lugar del anterior.
pub fn show(alert: &Alert, near: HWND) {
    hide();
    match build(alert, near) {
        Ok(shown) => {
            shown.step();
            // SAFETY: ventana propia recién creada; no se activa.
            unsafe {
                let _ = ShowWindow(shown.window, SW_SHOWNOACTIVATE);
                SetTimer(Some(shown.window), TIMER, 15, None);
            }
            shown.paint();
            SHOWN.with(|s| *s.borrow_mut() = Some(shown));
        }
        Err(e) => log::warn!("no se pudo mostrar el aviso: {e}"),
    }
}

fn system_animations() -> bool {
    let mut on = BOOL::default();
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

fn build(alert: &Alert, near: HWND) -> windows::core::Result<Shown> {
    // SAFETY: recursos de GDI y ventana propios; `Shown` se encarga de soltarlos.
    unsafe {
        let monitor = MonitorFromWindow(near, MONITOR_DEFAULTTOPRIMARY);
        let mut info =
            MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(monitor, &mut info);
        let (mut dpi, mut other) = (96, 96);
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut other);
        let scale = dpi as f32 / 96.0;

        let canvas = paint(alert, scale)?;
        let size = SIZE { cx: canvas.width as i32, cy: canvas.height as i32 };
        let (memory, bitmap, pixels) = surface(size.cx, size.cy)?;
        pixels.copy_from_slice(&canvas.to_bgra_premultiplied());

        let margin = (22.0 * scale) as i32;
        let area = info.rcMonitor;
        let corner = alert.settings.corner;
        let left = matches!(corner, Corner::TopLeft | Corner::BottomLeft);
        let top = matches!(corner, Corner::TopLeft | Corner::TopRight);
        let at = POINT {
            x: if left { area.left + margin } else { area.right - margin - size.cx },
            y: if top { area.top + margin } else { area.bottom - margin - size.cy },
        };

        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            ..Default::default()
        };
        // Registrarla otra vez falla sin consecuencias.
        RegisterClassW(&class);
        let window = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            CLASS,
            PCWSTR::null(),
            WS_POPUP,
            at.x,
            at.y,
            size.cx,
            size.cy,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        // Una región vacía de desenfoque activa la transparencia por píxel.
        let nothing = CreateRectRgn(0, 0, -1, -1);
        let glass = DWM_BLURBEHIND {
            dwFlags: DWM_BB_ENABLE | DWM_BB_BLURREGION,
            fEnable: true.into(),
            hRgnBlur: nothing,
            ..Default::default()
        };
        let _ = DwmEnableBlurBehindWindow(window, &glass);
        let _ = DeleteObject(nothing.into());
        // Windows solo deja excluir una ventana por capas si ya tiene opacidad.
        SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA)?;
        // Para poder verlo en una captura al desarrollar.
        let exposed = cfg!(debug_assertions) && std::env::var_os("EKLYPSE_AVISO").is_some();
        if !exposed && let Err(e) = SetWindowDisplayAffinity(window, WDA_EXCLUDEFROMCAPTURE) {
            log::warn!("el aviso podría salir en las capturas: {e}");
        }
        let fade = alert.motion.seconds(MotionKind::Interface, 0.2, system_animations());
        Ok(Shown {
            window,
            memory,
            bitmap,
            size,
            at,
            slide: (SLIDE * scale) as i32 * if left { -1 } else { 1 },
            started: tick(),
            fade: (fade * 1000.0) as u64,
            stay: if alert.tone == Tone::Problem { STAY_PROBLEM } else { STAY },
        })
    }
}

fn tick() -> u64 {
    // SAFETY: consulta sin parámetros.
    unsafe { windows::Win32::System::SystemInformation::GetTickCount64() }
}

impl Shown {
    /// Copia el dibujo, con su transparencia, a la ventana.
    fn paint(&self) {
        let (w, h) = (self.size.cx, self.size.cy);
        // SAFETY: la superficie y la ventana son propias y siguen vivas.
        unsafe {
            let dc = GetDC(Some(self.window));
            let _ = BitBlt(dc, 0, 0, w, h, Some(self.memory), 0, 0, SRCCOPY);
            ReleaseDC(Some(self.window), dc);
        }
    }

    /// Coloca la ventana según el momento. `false` cuando ha terminado.
    fn step(&self) -> bool {
        let age = tick().saturating_sub(self.started);
        let end = self.fade + self.stay;
        if age >= end + self.fade {
            return false;
        }
        let ramp =
            |t: u64| if self.fade == 0 { 1.0 } else { (t as f32 / self.fade as f32).min(1.0) };
        let (visible, resting) =
            if age < end { (ramp(age), age >= self.fade) } else { (1.0 - ramp(age - end), false) };
        // Frena al llegar.
        let eased = 1.0 - (1.0 - visible).powi(3);
        let at = POINT { x: self.at.x + ((1.0 - eased) * self.slide as f32) as i32, y: self.at.y };
        // SAFETY: la ventana es propia y sigue viva.
        unsafe {
            let alpha = (eased * 255.0) as u8;
            let _ = SetLayeredWindowAttributes(self.window, COLORREF(0), alpha, LWA_ALPHA);
            let flags = SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER;
            let _ = SetWindowPos(self.window, Some(HWND_TOPMOST), at.x, at.y, 0, 0, flags);
            // Quieto no hace falta despertar hasta que toque irse.
            let wait = if resting { (end - age).max(15) as u32 } else { 15 };
            SetTimer(Some(self.window), TIMER, wait, None);
        }
        true
    }
}

/// Mapa de bits de 32 bits en el que GDI puede dibujar y nosotros escribir.
unsafe fn surface(w: i32, h: i32) -> windows::core::Result<(HDC, HBITMAP, &'static mut [u8])> {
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
    // SAFETY: los píxeles viven tanto como el mapa de bits; quien llama no usa
    // la referencia después de borrarlo.
    unsafe {
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(None, &header, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let memory = CreateCompatibleDC(None);
        SelectObject(memory, bitmap.into());
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (w * h * 4) as usize);
        Ok((memory, bitmap, pixels))
    }
}

fn paint(alert: &Alert, scale: f32) -> windows::core::Result<Canvas> {
    let px = |v: f32| v * scale;
    let accent = if alert.tone == Tone::Problem { Rgb(255, 122, 92) } else { alert.accent };
    let limit = px(330.0) as i32;
    let title = line(&alert.title, px(17.0), 600, limit)?;
    let detail = line(&alert.detail, px(14.0), 400, limit)?;
    let pad = px(14.0);
    let mark = px(38.0).round() as usize;
    let text_left = pad + mark as f32 + px(12.0);
    let width = text_left + title.width.max(detail.width) as f32 + px(18.0);
    let height = px(66.0);
    let mut canvas = Canvas::new(width.ceil() as usize, height.ceil() as usize);
    canvas.fill(Rgb::BLACK, 0.93, |x, y| raster::round_rect(x, y, width, height, px(9.0)));

    let style = Mark { accent, corona: accent.mix(Rgb::WHITE, 0.55), phase: 0.0 };
    let icon = raster::mark(mark, style).to_rgba();
    let (left, top) = (pad as usize, ((height - mark as f32) / 2.0) as usize);
    // La marca trae su propio color por píxel: se estampa punto a punto.
    canvas.draw(&icon, mark, left, top);

    let block = title.height() + detail.height();
    let top = ((height - block as f32) / 2.0).max(0.0) as usize;
    let left = text_left as usize;
    canvas.stamp(Rgb::WHITE, left, top, &title.mask());
    if detail.width > 1 {
        canvas.stamp(Rgb(178, 178, 186), left, top + title.height(), &detail.mask());
    }
    Ok(canvas)
}

/// Un renglón de texto como máscara de cobertura.
struct Line {
    width: usize,
    pixels: Vec<u8>,
}

impl Line {
    fn height(&self) -> usize {
        self.pixels.len() / self.width
    }

    fn mask(&self) -> Mask<'_> {
        Mask { width: self.width, pixels: &self.pixels }
    }
}

fn line(text: &str, size: f32, weight: i32, limit: i32) -> windows::core::Result<Line> {
    let mut font = LOGFONTW {
        lfHeight: -size.round() as i32,
        lfWeight: weight,
        lfQuality: ANTIALIASED_QUALITY,
        ..Default::default()
    };
    for (slot, unit) in font.lfFaceName.iter_mut().zip("Bahnschrift".encode_utf16()) {
        *slot = unit;
    }
    let mut text = wide(text);
    text.pop();
    if text.is_empty() {
        return Ok(Line { width: 1, pixels: vec![0; 1] });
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
        Ok(Line { width: w as usize, pixels: coverage })
    }
}

#[cfg(test)]
mod tests {
    use eklypse_core::profile::{Alerts, Motion};

    use super::*;

    #[test]
    fn el_aviso_se_adapta_al_texto() {
        let alert = |detail: &str| Alert {
            title: "Clip guardado".into(),
            detail: detail.into(),
            tone: Tone::Saved,
            accent: Rgb(255, 120, 60),
            settings: Alerts::default(),
            motion: Motion::default(),
        };
        let short = paint(&alert("0:30"), 1.0).unwrap();
        let long = paint(&alert(&"muy largo ".repeat(40)), 1.0).unwrap();
        assert!(short.width < long.width && long.width < 420, "{} {}", short.width, long.width);
        assert_eq!(paint(&alert(""), 2.0).unwrap().height, 132);
        let ink = short.to_rgba().chunks(4).filter(|p| p[0] > 200 && p[2] > 200).count();
        assert!(ink > 100, "no se ve el texto");
    }
}
