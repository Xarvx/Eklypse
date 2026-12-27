//! Qué teclas, botones y palancas están pulsados, para dibujarlos en el clip.
//!
//! Windows da a quien se lo pida una copia de lo que mandan el teclado y el ratón. No es
//! un gancho: nadie espera por nosotros, así que el juego no lo nota. Solo se pide mientras
//! se captura un juego, y lo pulsado se olvida en cuanto se ha dibujado.

use std::ffi::c_void;

use eklypse_core::controls::{Keys, Pad, Pressed, mouse};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC_EX, MAPVK_VSC_TO_VK_EX,
    MapVirtualKeyExW, MapVirtualKeyW, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetWindowThreadProcessId, HWND_MESSAGE, RI_KEY_BREAK,
    RI_KEY_E0, RI_KEY_E1, RI_MOUSE_WHEEL, WINDOW_EX_STYLE, WINDOW_STYLE,
};
use windows::core::{Result, s, w};

use super::now;
use crate::SECOND;

/// Teclado y ratón, según los números con los que Windows llama a cada clase de aparato.
const DEVICES: [u16; 2] = [6, 2];
/// Cada cuánto se mira si han enchufado un mando.
const SEARCH: i64 = SECOND * 3 / 4;
/// Cada cuánto se comprueba que lo que consta como pulsado lo sigue estando.
const DOUBT: i64 = SECOND;

/// Lee las manos de quien juega. Vive en el hilo que captura, que es a quien Windows le
/// deja los avisos.
pub struct Hands {
    /// Una ventana que no se ve: Windows necesita alguna a la que avisar.
    window: HWND,
    listening: bool,
    held: Held,
    /// Lo que ha llegado desde la última vez que se dibujó.
    seen: Pressed,
    next_check: i64,
    /// Donde Windows deja los avisos, alineado como él los quiere.
    inbox: Vec<u64>,
    pads: Option<Pads>,
}

impl Hands {
    pub fn new(pad: bool) -> Result<Self> {
        // SAFETY: ventana de una clase que ya trae Windows, solo para recibir avisos.
        let window = unsafe {
            let (kind, style) = (WINDOW_EX_STYLE(0), WINDOW_STYLE(0));
            let parent = Some(HWND_MESSAGE);
            CreateWindowExW(kind, w!("STATIC"), None, style, 0, 0, 0, 0, parent, None, None, None)?
        };
        Ok(Self {
            window,
            listening: false,
            held: Held::default(),
            seen: Pressed::default(),
            next_check: 0,
            inbox: vec![0; 512],
            pads: pad.then(Pads::new).flatten(),
        })
    }

    /// Recoge lo que haya llegado. Hay que hacerlo a menudo aunque no se dibuje: Windows no
    /// guarda avisos sin fin, y perder el de una tecla que se suelta la deja encendida.
    pub fn gather(&mut self) {
        if !self.listening {
            self.listening = true;
            if let Err(e) = self.register(RIDEV_INPUTSINK, self.window) {
                log::warn!("no se pueden ver las teclas: {e}");
            }
        }
        self.empty();
        if now() >= self.next_check {
            self.next_check = now() + DOUBT;
            self.held.check();
        }
    }

    /// Lo que está pulsado, y lo que se ha pulsado y soltado desde la última vez.
    pub fn look(&mut self) -> Pressed {
        self.gather();
        let mut seen = std::mem::take(&mut self.seen);
        seen.keys = seen.keys.with(self.held.keys);
        seen.buttons |= self.held.buttons;
        seen.pad = self.pads.as_mut().and_then(Pads::look);
        seen
    }

    /// Deja de escuchar y olvida lo que hubiera pulsado: al volver, puede haberse soltado.
    pub fn rest(&mut self) {
        if std::mem::take(&mut self.listening) {
            let _ = self.register(RIDEV_REMOVE, HWND::default());
            self.empty();
            (self.held, self.seen) = (Held::default(), Pressed::default());
        }
    }

    fn register(&self, how: RAWINPUTDEVICE_FLAGS, window: HWND) -> Result<()> {
        let devices = DEVICES.map(|usage| RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: usage,
            dwFlags: how,
            hwndTarget: window,
        });
        // SAFETY: la lista vive durante la llamada.
        unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) }
    }

    /// Vacía de una vez los avisos pendientes. Devuelve cuántos había.
    fn empty(&mut self) -> u32 {
        let mut all = 0;
        loop {
            let mut size = size_of_val(&self.inbox[..]) as u32;
            // SAFETY: el búfer mide lo que se dice y está alineado a 8 bytes. Windows
            // devuelve cuántos avisos ha puesto, uno detrás de otro, y cada uno dice
            // cuánto ocupa.
            unsafe {
                let first = self.inbox.as_mut_ptr().cast::<RAWINPUT>();
                let header = size_of::<RAWINPUTHEADER>() as u32;
                let count = GetRawInputBuffer(Some(first), &mut size, header);
                if count == 0 || count == u32::MAX {
                    return all;
                }
                all += count;
                let mut next = first.cast_const();
                for _ in 0..count {
                    let length = (*next).header.dwSize as usize;
                    self.held.note(&*next, &mut self.seen);
                    next = next.byte_add(length.next_multiple_of(8));
                }
            }
        }
    }
}

