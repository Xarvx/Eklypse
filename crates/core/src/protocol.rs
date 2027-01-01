//! Mensajes entre los tres procesos de Eklypse.
//!
//! El proceso central siempre está vivo y apenas ocupa memoria. Lanza el
//! grabador solo mientras hay un juego, y la ventana solo mientras está
//! abierta. Hablan en JSON por líneas a través de la entrada y salida estándar
//! del hijo: funciona igual en Windows y en Linux, y ningún otro programa puede
//! colarse en la conversación.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::color::Rgb;
use crate::game::Game;
use crate::i18n::{Lang, T};
use crate::palette::CoverColors;
use crate::profile::{Audio, Capture, Codec, Controls, Profile};
use crate::settings::Settings;

/// De la ventana al proceso central.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Request {
    SaveClip,
    /// Hacer una captura de pantalla.
    TakeShot,
    /// Se ha visto una carátula con estos colores.
    Seen(CoverColors),
    /// Cambiarse por la versión que se acaba de descargar y volver a abrir.
    Update,
    /// Pausar o reanudar la captura.
    SetPaused(bool),
    /// Empezar o terminar una grabación larga.
    SetRecording(bool),
    /// Grabar todo el escritorio o solo el juego, hasta que se cierre Eklypse.
    SetDesktop(bool),
    PutProfile(Box<Profile>),
    DeleteProfile(String),
    ActivateProfile(String),
    PutSettings(Box<Settings>),
    /// Volver a buscar juegos instalados.
    Rescan,
    /// Enseñar el aviso flotante de prueba.
    PreviewAlert,
    /// Soltar los atajos globales mientras se elige uno nuevo.
    SuspendHotkeys(bool),
    Quit,
}

/// Del proceso central a la ventana.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Event {
    Snapshot(Box<Snapshot>),
    Status(Box<Status>),
    Saved(Box<SavedClip>),
    Notice(Notice),
    /// Han pedido abrir la ventana y ya lo estaba: traerla al frente.
    Focus,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub settings: Settings,
    pub profiles: Vec<Profile>,
    pub games: Vec<Game>,
    pub status: Status,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// No hay ningún juego abierto.
    #[default]
    Idle,
    /// Hay juego y se está preparando la captura.
    Starting,
    Capturing,
    /// Pausa pedida por el usuario.
    Paused,
    /// El juego está en segundo plano.
    Away,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    pub phase: Phase,
    pub game: Option<Game>,
    /// Se está grabando todo el escritorio.
    pub desktop: bool,
    /// Proceso del juego, 0 si no hay.
    pub pid: u32,
    /// Duración pedida para los clips.
    pub capacity: u32,
    pub buffer: BufferStatus,
    pub video: Option<VideoInfo>,
    /// Motivo cuando la fase es [`Phase::Failed`].
    pub problem: Option<Problem>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BufferStatus {
    /// Segundos que se podrían guardar ahora mismo.
    pub seconds: f32,
    pub bytes: u64,
    /// Volumen de cada segundo guardado, del más antiguo al más reciente.
    pub levels: Vec<u8>,
    /// Fotogramas que el codificador no llegó a aceptar.
    pub dropped: u32,
    /// Segundos de grabación larga, si hay una en marcha.
    pub recording: Option<f32>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: Codec,
    /// Nombre del codificador, para que se sepa qué chip trabaja.
    pub encoder: String,
    pub on_disk: bool,
}

/// Fallos que la ventana sabe explicar. El detalle técnico va al registro.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Problem {
    NoEncoder,
    CaptureDenied,
    DiskFull,
    FolderUnavailable,
    NothingToSave,
    HotkeyTaken,
    /// Windows tiene cerrado el micrófono a las aplicaciones de escritorio.
    MicDenied,
    /// La tarjeta gráfica no sabe poner nada encima del vídeo.
    NoControls,
    /// No se puede codificar un segundo vídeo a la vez.
    NoTwin,
    /// No hay un juego delante del que hacer una captura de pantalla.
    NoShot,
    /// La versión nueva no ha podido ocupar su sitio.
    NoUpdate,
    NotSupported,
    Unexpected,
}

