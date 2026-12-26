//! Perfiles locales: identidad, captura, sonido, aspecto y atajos.
//!
//! Un perfil es una carpeta con un `profile.toml` legible y, si se quiere, una
//! imagen. No hay cuentas ni servidores: copiar la carpeta es exportarlo.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::hotkey::Hotkey;
use crate::i18n::T;
use crate::palette::CoverColors;
use crate::theme::Base;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub emblem: Emblem,
    pub capture: Capture,
    pub audio: Audio,
    pub look: Look,
    pub motion: Motion,
    pub hotkeys: Hotkeys,
    pub alerts: Alerts,
    pub storage: Storage,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            id: "principal".into(),
            name: T::ProfileMain.s().into(),
            emblem: Emblem::default(),
            capture: Capture::default(),
            audio: Audio::default(),
            look: Look::default(),
            motion: Motion::default(),
            hotkeys: Hotkeys::default(),
            alerts: Alerts::default(),
            storage: Storage::default(),
        }
    }
}

impl Profile {
    /// Deja cada valor dentro de lo que el programa soporta. Los TOML se pueden
    /// editar a mano, así que no se confía en ellos.
    pub fn sanitize(&mut self) {
        self.name = self.name.trim().chars().take(40).collect();
        if self.name.is_empty() {
            self.name = T::ProfileNameless.s().into();
        }
        self.emblem.sanitize();
        self.capture.sanitize();
        self.audio.sanitize();
        self.look.tint = finite(self.look.tint, 0.85).clamp(0.0, 1.0);
        self.look.scale = finite(self.look.scale, 1.0).clamp(0.8, 1.5);
        self.motion.speed = finite(self.motion.speed, 1.0).clamp(0.5, 2.0);
        self.alerts.volume = finite(self.alerts.volume, 0.4).clamp(0.0, 1.0);
        self.storage.template = self.storage.template.chars().take(120).collect();
        if self.storage.template.trim().is_empty() {
            self.storage.template = Storage::default().template;
        }
        self.hotkeys.drop_unsafe();
    }
}

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// El emblema de un perfil es su propio eclipse, o una imagen si se prefiere.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Emblem {
    /// Cuánto tapa la luna: 0 es eclipse total, 1 la luna ya se ha ido.
    pub phase: f32,
    /// Por dónde se aparta la luna, en grados.
    pub angle: f32,
    /// Número de rayos de la corona.
    pub rays: u8,
    pub color: Rgb,
    /// Usa `emblem.png` de la carpeta del perfil en lugar del dibujo.
    pub image: bool,
}

impl Default for Emblem {
    fn default() -> Self {
        Self {
            phase: 0.22,
            angle: 315.0,
            rays: 24,
            color: CoverColors::TOTALITY.accent,
            image: false,
        }
    }
}

impl Emblem {
    pub const MAX_RAYS: u8 = 48;