impl Drop for Hands {
    fn drop(&mut self) {
        self.rest();
        // SAFETY: ventana propia, creada en este mismo hilo.
        unsafe {
            let _ = DestroyWindow(self.window);
        }
    }
}

/// Los botones del ratón, en el orden en el que los numera Windows.
const BUTTONS: [u8; 5] = [mouse::LEFT, mouse::RIGHT, mouse::MIDDLE, mouse::BACK, mouse::FORWARD];

/// Una tecla como la quieren las funciones de Windows: el prefijo va aparte.
fn place(code: u8) -> u32 {
    u32::from(code & 0x7F) | if code & 0x80 != 0 { 0xE000 } else { 0 }
}

/// Lo que sigue pulsado.
#[derive(Default)]
struct Held {
    keys: Keys,
    buttons: u8,
    /// Dónde estaba el puntero, en los aparatos que dicen su sitio y no lo que se mueven,
    /// como una tableta o un escritorio remoto.
    spot: Option<(i32, i32)>,
}

impl Held {
    /// Suelta lo que ya no está pulsado. Si Windows saca su pantalla de seguridad con una
    /// tecla bajada, el aviso de que se ha soltado no llega nunca.
    fn check(&mut self) {
        // SAFETY: consultas sin punteros. El bit más alto, el del signo, es «pulsada».
        let down = |key: u32| unsafe { GetAsyncKeyState(key as i32) } < 0;
        for code in (1..=u8::MAX).filter(|code| self.keys.has(*code)).collect::<Vec<_>>() {
            // SAFETY: igual.
            let key = unsafe { MapVirtualKeyW(place(code), MAPVK_VSC_TO_VK_EX) };
            if !down(key) {
                self.keys.set(code, false);
            }
        }
        for (key, button) in
            [VK_LBUTTON, VK_RBUTTON, VK_MBUTTON, VK_XBUTTON1, VK_XBUTTON2].into_iter().zip(BUTTONS)
        {
            if self.buttons & button != 0 && !down(u32::from(key.0)) {
                self.buttons &= !button;
            }
        }
    }

    /// Apunta un aviso.
    fn note(&mut self, input: &RAWINPUT, now: &mut Pressed) {
        // SAFETY: el tipo dice cuál de las partes de la unión es la buena.
        unsafe {
            match RID_DEVICE_INFO_TYPE(input.header.dwType) {
                RIM_TYPEKEYBOARD => self.key(&input.data.keyboard, now),
                RIM_TYPEMOUSE => self.mouse(&input.data.mouse, now),
                _ => {}
            }
        }
    }

    fn key(&mut self, key: &RAWKEYBOARD, now: &mut Pressed) {
        let flags = u32::from(key.Flags);
        let mut code = u32::from(key.MakeCode);
        let mut prefix = flags & RI_KEY_E0 != 0;
        if code == 0 {
            // Un programa que escribe por su cuenta dice la tecla, pero no su sitio.
            // SAFETY: consulta sin punteros.
            code = unsafe { MapVirtualKeyW(u32::from(key.VKey), MAPVK_VK_TO_VSC_EX) };
            prefix = code >> 8 == 0xE0;
            code &= 0xFF;
        }
        // La tecla Pausa manda códigos que no son suyos. Y con prefijo las mayúsculas son
        // de mentira: las añade el teclado al usar las flechas.
        let fake = flags & RI_KEY_E1 != 0 || prefix && matches!(code, 0x2A | 0x36);
        if fake || !(1..0x80).contains(&code) {
            return;
        }
        let code = code as u8 | if prefix { 0x80 } else { 0 };
        let down = flags & RI_KEY_BREAK == 0;
        self.keys.set(code, down);
        if down {
            now.keys.set(code, true);
        }
    }

