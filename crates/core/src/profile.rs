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
    /// Con qué forma se guardó: ver [`Profile::parse`].
    pub format: u32,
    pub id: String,
    pub name: String,
    pub emblem: Emblem,
    pub capture: Capture,
    pub shots: Shots,
    pub audio: Audio,
    pub controls: Controls,
    pub look: Look,
    pub motion: Motion,
    pub hotkeys: Hotkeys,
    pub alerts: Alerts,
    pub storage: Storage,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            format: Self::FORMAT,
            id: "principal".into(),
            name: T::ProfileMain.s().into(),
            emblem: Emblem::default(),
            capture: Capture::default(),
            shots: Shots::default(),
            audio: Audio::default(),
            controls: Controls::default(),
            look: Look::default(),
            motion: Motion::default(),
            hotkeys: Hotkeys::default(),
            alerts: Alerts::default(),
            storage: Storage::default(),
        }
    }
}

impl Profile {
    /// Las versiones 0.1 y 0.2 no lo apuntaban.
    const FORMAT: u32 = 3;

    /// Lee un perfil. Los de versiones anteriores se ponen al día.
    pub fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let mut saved: toml::Table = toml::from_str(text)?;
        let old = !saved.contains_key("format");
        if let Some(audio) = saved.get_mut("audio").and_then(toml::Value::as_table_mut) {
            Audio::modernize(audio);
            if old {
                Audio::open_up(audio);
            }
        }
        if old && let Some(keys) = saved.get_mut("hotkeys").and_then(toml::Value::as_table_mut) {
            Hotkeys::make_room(keys);
        }
        let mut profile: Self = saved.try_into()?;
        profile.format = Self::FORMAT;
        Ok(profile)
    }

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
        self.controls.scale = finite(self.controls.scale, 1.0)
            .clamp(*Controls::SCALE.start(), *Controls::SCALE.end());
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
    /// Con el juego en segundo plano, seguir con su última imagen y el sonido.
    pub behind: bool,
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
            behind: true,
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
    pub fn buffer_bytes(&self, width: u32, height: u32, videos: u32, audio_kbps: u32) -> u64 {
        let video = u64::from(self.bitrate(width, height)) * u64::from(videos);
        let bits = video + u64::from(audio_kbps) * 1_000;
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

/// Las capturas de pantalla.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shots {
    /// También cuando no hay ningún juego delante: entonces sale la pantalla entera.
    pub anywhere: bool,
}

/// Lo que se oye en los clips. Cada cosa tiene su interruptor, y lo que se apaga no
/// se oye aunque suene.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Audio {
    pub game: bool,
    pub game_volume: f32,
    /// Los programas que no están en `apps`.
    pub others: bool,
    pub others_volume: f32,
    pub mic: bool,
    /// Identificador del dispositivo; vacío es el predeterminado del sistema.
    pub mic_device: String,
    pub mic_volume: f32,
    /// Cada cosa en su pista, además de la primera, que las lleva todas juntas.
    pub separate: bool,
    pub kbps: u32,
    /// Programas con interruptor propio.
    pub apps: Vec<AppSound>,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            game: true,
            game_volume: 1.0,
            // Quien no toca nada espera oír también sus llamadas.
            others: true,
            others_volume: 1.0,
            mic: true,
            mic_device: String::new(),
            mic_volume: 1.0,
            separate: false,
            kbps: 160,
            apps: Vec::new(),
        }
    }
}

/// Un programa que puede oírse en los clips, como el de las llamadas.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSound {
    /// Su ejecutable, en minúsculas. Sin la ruta, que cambia al actualizarse.
    pub exe: String,
    pub name: String,
    pub on: bool,
    pub volume: f32,
}

impl Default for AppSound {
    fn default() -> Self {
        Self { exe: String::new(), name: String::new(), on: true, volume: 1.0 }
    }
}

