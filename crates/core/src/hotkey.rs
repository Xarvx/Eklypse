//! Atajos globales: texto ⇄ combinación, sin depender de ninguna plataforma.

use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub key: Key,
}

/// Índice dentro de [`KEYS`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Key(u8);

/// Nombre visible y código de tecla virtual de Windows. En Linux se añadirá una
/// columna con el keysym.
const KEYS: &[(&str, u16)] = &[
    ("F1", 0x70),
    ("F2", 0x71),
    ("F3", 0x72),
    ("F4", 0x73),
    ("F5", 0x74),
    ("F6", 0x75),
    ("F7", 0x76),
    ("F8", 0x77),
    ("F9", 0x78),
    ("F10", 0x79),
    ("F11", 0x7A),
    ("F12", 0x7B),
    ("F13", 0x7C),
    ("F14", 0x7D),
    ("F15", 0x7E),
    ("F16", 0x7F),
    ("F17", 0x80),
    ("F18", 0x81),
    ("F19", 0x82),
    ("F20", 0x83),
    ("F21", 0x84),
    ("F22", 0x85),
    ("F23", 0x86),
    ("F24", 0x87),
    ("A", 0x41),
    ("B", 0x42),
    ("C", 0x43),
    ("D", 0x44),
    ("E", 0x45),
    ("F", 0x46),
    ("G", 0x47),
    ("H", 0x48),
    ("I", 0x49),
    ("J", 0x4A),
    ("K", 0x4B),
    ("L", 0x4C),
    ("M", 0x4D),
    ("N", 0x4E),
    ("O", 0x4F),
    ("P", 0x50),
    ("Q", 0x51),
    ("R", 0x52),
    ("S", 0x53),
    ("T", 0x54),
    ("U", 0x55),
    ("V", 0x56),
    ("W", 0x57),
    ("X", 0x58),
    ("Y", 0x59),
    ("Z", 0x5A),
    ("0", 0x30),
    ("1", 0x31),
    ("2", 0x32),
    ("3", 0x33),
    ("4", 0x34),
    ("5", 0x35),
    ("6", 0x36),
    ("7", 0x37),
    ("8", 0x38),
    ("9", 0x39),
    ("Num0", 0x60),
    ("Num1", 0x61),
    ("Num2", 0x62),
    ("Num3", 0x63),
    ("Num4", 0x64),
    ("Num5", 0x65),
    ("Num6", 0x66),
    ("Num7", 0x67),
    ("Num8", 0x68),
    ("Num9", 0x69),
    ("Num*", 0x6A),
    ("Num+", 0x6B),
    ("Num-", 0x6D),
    ("Num.", 0x6E),
    ("Num/", 0x6F),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Up", 0x26),
    ("Down", 0x28),
    ("Left", 0x25),
    ("Right", 0x27),
    ("Space", 0x20),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Backspace", 0x08),
    ("PrintScreen", 0x2C),
    ("Pause", 0x13),
    ("ScrollLock", 0x91),
];

impl Key {
    pub fn from_name(name: &str) -> Option<Self> {
        KEYS.iter().position(|(n, _)| n.eq_ignore_ascii_case(name)).map(|i| Self(i as u8))
    }

    pub fn from_vk(vk: u16) -> Option<Self> {
        KEYS.iter().position(|&(_, v)| v == vk).map(|i| Self(i as u8))
    }

    pub fn name(self) -> &'static str {
        KEYS[usize::from(self.0)].0
    }

    pub fn vk(self) -> u16 {
        KEYS[usize::from(self.0)].1
    }

    /// Teclas que se usan solas sin estorbar al escribir ni al jugar.
    fn works_alone(self) -> bool {
        let name = self.name();
        (name.len() > 1 && name.starts_with('F'))
            || matches!(name, "PrintScreen" | "Pause" | "ScrollLock" | "Insert")
    }
}

impl Hotkey {
    pub fn new(ctrl: bool, alt: bool, shift: bool, key: &str) -> Option<Self> {
        Some(Self { ctrl, alt, shift, win: false, key: Key::from_name(key)? })
    }

    /// Un atajo global roba la tecla a todos los programas: una letra suelta
    /// dejaría de poder escribirse, así que se exige un modificador.
    pub fn is_safe(self) -> bool {
        self.ctrl || self.alt || self.win || self.key.works_alone()
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (on, name) in
            [(self.ctrl, "Ctrl"), (self.alt, "Alt"), (self.shift, "Shift"), (self.win, "Win")]
        {
            if on {
                write!(f, "{name}+")?;
            }
        }
        f.write_str(self.key.name())
    }
}

impl FromStr for Hotkey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let mut hotkey = Self::default();
        let mut rest = text.trim();
        // Los modificadores van delante; lo que queda es la tecla, que puede
        // contener un «+» (Num+).
        while let Some((head, tail)) = rest.split_once('+') {
            let flag = match head.trim().to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut hotkey.ctrl,
                "alt" => &mut hotkey.alt,
                "shift" | "mayús" | "mayus" => &mut hotkey.shift,
                "win" | "super" => &mut hotkey.win,
                _ => break,
            };
            *flag = true;
            rest = tail.trim();
        }
        hotkey.key = Key::from_name(rest).ok_or_else(|| format!("tecla desconocida: {rest:?}"))?;
        Ok(hotkey)
    }
}

impl Serialize for Hotkey {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Hotkey {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        String::deserialize(d)?.parse().map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texto_ida_y_vuelta() {
        for text in ["Alt+F8", "Ctrl+Shift+S", "F13", "Ctrl+Num+", "Ctrl+Alt+Shift+Win+PageUp"] {
            assert_eq!(text.parse::<Hotkey>().unwrap().to_string(), text);
        }
        assert_eq!("control + alt + f8".parse::<Hotkey>().unwrap().to_string(), "Ctrl+Alt+F8");
        for malo in ["", "Alt+", "Alt+Ñ", "Hyper+F1"] {
            assert!(malo.parse::<Hotkey>().is_err(), "{malo:?}");
        }
    }

    #[test]
    fn nombres_y_codigos_unicos() {
        for (i, (name, vk)) in KEYS.iter().enumerate() {
            assert_eq!(Key::from_name(name), Some(Key(i as u8)), "{name}");
            assert_eq!(Key::from_vk(*vk), Some(Key(i as u8)), "{name}");
        }
    }

    #[test]
    fn no_deja_robar_letras_sueltas() {
        assert!(!"W".parse::<Hotkey>().unwrap().is_safe());
        assert!(!"Shift+W".parse::<Hotkey>().unwrap().is_safe());
        assert!(!"F".parse::<Hotkey>().unwrap().is_safe());
        assert!("F8".parse::<Hotkey>().unwrap().is_safe());
        assert!("Alt+W".parse::<Hotkey>().unwrap().is_safe());
    }
}