    fn sanitize(&mut self) {
        self.phase = finite(self.phase, 0.22).clamp(0.0, 1.0);
        self.angle = finite(self.angle, 315.0).rem_euclid(360.0);
        self.rays = self.rays.min(Self::MAX_RAYS);
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capture {
    /// Empezar a guardar en cuanto se detecta un juego.
    pub automatic: bool,
    /// Duración del clip.
    pub seconds: u32,
    pub resolution: Resolution,
    pub fps: u32,
    pub codec: Codec,
    pub quality: Quality,
    /// Solo con [`Quality::Custom`].
    pub custom_mbps: u32,
    pub timing: Timing,
    pub method: Method,
    pub cursor: bool,
    pub buffer: Buffer,
}

impl Default for Capture {
    fn default() -> Self {
        Self {
            automatic: true,
            seconds: 30,
            resolution: Resolution::Source,
            fps: 60,
            codec: Codec::H264,
            quality: Quality::Balanced,
            custom_mbps: 16,
            timing: Timing::Constant,
            method: Method::Auto,
            cursor: true,
            buffer: Buffer::Auto,
        }
    }
}

impl Capture {
    pub const SECONDS: std::ops::RangeInclusive<u32> = 5..=600;
    pub const FPS: [u32; 4] = [30, 60, 90, 120];
    /// Por encima de esto, `Buffer::Auto` pasa del modo RAM al modo disco.
    pub const AUTO_MEMORY_LIMIT: u64 = 384 * 1024 * 1024;

    fn sanitize(&mut self) {
        self.seconds = self.seconds.clamp(*Self::SECONDS.start(), *Self::SECONDS.end());
        self.fps = self.fps.clamp(15, 240);
        self.custom_mbps = self.custom_mbps.clamp(1, 150);
    }

    /// Bits por segundo para una salida concreta. Crece menos que linealmente
    /// con los píxeles y los fps, porque los fotogramas se parecen más entre sí.
    pub fn bitrate(&self, width: u32, height: u32) -> u32 {
        let base = match self.quality {
            Quality::Custom => return self.custom_mbps * 1_000_000,
            Quality::Light => 8.0,
            Quality::Balanced => 14.0,
            Quality::High => 24.0,
        };
        let area = f64::from(width) * f64::from(height) / (1920.0 * 1080.0);
        let rate = f64::from(self.fps) / 60.0;
        let codec = match self.codec {
            Codec::H264 => 1.0,
            Codec::Hevc => 0.65,
        };
        let mbps = base * area.powf(0.8) * rate.powf(0.7) * codec;
        (mbps * 1_000_000.0).clamp(1_000_000.0, 150_000_000.0) as u32
    }

    /// Tamaño estimado del búfer con estos ajustes, en bytes.
    pub fn buffer_bytes(&self, width: u32, height: u32, audio_kbps: u32) -> u64 {
        let bits = u64::from(self.bitrate(width, height)) + u64::from(audio_kbps) * 1_000;
        // Se guarda algo más de lo pedido para poder cortar en un fotograma clave.
        bits / 8 * u64::from(self.seconds + 1)
    }

    pub fn uses_disk(&self, estimated: u64) -> bool {
        match self.buffer {
            Buffer::Memory => false,
            Buffer::Disk => true,
            Buffer::Auto => estimated > Self::AUTO_MEMORY_LIMIT,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Resolution {
    /// La misma del juego.
    #[default]
    Source,
    P1440,
    P1080,
    P720,
}

impl Resolution {
    /// Tamaño de salida: nunca amplía, conserva la proporción y es par.
    pub fn fit(self, width: u32, height: u32) -> (u32, u32) {
        let limit = match self {
            Self::Source => height,
            Self::P1440 => 1440,
            Self::P1080 => 1080,
            Self::P720 => 720,
        };
        let (w, h) = if height > limit && height > 0 {
            let w = u64::from(width) * u64::from(limit) / u64::from(height);
            (w as u32, limit)
        } else {
            (width, height)
        };
        ((w & !1).max(2), (h & !1).max(2))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Codec {
    /// Se reproduce en todas partes.
    #[default]
    H264,
    /// Un tercio menos de memoria con la misma calidad; menos compatible.
    Hevc,
}

impl Codec {
    pub const fn label(self) -> &'static str {
        match self {
            Self::H264 => "H.264",
            Self::Hevc => "HEVC",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    Light,
    #[default]
    Balanced,
    High,
    Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Timing {
    /// Ritmo fijo: lo que esperan los editores de vídeo.
    #[default]
    Constant,
    /// Solo se codifica cuando hay imagen nueva: gasta menos.
    Variable,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Method {
    /// Ventana si el sistema permite ocultar el borde amarillo; si no, pantalla.
    #[default]
    Auto,
    /// Duplicación de escritorio (DXGI).
    Screen,
    /// Windows Graphics Capture.
    Window,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Buffer {
    #[default]
    Auto,
    Memory,
    Disk,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub game: GameAudio,
    pub game_volume: f32,
    pub mic: bool,
    /// Identificador del dispositivo; vacío es el predeterminado del sistema.
    pub mic_device: String,
    pub mic_volume: f32,
    /// Una pista para el juego y otra para la voz, en lugar de mezclarlas.
    pub separate: bool,
    pub kbps: u32,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            game: GameAudio::Game,
            game_volume: 1.0,
            mic: false,
            mic_device: String::new(),
            mic_volume: 1.0,
            separate: false,
            kbps: 160,
        }
    }
}

impl Audio {
    /// Los únicos caudales que acepta el codificador AAC de Windows.
    pub const KBPS: [u32; 4] = [96, 128, 160, 192];

    fn sanitize(&mut self) {
        self.game_volume = finite(self.game_volume, 1.0).clamp(0.0, 2.0);
        self.mic_volume = finite(self.mic_volume, 1.0).clamp(0.0, 2.0);
        self.kbps =
            *Self::KBPS.iter().min_by_key(|k| k.abs_diff(self.kbps)).unwrap_or(&Self::KBPS[2]);
    }

    /// Caudal total contando las pistas que se van a grabar.
    pub fn total_kbps(&self) -> u32 {
        let game = self.game != GameAudio::Off;
        let tracks = match (game, self.mic) {
            (false, false) => 0,
            (true, true) if self.separate => 2,
            _ => 1,
        };
        self.kbps * tracks
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GameAudio {
    /// Solo el proceso del juego: ni Discord ni la música.
    #[default]
    Game,
    /// Todo lo que suena en el equipo.
    System,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub color: ColorSource,
    /// Colores para el modo fijo.
    pub ground: Rgb,
    pub accent: Rgb,
    pub base: Base,
    /// Cuánto se impregna el fondo del color, de 0 a 1.
    pub tint: f32,
    /// Tamaño de la interfaz.
    pub scale: f32,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            color: ColorSource::Cover,
            ground: CoverColors::TOTALITY.ground,
            accent: CoverColors::TOTALITY.accent,
            base: Base::Dusk,
            tint: 0.85,
            scale: 1.0,
        }
    }
}

impl Look {
    /// Colores que tocan ahora mismo, según el modo y el juego en curso.
    pub fn colors(&self, game: Option<CoverColors>, system: Option<Rgb>) -> CoverColors {
        match self.color {
            ColorSource::Cover => game.unwrap_or(CoverColors::TOTALITY),
            ColorSource::System => system.map_or(CoverColors::TOTALITY, CoverColors::from_single),
            ColorSource::Fixed => CoverColors {
                ground: self.ground,
                accent: self.accent,
                second: self.accent.mix(Rgb::WHITE, 0.6),
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ColorSource {
    /// Dinámico: sale de la carátula del juego.
    #[default]
    Cover,
    /// Siempre los mismos colores.
    Fixed,
    /// El color de énfasis de Windows.
    System,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Motion {
    pub enabled: bool,
    /// Multiplicador: 2 va al doble de rápido.
    pub speed: f32,
    /// Controles, menús y cambio de página.
    pub interface: bool,
    /// La luna tapando el juego y el anillo desenrollándose al guardar.
    pub eclipse: bool,
    /// Fundido al cambiar de colores.
    pub color: bool,
    /// Apagarlas si Windows tiene desactivadas las animaciones.
    pub follow_system: bool,
}

impl Default for Motion {
    fn default() -> Self {
        Self {
            enabled: true,
            speed: 1.0,
            interface: true,
            eclipse: true,
            color: true,
            follow_system: true,
        }
    }
}

/// Familias de animación que se pueden apagar por separado.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MotionKind {
    Interface,
    Eclipse,
    Color,
}

impl Motion {
    /// Segundos que debe durar una animación de `base` segundos. Cero significa
    /// aplicar el cambio de golpe.
    pub fn seconds(&self, kind: MotionKind, base: f32, system_allows: bool) -> f32 {
        let on = match kind {
            MotionKind::Interface => self.interface,
            MotionKind::Eclipse => self.eclipse,
            MotionKind::Color => self.color,
        };
        if !self.enabled || !on || (self.follow_system && !system_allows) {
            return 0.0;
        }
        base / self.speed.clamp(0.5, 2.0)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub save: Option<Hotkey>,
    pub pause: Option<Hotkey>,
    pub record: Option<Hotkey>,
    pub open: Option<Hotkey>,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            save: Hotkey::new(false, true, false, "F8"),
            pause: None,
            record: Hotkey::new(false, true, false, "F7"),
            open: None,
        }
    }
}

impl Hotkeys {
    pub fn all(&self) -> [Option<Hotkey>; 4] {
        [self.save, self.pause, self.record, self.open]
    }

    fn drop_unsafe(&mut self) {
        for slot in [&mut self.save, &mut self.pause, &mut self.record, &mut self.open] {
            if slot.is_some_and(|h| !h.is_safe()) {
                *slot = None;
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Alerts {
    /// Aviso flotante sobre el juego. Nunca aparece en los clips.
    pub overlay: bool,
    pub corner: Corner,
    pub sound: bool,
    pub volume: f32,
}

impl Default for Alerts {
    fn default() -> Self {
        Self { overlay: true, corner: Corner::TopRight, sound: true, volume: 0.4 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    TopLeft,
    #[default]
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Storage {
    /// Sin valor: la carpeta «Eklypse» dentro de Vídeos.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// Una subcarpeta por juego.
    pub by_game: bool,
    /// Admite `{game}`, `{date}`, `{time}` y `{profile}`.
    pub template: String,
}

impl Default for Storage {
    fn default() -> Self {
        Self { folder: None, by_game: true, template: "{game} {date} {time}".into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_ida_y_vuelta() {
        let profile = Profile::default();
        let text = toml::to_string_pretty(&profile).unwrap();
        assert_eq!(toml::from_str::<Profile>(&text).unwrap(), profile);
    }

    #[test]
    fn un_toml_incompleto_se_completa_con_valores_por_defecto() {
        let profile: Profile =
            toml::from_str("name = \"Competitivo\"\n[capture]\nfps = 120\n").unwrap();
        assert_eq!(profile.name, "Competitivo");
        assert_eq!(profile.capture.fps, 120);
        assert_eq!(profile.capture.seconds, 30);
        assert_eq!(profile.audio, Audio::default());
    }

    #[test]
    fn valores_absurdos_se_corrigen() {
        let mut profile = Profile { name: "   ".into(), ..Profile::default() };
        profile.capture.seconds = 999_999;
        profile.capture.fps = 0;
        profile.audio.kbps = 1_000;
        profile.audio.mic_volume = f32::NAN;
        profile.look.tint = f32::INFINITY;
        profile.motion.speed = -3.0;
        profile.emblem.angle = -90.0;
        profile.hotkeys.save = "W".parse().ok();
        profile.sanitize();
        assert!(!profile.name.is_empty());
        assert_eq!(profile.capture.seconds, 600);
        assert_eq!(profile.capture.fps, 15);
        assert_eq!(profile.audio.kbps, 192);
        assert_eq!(profile.audio.mic_volume, 1.0);
        assert_eq!(profile.look.tint, 0.85);
        assert_eq!(profile.motion.speed, 0.5);
        assert_eq!(profile.emblem.angle, 270.0);
        assert_eq!(profile.hotkeys.save, None);
    }

    #[test]
    fn la_resolucion_nunca_amplia_y_siempre_es_par() {
        assert_eq!(Resolution::Source.fit(1920, 1080), (1920, 1080));
        assert_eq!(Resolution::P720.fit(1920, 1080), (1280, 720));
        assert_eq!(Resolution::P1080.fit(3440, 1440), (2580, 1080));
        assert_eq!(Resolution::P1080.fit(1280, 720), (1280, 720));
        assert_eq!(Resolution::Source.fit(1367, 769), (1366, 768));
        assert_eq!(Resolution::Source.fit(0, 0), (2, 2));
    }

    #[test]
    fn el_caudal_es_razonable() {
        let mut capture = Capture::default();
        assert_eq!(capture.bitrate(1920, 1080), 14_000_000);
        assert!(capture.bitrate(1280, 720) < 8_000_000);
        assert!(capture.bitrate(3840, 2160) < 45_000_000);
        capture.codec = Codec::Hevc;
        assert_eq!(capture.bitrate(1920, 1080), 9_100_000);
        capture.quality = Quality::Custom;
        capture.custom_mbps = 50;
        assert_eq!(capture.bitrate(1920, 1080), 50_000_000);
    }

    #[test]
    fn el_bufer_automatico_pasa_a_disco_si_es_enorme() {
        let mut capture = Capture::default();
        let small = capture.buffer_bytes(1920, 1080, 160);
        assert!((50_000_000..60_000_000).contains(&small), "{small}");
        assert!(!capture.uses_disk(small));
        capture.seconds = 600;
        assert!(capture.uses_disk(capture.buffer_bytes(1920, 1080, 160)));
        capture.buffer = Buffer::Memory;
        assert!(!capture.uses_disk(u64::MAX));
    }

    #[test]
    fn las_animaciones_se_apagan_por_familias() {
        let mut motion = Motion::default();
        assert_eq!(motion.seconds(MotionKind::Eclipse, 0.8, true), 0.8);
        assert_eq!(motion.seconds(MotionKind::Eclipse, 0.8, false), 0.0);
        motion.follow_system = false;
        motion.speed = 2.0;
        assert_eq!(motion.seconds(MotionKind::Eclipse, 0.8, false), 0.4);
        motion.eclipse = false;
        assert_eq!(motion.seconds(MotionKind::Eclipse, 0.8, true), 0.0);
        assert_eq!(motion.seconds(MotionKind::Color, 0.6, true), 0.3);
        motion.enabled = false;
        assert_eq!(motion.seconds(MotionKind::Color, 0.6, true), 0.0);
    }
}