impl AppSound {
    pub fn new(exe: &str, name: &str) -> Self {
        let mut app = Self { exe: exe.into(), name: name.into(), ..Self::default() };
        app.sanitize();
        app
    }

    fn sanitize(&mut self) {
        let file = self.exe.rsplit(['/', '\\']).next().unwrap_or_default();
        self.exe = file.trim().to_lowercase();
        self.name = self.name.trim().chars().take(40).collect();
        if self.name.is_empty() {
            self.name = self.exe.trim_end_matches(".exe").to_owned();
        }
        self.volume = finite(self.volume, 1.0).clamp(0.0, 2.0);
    }
}

/// Algo que se oye en los clips.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Voice {
    Game,
    Mic,
    /// El programa con este ejecutable.
    App(String),
    /// Todos los demás.
    Others,
}

impl Audio {
    /// Los únicos caudales que acepta el codificador AAC de Windows.
    pub const KBPS: [u32; 4] = [96, 128, 160, 192];
    /// Los micrófonos de los portátiles suelen quedarse cortos.
    pub const MAX_MIC: f32 = 3.0;
    /// Pistas de sonido de un archivo, contando la que las junta todas.
    pub const MAX_TRACKS: usize = 7;
    const MAX_APPS: usize = 24;

    /// Antes había que elegir entre el juego, que se guardaba como «game», y todo el
    /// equipo, «system». Con todo el equipo se oían también los programas apagados.
    fn modernize(saved: &mut toml::Table) {
        let Some(toml::Value::String(old)) = saved.get("game").cloned() else { return };
        saved.insert("game".into(), (old != "off").into());
        if old != "system" {
            return;
        }
        let volume = saved.get("game_volume").cloned().unwrap_or(1.0.into());
        saved.insert("others".into(), true.into());
        saved.insert("others_volume".into(), volume.clone());
        let apps = saved.get_mut("apps").and_then(toml::Value::as_array_mut);
        for app in apps.into_iter().flatten().filter_map(toml::Value::as_table_mut) {
            app.insert("on".into(), true.into());
            app.insert("volume".into(), volume.clone());
        }
    }

    /// Hasta la 0.2, de los demás programas solo se oía lo que se eligiera, y mucha gente
    /// descubría tarde que sus llamadas no estaban. A quien no eligió nada se le enciende
    /// todo; a quien sí, se le respeta.
    fn open_up(saved: &mut toml::Table) {
        let apps = saved.get("apps").and_then(toml::Value::as_array);
        if apps.is_none_or(Vec::is_empty) {
            saved.insert("others".into(), true.into());
        }
    }

    fn sanitize(&mut self) {
        self.game_volume = finite(self.game_volume, 1.0).clamp(0.0, 2.0);
        self.others_volume = finite(self.others_volume, 1.0).clamp(0.0, 2.0);
        self.mic_volume = finite(self.mic_volume, 1.0).clamp(0.0, Self::MAX_MIC);
        self.kbps =
            *Self::KBPS.iter().min_by_key(|k| k.abs_diff(self.kbps)).unwrap_or(&Self::KBPS[2]);
        self.apps.iter_mut().for_each(AppSound::sanitize);
        let mut seen = Vec::new();
        self.apps.retain(|app| {
            let new = !app.exe.is_empty() && !seen.contains(&app.exe);
            seen.push(app.exe.clone());
            new
        });
        self.apps.truncate(Self::MAX_APPS);
    }

    /// Los programas encendidos.
    pub fn apps_on(&self) -> impl Iterator<Item = &AppSound> {
        self.apps.iter().filter(|app| app.on)
    }

    /// Los que no se tienen que oír aunque se oigan todos los demás.
    pub fn apps_off(&self) -> impl Iterator<Item = &AppSound> {
        self.apps.iter().filter(|app| !app.on)
    }

    /// Si un programa se oye, tenga o no interruptor propio.
    pub fn hears(&self, exe: &str) -> bool {
        self.apps.iter().find(|app| app.exe == exe).map_or(self.others, |app| app.on)
    }