    fn mouse(&mut self, mouse: &RAWMOUSE, now: &mut Pressed) {
        // SAFETY: las dos partes de la unión son números sin más.
        let buttons = unsafe { mouse.Anonymous.Anonymous };
        let flags = u32::from(buttons.usButtonFlags);
        for (i, button) in BUTTONS.into_iter().enumerate() {
            // Cada botón tiene dos avisos seguidos: cuando baja y cuando sube.
            if flags >> (i * 2) & 1 == 1 {
                self.buttons |= button;
                now.buttons |= button;
            }
            if flags >> (i * 2 + 1) & 1 == 1 {
                self.buttons &= !button;
            }
        }
        if flags & RI_MOUSE_WHEEL != 0 {
            now.wheel += i32::from(buttons.usButtonData as i16).signum();
        }
        let mut moved = (mouse.lLastX, mouse.lLastY);
        if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0 {
            let before = self.spot.replace(moved).unwrap_or(moved);
            moved = (moved.0 - before.0, moved.1 - before.1);
        }
        now.motion = (now.motion.0 + moved.0, now.motion.1 + moved.1);
    }
}

/// Cómo cuenta Windows el estado de un mando.
#[repr(C)]
#[derive(Default)]
struct State {
    packet: u32,
    buttons: u16,
    triggers: [u8; 2],
    /// Palanca izquierda y derecha, cada una con su horizontal y su vertical.
    sticks: [i16; 4],
}

impl State {
    fn pad(&self) -> Pad {
        let [lx, ly, rx, ry] = self.sticks.map(|v| (f32::from(v) / 32767.0).max(-1.0));
        let [left, right] = self.triggers.map(|v| f32::from(v) / 255.0);
        Pad { buttons: self.buttons, left: (lx, ly), right: (rx, ry), triggers: (left, right) }
    }
}

type Ask = unsafe extern "system" fn(u32, *mut State) -> u32;

/// Los mandos compatibles con el de Xbox.
pub struct Pads {
    ask: Ask,
    /// El que está enchufado.
    found: Option<u32>,
    /// Si no hay ninguno, el próximo hueco que mirar y cuándo. Se va de uno en uno porque
    /// preguntar por uno vacío es lento.
    next: (u32, i64),
}