impl Problem {
    /// Qué ha pasado y qué se puede hacer.
    pub fn explain(self) -> (&'static str, &'static str) {
        let (what, fix) = match self {
            Self::NoEncoder => (T::ProblemNoEncoder, T::ProblemNoEncoderHint),
            Self::CaptureDenied => (T::ProblemDenied, T::ProblemDeniedHint),
            Self::DiskFull => (T::ProblemDisk, T::ProblemDiskHint),
            Self::FolderUnavailable => (T::ProblemFolder, T::ProblemFolderHint),
            Self::NothingToSave => (T::ProblemNothing, T::ProblemNothingHint),
            Self::HotkeyTaken => (T::ProblemHotkey, T::ProblemHotkeyHint),
            Self::MicDenied => (T::ProblemMic, T::ProblemMicHint),
            Self::NoControls => (T::ProblemControls, T::ProblemControlsHint),
            Self::NoTwin => (T::ProblemTwin, T::ProblemTwinHint),
            Self::NoShot => (T::ProblemShot, T::ProblemShotHint),
            Self::NoUpdate => (T::ProblemUpdate, T::ProblemUpdateHint),
            Self::NotSupported => (T::ProblemSupport, T::ProblemSupportHint),
            Self::Unexpected => (T::ProblemUnexpected, T::ProblemUnexpectedHint),
        };
        (what.s(), fix.s())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Notice {
    Problem(Problem),
    /// Atajos que ya tiene cogidos otro programa.
    HotkeysTaken(Vec<String>),
    ProfileActivated(String),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SavedClip {
    pub path: PathBuf,
    pub game: String,
    pub seconds: f32,
    pub bytes: u64,
    /// Es una grabación larga, no un clip del búfer.
    pub recording: bool,
    /// Es una captura de pantalla.
    #[serde(default)]
    pub shot: bool,
    /// El mismo clip con los controles dibujados, si se guardan los dos.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<PathBuf>,
}

/// Del proceso central al grabador.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Order {
    Start(Box<Job>),
    /// Hay un juego delante o ha dejado de haberlo. Sin él se para la captura, salvo que
    /// se esté grabando todo el escritorio.
    Foreground(bool),
    Paused(bool),
    Save,
    Record(bool),
    /// Hay una ventana mirando: mandar el estado cada segundo.
    Watch(bool),
    Stop,
}

/// Todo lo que el grabador necesita saber para trabajar.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    /// Identificador nativo de la ventana del juego.
    pub window: u64,
    pub pid: u32,
    pub game_id: String,
    pub game: String,
    pub profile: String,
    /// Idioma de lo que se escribe en el archivo.
    pub lang: Lang,
    pub capture: Capture,
    pub audio: Audio,
    pub controls: Controls,
    /// De qué color se encienden los controles.
    pub accent: Rgb,
    pub folder: PathBuf,
    pub template: String,
    /// Carpeta para miniaturas y para el búfer en disco.
    pub cache: PathBuf,
}

impl Job {
    /// Sin ventana ni proceso, lo que se graba es el escritorio entero.
    pub fn is_desktop(&self) -> bool {
        self.window == 0 && self.pid == 0
    }
}

/// Encargo de una captura de pantalla, para un proceso que nace y muere con ella.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Shot {
    /// Ventana del juego. Cero es la pantalla entera.
    pub window: u64,
    pub game_id: String,
    pub game: String,
    pub profile: String,
    pub folder: PathBuf,
    pub template: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ShotReply {
    Saved(Box<SavedClip>),
    Failed(Problem),
}

/// Del grabador al proceso central.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Report {
    Live(VideoInfo),
    Buffer(BufferStatus),
    /// Ha empezado o terminado una grabación larga.
    Recording(bool),
    Saved(Box<SavedClip>),
    /// No ha impedido seguir capturando.
    Trouble(Problem),
    /// La captura no puede continuar.
    Failed(Problem),
}

/// Escribe un mensaje y lo empuja: el otro lado lo espera ya.
pub fn send<T: Serialize>(out: &mut impl Write, message: &T) -> io::Result<()> {
    let mut line = serde_json::to_vec(message)?;
    line.push(b'\n');
    out.write_all(&line)?;
    out.flush()
}

/// Mensajes hasta que se cierre la tubería. Las líneas que no se entienden se
/// saltan: puede ser una versión más nueva hablando de algo que aún no existe.
pub fn receive<T: DeserializeOwned>(input: impl BufRead) -> impl Iterator<Item = T> {
    input.lines().map_while(Result::ok).filter_map(|line| serde_json::from_str(&line).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mensajes_por_lineas() {
        let sent = vec![
            Request::SaveClip,
            Request::PutProfile(Box::default()),
            Request::ActivateProfile("a\nb".into()),
            Request::Quit,
        ];
        let mut wire = Vec::new();
        for message in &sent {
            send(&mut wire, message).unwrap();
        }
        assert_eq!(wire.iter().filter(|b| **b == b'\n').count(), sent.len());
        assert_eq!(receive::<Request>(wire.as_slice()).collect::<Vec<_>>(), sent);
    }

    #[test]
    fn lo_desconocido_se_ignora() {
        let wire = b"basura\n{\"DelFuturo\":1}\n\"Quit\"\n";
        assert_eq!(receive::<Request>(wire.as_slice()).collect::<Vec<_>>(), [Request::Quit]);
    }

    #[test]
    fn el_estado_viaja_entero() {
        let event = Event::Snapshot(Box::default());
        let mut wire = Vec::new();
        send(&mut wire, &event).unwrap();
        assert_eq!(receive::<Event>(wire.as_slice()).next(), Some(event));
    }
}