    /// Le pone su propio interruptor.
    pub fn set_app(&mut self, exe: &str, name: &str, on: bool) {
        let mut new = AppSound::new(exe, name);
        match self.apps.iter_mut().find(|app| app.exe == new.exe) {
            Some(known) => known.on = on,
            None => {
                new.on = on;
                self.apps.push(new);
            }
        }
    }

    /// Si se oye todo lo que suena en el equipo y a un mismo volumen. Entonces no
    /// hace falta escuchar cada cosa por su lado. `game` si hay un juego en marcha.
    pub fn is_whole(&self, game: bool) -> bool {
        let same = |on: bool, volume: f32| on && volume == self.others_volume;
        self.others
            && !self.separate
            && (!game || same(self.game, self.game_volume))
            && self.apps.iter().all(|app| same(app.on, app.volume))
    }

    /// Lo que se oye según lo que se esté grabando. En el escritorio no hay un juego: su
    /// interruptor vale para todo lo que suene y no tenga uno propio.
    pub fn now(&self, desktop: bool) -> Self {
        if !desktop {
            return self.clone();
        }
        Self { game: false, others: self.game, others_volume: self.game_volume, ..self.clone() }
    }

    /// Todo lo que se oye, en el orden en que va en el archivo.
    pub fn voices(&self) -> Vec<Voice> {
        let game = self.game.then_some(Voice::Game);
        let mic = self.mic.then_some(Voice::Mic);
        let apps = self.apps_on().map(|app| Voice::App(app.exe.clone()));
        let others = self.others.then_some(Voice::Others);
        game.into_iter().chain(mic).chain(apps).chain(others).collect()
    }

    /// Pistas que tendrá el archivo. Por separado va una más, la primera, con
    /// todo junto: casi ningún reproductor hace sonar las demás.
    pub fn tracks(&self) -> usize {
        match self.voices().len() {
            n if n < 2 || !self.separate => n.min(1),
            n => (n + 1).min(Self::MAX_TRACKS),
        }
    }

    /// Caudal total contando las pistas que se van a grabar.
    pub fn total_kbps(&self) -> u32 {
        self.kbps * self.tracks() as u32
    }
}

/// Las teclas, el ratón o el mando, dibujados en el clip según se usan.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Controls {
    pub show: bool,
    /// Cada vez se guardan dos clips iguales: uno con los controles y otro sin ellos.
    pub both: bool,
    pub board: Board,
    pub mouse: bool,
    /// Mientras se juega con un mando, enseñarlo en lugar del teclado.
    pub pad: bool,
    pub corner: Corner,
    /// 1 es el tamaño normal.
    pub scale: f32,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            show: false,
            both: false,
            board: Board::Small,
            mouse: true,
            pad: true,
            corner: Corner::BottomLeft,
            scale: 1.0,
        }
    }
}

impl Controls {
    pub const SCALE: std::ops::RangeInclusive<f32> = 0.6..=1.6;

    /// Hay algo elegido que dibujar.
    pub fn any(&self) -> bool {
        self.show && (self.board != Board::None || self.mouse || self.pad)
    }

    /// Hacen falta dos vídeos: uno con ellos y otro sin nada.
    pub fn twice(&self) -> bool {
        self.both && self.any()
    }

    pub fn videos(&self) -> u32 {
        1 + u32::from(self.twice())
    }
}

/// Qué teclas se enseñan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Board {
    None,
    /// Las que usa casi cualquier juego.
    #[default]
    Small,
    /// La mitad izquierda del teclado.
    Half,
    /// Flechas y las cuatro de alrededor de la Z.
    Arrows,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub color: ColorSource,
    /// Qué colores se ponen cuando no hay carátula de la que sacarlos.
    pub spare: Spare,
    /// Colores propios, para el modo fijo y para cuando no hay carátula.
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
            spare: Spare::Eclipse,
            ground: CoverColors::TOTALITY.ground,
            accent: CoverColors::TOTALITY.accent,
            base: Base::Dusk,
            tint: 0.85,
            scale: 1.0,
        }
    }
}

