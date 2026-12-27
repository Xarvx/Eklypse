//! El icono junto al reloj.

use eklypse_core::color::Rgb;
use eklypse_core::i18n::T;
use eklypse_core::palette::CoverColors;
use eklypse_core::protocol::Phase;
use eklypse_core::raster::{self, Mark};
use windows::Win32::Foundation::{HWND, POINT};
use windows::Win32::Graphics::Gdi::{CreateBitmap, DeleteObject};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use super::wide;

/// Lo que se ve; si no cambia, no se vuelve a dibujar.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub phase: Phase,
    pub game: Option<String>,
    /// Se graba todo el escritorio.
    pub desktop: bool,
    pub recording: bool,
    pub colors: CoverColors,
}

pub struct Tray {
    window: HWND,
    message: u32,
    icon: HICON,
    shown: Option<View>,
}

/// Opciones del menú.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Open = 1,
    Save,
    Record,
    Pause,
    Desktop,
    Quit,
}

impl Tray {
    pub fn new(window: HWND, message: u32) -> Self {
        Self { window, message, icon: HICON::default(), shown: None }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: 1,
            ..Default::default()
        }
    }

    pub fn show(&mut self, view: View) {
        if self.shown.as_ref() == Some(&view) {
            return;
        }
        let tip = match (view.phase, &view.game) {
            (Phase::Idle, _) | (_, None) => T::TipIdle.s().to_owned(),
            (Phase::Paused | Phase::Failed, _) => T::TipPaused.s().to_owned(),
            (_, Some(game)) => T::TipCapturing.with(&[game]),
        };
        let icon = draw(&view);
        let mut data = self.data();
        data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = self.message;
        data.hIcon = icon;
        for (slot, unit) in data.szTip.iter_mut().zip(tip.encode_utf16().take(127)) {
            *slot = unit;
        }
        // SAFETY: la estructura vive durante las llamadas; Windows copia el icono.
        unsafe {
            if !Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                let _ = Shell_NotifyIconW(NIM_ADD, &data);
                data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
                let _ = Shell_NotifyIconW(NIM_SETVERSION, &data);
            }
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
        self.icon = icon;
        self.shown = Some(view);
    }

    /// El Explorador se ha reiniciado y ha olvidado los iconos.
    pub fn restore(&mut self) {
        if let Some(view) = self.shown.take() {
            self.show(view);
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        // SAFETY: retira el icono propio.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &self.data());
            if !self.icon.is_invalid() {
                let _ = DestroyIcon(self.icon);
            }
        }
    }
}

fn draw(view: &View) -> HICON {
    // SAFETY: consultas de medidas del sistema.
    let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, GetDpiForSystem()) }.max(16) as usize;
    // Eclipse total capturando, luna apartada en pausa y sol entero en espera.
    let phase = match view.phase {
        Phase::Capturing | Phase::Starting => 0.0,
        Phase::Away => 0.35,
        Phase::Paused | Phase::Failed => 0.6,
        Phase::Idle => 1.0,
    };
    let (accent, corona) = (view.colors.accent, view.colors.second);
    let mut canvas = raster::mark(size, Mark { accent, corona, phase });
    if view.recording {
        let s = size as f32;
        canvas
            .fill(Rgb(255, 64, 64), 1.0, |x, y| raster::circle(x, y, s * 0.74, s * 0.74, s * 0.24));
    }
    let color = canvas.to_bgra_premultiplied();
    let mask = vec![0u8; size.div_ceil(16) * 2 * size];
    let side = size as i32;
    // SAFETY: los dos mapas de bits miden lo que declaran y se liberan aquí; el
    // icono se queda con su propia copia.
    unsafe {
        let color = CreateBitmap(side, side, 1, 32, Some(color.as_ptr().cast()));
        let mask = CreateBitmap(side, side, 1, 1, Some(mask.as_ptr().cast()));
        let info =
            ICONINFO { fIcon: true.into(), hbmColor: color, hbmMask: mask, ..Default::default() };
        let icon = CreateIconIndirect(&info).unwrap_or_default();
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon
    }
}

/// Abre el menú y espera a que se elija algo. Mientras tanto sigue llegando
/// correo a la ventana: quien llame no debe tener nada prestado.
pub fn menu(window: HWND, view: &View) -> Option<Pick> {
    let playing = view.game.is_some();
    let paused = matches!(view.phase, Phase::Paused | Phase::Failed);
    let record = if view.recording { T::TrayRecordStop } else { T::TrayRecord };
    let pause = if paused { T::TrayResume } else { T::TrayPause };
    let items = [
        Some((Pick::Open, T::TrayOpen, true)),
        None,
        Some((Pick::Save, T::TraySave, playing && !paused)),
        Some((Pick::Record, record, playing)),
        Some((Pick::Pause, pause, playing)),
        None,
        Some((Pick::Desktop, T::TrayDesktop, true)),
        None,
        Some((Pick::Quit, T::TrayQuit, true)),
    ];
    // SAFETY: el menú se destruye siempre; los textos viven hasta `AppendMenuW`,
    // que los copia.
    unsafe {
        let menu = CreatePopupMenu().ok()?;
        for item in items {
            let _ = match item {
                Some((pick, text, enabled)) => {
                    let text = wide(text.s());
                    let checked = pick == Pick::Desktop && view.desktop;
                    let flags = MF_STRING
                        | if enabled { MF_ENABLED } else { MF_GRAYED }
                        | if checked { MF_CHECKED } else { MF_UNCHECKED };
                    AppendMenuW(menu, flags, pick as usize, PCWSTR(text.as_ptr()))
                }
                None => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()),
            };
        }
        let _ = SetMenuDefaultItem(menu, Pick::Open as u32, 0);
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Sin esto, el menú no se cierra al pulsar fuera.
        let _ = SetForegroundWindow(window);
        let flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        let picked = TrackPopupMenu(menu, flags, at.x, at.y, None, window, None).0;
        let _ = DestroyMenu(menu);
        [Pick::Open, Pick::Save, Pick::Record, Pick::Pause, Pick::Desktop, Pick::Quit]
            .into_iter()
            .find(|p| *p as i32 == picked)
    }
}