impl Pads {
    /// `None` si a este Windows le falta la librería de los mandos.
    pub fn new() -> Option<Self> {
        // SAFETY: es una librería de Windows, y la función tiene esa forma desde siempre.
        let ask = unsafe {
            let library =
                LoadLibraryExW(w!("xinput1_4.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
            let ask = GetProcAddress(library, s!("XInputGetState"))?;
            std::mem::transmute::<*const c_void, Ask>(ask as *const c_void)
        };
        Some(Self { ask, found: None, next: (0, 0) })
    }

    pub fn look(&mut self) -> Option<Pad> {
        let slot = match self.found {
            Some(slot) => slot,
            None if now() < self.next.1 => return None,
            None => {
                let slot = self.next.0;
                self.next = ((slot + 1) % 4, now() + SEARCH);
                slot
            }
        };
        let mut state = State::default();
        // SAFETY: rellena una estructura local.
        let found = unsafe { (self.ask)(slot, &mut state) } == 0;
        self.found = found.then_some(slot);
        found.then(|| state.pad())
    }
}

/// La letra que hay en cada tecla, según el teclado elegido en la ventana donde se juega.
pub fn letters(window: HWND) -> impl Fn(u8) -> Option<char> {
    // SAFETY: consultas que admiten ventanas ya cerradas.
    let layout = unsafe { GetKeyboardLayout(GetWindowThreadProcessId(window, None)) };
    move |code| {
        // SAFETY: consultas sin punteros.
        let letter = unsafe {
            let key = MapVirtualKeyExW(place(code), MAPVK_VSC_TO_VK_EX, Some(layout));
            MapVirtualKeyExW(key, MAPVK_VK_TO_CHAR, Some(layout))
        };
        char::from_u32(letter).filter(|c| c.is_alphanumeric())
    }
}

#[cfg(test)]
mod tests {
    use eklypse_core::controls::key;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
    };

    use super::*;

    fn keyboard(code: u16, flags: u32) -> RAWINPUT {
        let header = RAWINPUTHEADER { dwType: RIM_TYPEKEYBOARD.0, ..Default::default() };
        let keyboard = RAWKEYBOARD { MakeCode: code, Flags: flags as u16, ..Default::default() };
        RAWINPUT { header, data: RAWINPUT_0 { keyboard } }
    }

    fn mouse_of(flags: u32, data: i16, moved: (i32, i32), how: MOUSE_STATE) -> RAWINPUT {
        let header = RAWINPUTHEADER { dwType: RIM_TYPEMOUSE.0, ..Default::default() };
        let mouse = RAWMOUSE {
            usFlags: how,
            Anonymous: RAWMOUSE_0 {
                Anonymous: RAWMOUSE_0_0 { usButtonFlags: flags as u16, usButtonData: data as u16 },
            },
            lLastX: moved.0,
            lLastY: moved.1,
            ..Default::default()
        };
        RAWINPUT { header, data: RAWINPUT_0 { mouse } }
    }

    #[test]
    fn un_toque_se_ve_aunque_ya_se_haya_soltado() {
        let (mut held, mut now) = (Held::default(), Pressed::default());
        held.note(&keyboard(0x11, 0), &mut now);
        held.note(&keyboard(0x11, RI_KEY_BREAK), &mut now);
        held.note(&keyboard(0x39, 0), &mut now);
        assert!(now.keys.has(key::letter('W')) && now.keys.has(key::SPACE));
        assert!(!held.keys.has(key::letter('W')) && held.keys.has(key::SPACE));
    }

    #[test]
    fn las_flechas_no_encienden_las_mayusculas() {
        let (mut held, mut now) = (Held::default(), Pressed::default());
        // Lo que manda el teclado al pulsar la flecha de arriba, y luego la tecla Pausa.
        for (code, flags) in [(0x2A, RI_KEY_E0), (0x48, RI_KEY_E0), (0x1D, RI_KEY_E1), (0x45, 0)] {
            held.note(&keyboard(code, flags), &mut now);
        }
        assert!(now.keys.has(key::UP));
        assert!(!now.keys.has(key::SHIFT) && !now.keys.has(key::CTRL));
        assert!(!now.keys.has(0x48), "la del teclado numérico es otra");
    }

    #[test]
    fn el_raton_suma_lo_que_se_mueve_y_recuerda_los_botones() {
        let (mut held, mut now) = (Held::default(), Pressed::default());
        let free = MOUSE_STATE::default();
        held.note(&mouse_of(0x0001, 0, (5, -3), free), &mut now);
        held.note(&mouse_of(0x0400, -120, (2, 0), free), &mut now);
        held.note(&mouse_of(0x0040, 0, (0, 0), free), &mut now);
        held.note(&mouse_of(0x0080, 0, (0, 0), free), &mut now);
        assert_eq!((now.motion, now.wheel), ((7, -3), -1));
        assert_eq!(now.buttons, mouse::LEFT | mouse::BACK);
        assert_eq!(held.buttons, mouse::LEFT);

        // Una tableta dice dónde está, no cuánto se ha movido.
        let mut now = Pressed::default();
        for x in [30_000, 30_050, 30_020] {
            held.note(&mouse_of(0, 0, (x, 9_000), MOUSE_MOVE_ABSOLUTE), &mut now);
        }
        assert_eq!(now.motion, (20, 0));
    }

    #[test]
    fn el_mando_va_de_menos_uno_a_uno() {
        let sticks = [i16::MIN, i16::MAX, 0, 16_384];
        let pad = State { buttons: 0x1000, triggers: [0, 255], sticks, packet: 1 }.pad();
        assert_eq!((pad.left, pad.triggers), ((-1.0, 1.0), (0.0, 1.0)));
        assert!((pad.right.1 - 0.5).abs() < 0.001);
        assert_eq!(size_of::<State>(), 16);
    }

    #[test]
    fn lo_que_ya_no_esta_pulsado_se_suelta_solo() {
        // La F13, que casi ningún teclado tiene: nadie la va a estar pulsando.
        const F13: u8 = 0x64;
        let mut held = Held::default();
        held.keys.set(F13, true);
        held.check();
        assert!(!held.keys.has(F13));
    }

    #[test]
    fn se_puede_escuchar_y_dejar_de_hacerlo() {
        let mut hands = Hands::new(true).unwrap();
        // Quien esté usando el equipo puede tener algo pulsado, y eso no se mira aquí.
        hands.look();
        assert!(hands.listening);
        hands.register(RIDEV_INPUTSINK, hands.window).expect("Windows no deja escuchar");
        hands.rest();
        assert!(!hands.listening && !hands.held.keys.any());
        hands.look();
    }

    #[test]
    #[ignore = "finge un movimiento del ratón, de cero píxeles"]
    fn lo_que_manda_windows_llega() {
        let mut hands = Hands::new(false).unwrap();
        hands.gather();
        let still = MOUSEINPUT { dwFlags: MOUSEEVENTF_MOVE, ..Default::default() };
        let input = INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi: still } };
        for _ in 0..3 {
            // SAFETY: la lista vive durante la llamada. No mueve ni pulsa nada.
            assert_eq!(unsafe { SendInput(&[input], size_of::<INPUT>() as i32) }, 1);
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(hands.empty() >= 3);
    }

    #[test]
    fn las_letras_del_teclado_de_este_equipo() {
        let name = letters(HWND::default());
        let letter = name(key::letter('W')).unwrap();
        assert!(letter.is_uppercase(), "{letter}");
        assert_eq!(name(key::SHIFT), None);
        assert_eq!(name(key::UP), None);
    }
}