impl Look {
    /// Colores que tocan ahora mismo, según el modo y el juego en curso. `last` son los de
    /// la última carátula que se vio.
    pub fn colors(
        &self,
        game: Option<CoverColors>,
        last: Option<CoverColors>,
        system: Option<Rgb>,
    ) -> CoverColors {
        match self.color {
            ColorSource::Cover => game.unwrap_or_else(|| match self.spare {
                Spare::Eclipse => CoverColors::TOTALITY,
                Spare::Own => self.own(),
                Spare::Last => last.unwrap_or(CoverColors::TOTALITY),
            }),
            ColorSource::System => system.map_or(CoverColors::TOTALITY, CoverColors::from_single),
            ColorSource::Fixed => self.own(),
        }
    }

    fn own(&self) -> CoverColors {
        CoverColors {
            ground: self.ground,
            accent: self.accent,
            second: self.accent.mix(Rgb::WHITE, 0.6),
        }
    }
}

/// Los colores cuando no hay carátula.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Spare {
    /// Los de Eklypse.
    #[default]
    Eclipse,
    /// Los elegidos por el usuario.
    Own,
    /// Se quedan los de la última carátula que se haya visto.
    Last,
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
    #[serde(with = "maybe")]
    pub save: Option<Hotkey>,
    #[serde(with = "maybe")]
    pub pause: Option<Hotkey>,
    #[serde(with = "maybe")]
    pub record: Option<Hotkey>,
    #[serde(with = "maybe")]
    pub open: Option<Hotkey>,
    /// Captura de pantalla.
    #[serde(with = "maybe")]
    pub shot: Option<Hotkey>,
}

/// Un atajo quitado se guarda como texto vacío. TOML no sabe decir «ninguno», y si
/// faltara se volvería a poner el de siempre.
mod maybe {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::hotkey::Hotkey;

    pub fn serialize<S: Serializer>(key: &Option<Hotkey>, out: S) -> Result<S::Ok, S::Error> {
        match key {
            Some(key) => out.collect_str(key),
            None => out.serialize_str(""),
        }
    }

    /// Uno que no se entienda no estropea el resto del perfil.
    pub fn deserialize<'de, D: Deserializer<'de>>(input: D) -> Result<Option<Hotkey>, D::Error> {
        Ok(Option::<String>::deserialize(input)?.and_then(|text| text.parse().ok()))
    }
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            save: Hotkey::new(false, true, false, "F8"),
            pause: None,
            record: Hotkey::new(false, true, false, "F7"),
            open: None,
            shot: Hotkey::new(false, true, false, "F6"),
        }
    }
}

impl Hotkeys {
    pub fn all(&self) -> [Option<Hotkey>; 5] {
        [self.save, self.pause, self.record, self.open, self.shot]
    }

    /// El atajo de las capturas es nuevo: si alguien ya usaba esas teclas para otra cosa,
    /// se queda sin ninguno.
    fn make_room(saved: &mut toml::Table) {
        let new = Self::default().shot;
        let taken = saved.values().filter_map(|v| v.as_str()?.parse::<Hotkey>().ok());
        if taken.into_iter().any(|key| Some(key) == new) {
            saved.insert("shot".into(), "".into());
        }
    }

    fn drop_unsafe(&mut self) {
        let all =
            [&mut self.save, &mut self.pause, &mut self.record, &mut self.open, &mut self.shot];
        for slot in all {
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
    fn programas_que_se_oyen() {
        let mut audio = Audio {
            apps: vec![
                AppSound::new(r"C:\Programas\Llamadas.EXE", "Llamadas"),
                AppSound { on: false, ..AppSound::new("musica.exe", "") },
                AppSound::new("llamadas.exe", "Repetido"),
                AppSound::default(),
            ],
            ..Audio::default()
        };
        audio.sanitize();
        let names: Vec<_> = audio.apps.iter().map(|a| (&*a.exe, &*a.name)).collect();
        assert_eq!(names, [("llamadas.exe", "Llamadas"), ("musica.exe", "musica")]);
        let calls = Voice::App("llamadas.exe".into());
        audio.others = false;
        assert_eq!(audio.voices(), [Voice::Game, Voice::Mic, calls.clone()]);
        audio.game = false;
        assert_eq!(audio.voices(), [Voice::Mic, calls.clone()]);
        assert!(audio.hears("llamadas.exe") && !audio.hears("otro.exe"));
        // Lo apagado no se oye ni siquiera con todo lo demás.
        audio.others = true;
        assert_eq!(audio.voices(), [Voice::Mic, calls, Voice::Others]);
        assert!(audio.hears("otro.exe") && !audio.hears("musica.exe"));
        audio.set_app("Musica.exe", "Música", true);
        audio.set_app("otro.exe", "Otro", false);
        let on: Vec<_> = audio.apps.iter().map(|a| (&*a.exe, a.on)).collect();
        assert_eq!(on, [("llamadas.exe", true), ("musica.exe", true), ("otro.exe", false)]);
        let text = toml::to_string_pretty(&audio).unwrap();
        assert_eq!(toml::from_str::<Audio>(&text).unwrap(), audio);
    }

    #[test]
    fn en_el_escritorio_el_primer_interruptor_es_el_equipo() {
        let music = AppSound { on: false, ..AppSound::new("musica.exe", "Música") };
        let audio = Audio { game_volume: 0.5, apps: vec![music], ..Audio::default() };
        let whole = audio.now(true);
        assert_eq!(whole.voices(), [Voice::Mic, Voice::Others]);
        assert_eq!(whole.others_volume, 0.5);
        assert!(whole.hears("otro.exe") && !whole.hears("musica.exe"));
        let quiet = Audio { game: false, others: true, ..audio }.now(true);
        assert_eq!(quiet.voices(), [Voice::Mic]);
    }

    #[test]
    fn cuando_basta_con_escuchar_los_altavoces() {
        let calls = AppSound::new("llamadas.exe", "Llamadas");
        let mut audio = Audio { others: true, apps: vec![calls], ..Audio::default() };
        assert!(audio.is_whole(true));
        audio.mic_volume = 2.0;
        assert!(audio.is_whole(true), "el micrófono va siempre aparte");
        audio.game_volume = 0.5;
        assert!(!audio.is_whole(true) && audio.is_whole(false), "sin juego da igual el suyo");
        audio.game_volume = 1.0;
        for change in [
            |a: &mut Audio| a.others = false,
            |a: &mut Audio| a.game = false,
            |a: &mut Audio| a.separate = true,
            |a: &mut Audio| a.apps[0].on = false,
            |a: &mut Audio| a.apps[0].volume = 0.3,
        ] {
            let mut other = audio.clone();
            change(&mut other);
            assert!(!other.is_whole(true), "{other:?}");
        }
    }

    #[test]
    fn a_quien_no_eligio_nada_se_le_oye_todo() {
        let read = |text: &str| Profile::parse(text).unwrap();
        let old = read("[audio]\ngame = true\nothers = false\nmic = false\napps = []\n");
        assert!(old.audio.others && !old.audio.mic);
        let chosen = read("[audio]\nothers = false\n[[audio.apps]]\nexe = \"a.exe\"\non = true\n");
        assert!(!chosen.audio.others, "este sí eligió");
        // Lo que se cambie a partir de ahora ya no se toca.
        let mut new = old;
        new.audio.others = false;
        assert_eq!(read(&toml::to_string_pretty(&new).unwrap()), new);
    }

    #[test]
    fn los_atajos_quitados_siguen_quitados() {
        let mut profile = Profile::default();
        (profile.hotkeys.save, profile.hotkeys.shot) = (None, None);
        let text = toml::to_string_pretty(&profile).unwrap();
        assert_eq!(Profile::parse(&text).unwrap().hotkeys, profile.hotkeys);
        // El nuevo no le quita las teclas a nadie.
        let old = Profile::parse("[hotkeys]\nsave = \"Alt+F6\"\n").unwrap();
        assert_eq!((old.hotkeys.save, old.hotkeys.shot), ("Alt+F6".parse().ok(), None));
        let old = Profile::parse("[hotkeys]\nsave = \"Alt+F8\"\n").unwrap();
        assert_eq!(old.hotkeys.shot, Hotkeys::default().shot);
    }

    #[test]
    fn colores_sin_caratula() {
        let blue = CoverColors::from_single(Rgb(20, 80, 200));
        let mut look = Look { accent: Rgb(255, 0, 0), ..Look::default() };
        assert_eq!(look.colors(None, Some(blue), None), CoverColors::TOTALITY);
        look.spare = Spare::Last;
        assert_eq!(look.colors(None, Some(blue), None), blue);
        assert_eq!(look.colors(None, None, None), CoverColors::TOTALITY);
        look.spare = Spare::Own;
        assert_eq!(look.colors(None, Some(blue), None).accent, Rgb(255, 0, 0));
        assert_eq!(look.colors(Some(blue), None, None), blue, "la carátula manda");
    }

    #[test]
    fn los_perfiles_de_la_version_anterior_suenan_igual() {
        let read = |text: &str| Profile::parse(&format!("format = 2\n{text}")).unwrap().audio;
        assert_eq!(read("[audio]\nmic = false\n"), Audio { mic: false, ..Audio::default() });
        assert_eq!(read("[audio]\ngame = \"game\"\n"), Audio::default());
        assert!(!read("[audio]\ngame = \"off\"\n").game);
        // Con «system» se oía todo a la vez, dijera lo que dijera cada interruptor.
        let all = read(
            "[audio]\ngame = \"system\"\ngame_volume = 0.5\n\
             [[audio.apps]]\nexe = \"llamadas.exe\"\non = false\nvolume = 1.5\n",
        );
        assert!(all.game && all.others && all.apps[0].on && all.is_whole(true));
        assert_eq!((all.game_volume, all.others_volume), (0.5, 0.5));
        let profile = Profile { audio: all, ..Profile::default() };
        let text = toml::to_string_pretty(&profile).unwrap();
        assert_eq!(Profile::parse(&text).unwrap(), profile, "y ya se guarda como los nuevos");
        assert!(Profile::parse("esto = [no es toml").is_err());
    }

    #[test]
    fn pistas_de_sonido() {
        let app = |i: usize| AppSound::new(&format!("{i}.exe"), "");
        let mut audio = Audio { mic: false, others: false, ..Audio::default() };
        assert_eq!((audio.tracks(), audio.total_kbps()), (1, 160));
        audio.separate = true;
        assert_eq!(audio.tracks(), 1, "una sola cosa no hace falta separarla");
        audio.mic = true;
        assert_eq!((audio.tracks(), audio.total_kbps()), (3, 480));
        audio.apps = (0..10).map(app).collect();
        assert_eq!(audio.tracks(), Audio::MAX_TRACKS);
        audio.separate = false;
        assert_eq!(audio.tracks(), 1);
        audio = Audio { game: false, mic: false, others: false, ..Audio::default() };
        assert_eq!((audio.tracks(), audio.total_kbps()), (0, 0));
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
        let small = capture.buffer_bytes(1920, 1080, 1, 160);
        assert!((50_000_000..60_000_000).contains(&small), "{small}");
        assert!(!capture.uses_disk(small));
        capture.seconds = 600;
        assert!(capture.uses_disk(capture.buffer_bytes(1920, 1080, 1, 160)));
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
