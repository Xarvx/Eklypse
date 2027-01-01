//! Textos en español e inglés.
//!
//! Son constantes dentro del ejecutable: sin archivos que cargar, y si falta una
//! traducción no compila.

use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Es,
    En,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

impl Lang {
    pub fn current() -> Self {
        if CURRENT.load(Ordering::Relaxed) == 1 { Self::En } else { Self::Es }
    }

    pub fn set(self) {
        CURRENT.store(self as u8, Ordering::Relaxed);
    }

    /// A partir de un código como `es-MX` o `en_US.UTF-8`.
    pub fn from_locale(locale: &str) -> Self {
        let base = locale.split(['-', '_', '.']).next().unwrap_or_default();
        // El español también cubre idiomas cercanos mejor que el inglés.
        if ["es", "ca", "gl", "eu"].iter().any(|l| base.eq_ignore_ascii_case(l)) {
            Self::Es
        } else {
            Self::En
        }
    }
}

macro_rules! texts {
    ($($key:ident = $es:literal, $en:literal;)*) => {
        /// Clave de un texto de la interfaz.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum T { $($key),* }

        impl T {
            pub const fn get(self, lang: Lang) -> &'static str {
                match lang {
                    Lang::Es => match self { $(Self::$key => $es),* },
                    Lang::En => match self { $(Self::$key => $en),* },
                }
            }

            #[cfg(test)]
            const ALL: &'static [Self] = &[$(Self::$key),*];
        }
    };
}

impl T {
    /// Texto en el idioma activo.
    pub fn s(self) -> &'static str {
        self.get(Lang::current())
    }

    /// Texto con huecos `{}` rellenados en orden.
    pub fn with(self, values: &[&dyn std::fmt::Display]) -> String {
        use std::fmt::Write;
        let mut parts = self.s().split("{}");
        let mut out = parts.next().unwrap_or_default().to_owned();
        for (part, value) in parts.zip(values) {
            let _ = write!(out, "{value}{part}");
        }
        out
    }
}

texts! {
    Today = "Hoy", "Today";
    Yesterday = "Ayer", "Yesterday";
    MonthsShort = "ene feb mar abr may jun jul ago sep oct nov dic",
        "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";

    // El escritorio, donde iría el nombre de un juego: en los clips y en su carpeta.
    Desktop = "Escritorio", "Desktop";

    // Bandeja del sistema y avisos sobre el juego.
    TrayOpen = "Abrir Eklypse", "Open Eklypse";
    TraySave = "Guardar clip", "Save clip";
    TrayPause = "Pausar", "Pause";
    TrayResume = "Reanudar", "Resume";
    TrayRecord = "Empezar a grabar", "Start recording";
    TrayRecordStop = "Terminar la grabación", "Stop recording";
    TrayDesktop = "Grabar todo el escritorio", "Record the whole desktop";
    TrayQuit = "Salir", "Quit";
    TipIdle = "Eklypse: esperando un juego", "Eklypse: waiting for a game";
    TipCapturing = "Eklypse: capturando {}", "Eklypse: capturing {}";
    TipPaused = "Eklypse: en pausa", "Eklypse: paused";
    AlertReady = "Capturando", "Capturing";
    AlertReadyHint = "{} guarda los últimos {}", "{} saves the last {}";
    AlertSaved = "Clip guardado", "Clip saved";
    AlertRecorded = "Grabación guardada", "Recording saved";
    AlertClipOf = "{} de {}", "{} of {}";
    AlertClipTwice = "{} de {}, con y sin controles", "{} of {}, with and without controls";
    ClipWithControls = "con controles", "with controls";
    AlertPaused = "Captura en pausa", "Capture paused";
    AlertResumed = "Captura reanudada", "Capture resumed";
    AlertRecording = "Grabando", "Recording";
    AlertPreview = "Así se verá el aviso", "This is what the alert looks like";
    AlertPreviewHint = "No aparece en los clips", "It never shows up in clips";

    // Problemas.
    ProblemNoEncoder = "La tarjeta gráfica no puede codificar vídeo",
        "The graphics card can't encode video";
    ProblemNoEncoderHint = "Actualiza su controlador o cambia el formato a H.264",
        "Update its driver or switch the format to H.264";
    ProblemDenied = "Windows no deja capturar este juego", "Windows won't let us capture this game";
    ProblemDeniedHint = "Prueba el modo ventana sin bordes", "Try borderless window mode";
    ProblemDisk = "No queda espacio en el disco", "The disk is full";
    ProblemDiskHint = "Libera espacio o elige otra carpeta", "Free some space or pick another folder";
    ProblemFolder = "No se puede escribir en la carpeta de clips", "Can't write to the clips folder";
    ProblemFolderHint = "Elige otra en Ajustes", "Pick another one in Settings";
    ProblemNothing = "Todavía no hay nada que guardar", "There's nothing to save yet";
    ProblemNothingHint = "Abre un juego y espera unos segundos",
        "Open a game and wait a few seconds";
    ProblemHotkey = "Otro programa ya usa ese atajo", "Another program already uses that shortcut";
    ProblemHotkeyHint = "Elige otro en Ajustes", "Pick another one in Settings";
    ProblemSupport = "La captura aún no funciona en este sistema",
        "Capture doesn't work on this system yet";
    ProblemSupportHint = "De momento solo está lista en Windows", "For now it's only ready on Windows";
    ProblemControls = "Los controles no se pueden dibujar", "The controls can't be drawn";
    ProblemControlsHint =
        "La tarjeta gráfica no sabe ponerlos encima del vídeo. Los clips salen sin ellos.",
        "The graphics card can't place them over the video. Clips come out without them.";
    ProblemTwin = "Solo se puede guardar un clip", "Only one clip can be saved";
    ProblemTwinHint =
        "La tarjeta gráfica no admite otro vídeo a la vez. Se guarda el que lleva los controles.",
        "The graphics card won't take a second video. You get the one with the controls.";
    ProblemMic = "Windows no deja usar el micrófono", "Windows won't let us use the microphone";
    ProblemMicHint =
        "Permite el acceso a las aplicaciones de escritorio en Configuración, Privacidad, Micrófono",
        "Allow desktop apps in Settings, Privacy, Microphone";
    ProblemUnexpected = "Algo ha fallado al capturar", "Something went wrong while capturing";
    ProblemUnexpectedHint = "Los detalles están en el registro", "The details are in the log";

    // Palabras sueltas.
    Yes = "Sí", "Yes";
    No = "No", "No";
    Auto = "Automático", "Automatic";
    Dismiss = "Entendido", "Got it";
    Advanced = "Para afinar", "Fine tuning";
    Images = "Imágenes", "Images";
    Programs = "Programas", "Programs";

    // Pistas de sonido de los clips, tal como las enseñan los editores.
    TrackMix = "Mezcla", "Mix";
    TrackGame = "Juego", "Game";
    TrackSystem = "Equipo", "Computer";
    TrackMic = "Micrófono", "Microphone";
    TrackOthers = "Otros programas", "Other programs";

    // Barra de título.
    NavHome = "Inicio", "Home";
    NavClips = "Clips", "Clips";
    NavGames = "Juegos", "Games";
    NavSettings = "Ajustes", "Settings";
    ProfilesManage = "Ver los perfiles", "Manage profiles";
    Credits = "Créditos", "Credits";

    // Inicio.
    HomeWaiting = "Esperando un juego", "Waiting for a game";
    HomeWaitingHint = "La captura empieza sola en cuanto abras uno",
        "Capture starts on its own as soon as you open one";
    HomeAddGame = "Ver los juegos detectados", "See detected games";
    HomeReady = "listos para guardar", "ready to save";
    HomeSeen = "Se ve", "Picture";
    HomeSeenGame = "El juego", "The game";
    HomeSeenGameTip = "Solo sale el juego, aunque cambies de ventana",
        "Only the game shows, even if you switch windows";
    HomeSeenDesktop = "Todo el escritorio", "The whole desktop";
    HomeSeenDesktopTip = "Sale todo lo que haya en tu pantalla principal",
        "Everything on your main screen shows";
    HomeSeenNow = "Hasta que cierres Eklypse", "Until you quit Eklypse";
    HomeSeenKeep = "Dejarlo así siempre", "Always keep it this way";
    HomeDesktopTold = "Se graba todo el escritorio", "Recording the whole desktop";
    HomeDesktopToldHint = "En los clips saldrá lo que haya en la pantalla, también tus mensajes",
        "Clips will show whatever is on screen, your messages too";
    HomeHeard = "Se oye", "Sound";
    HomeHeardComputer = "El equipo", "The computer";
    HomeHeardGame = "El juego", "The game";
    HomeHeardMic = "Mi voz", "My voice";
    HomeHeardOthers = "Todo lo demás", "Everything else";
    HomeHeardOn = "Púlsalo para que no se oiga en los clips", "Click to keep it out of your clips";
    HomeHeardOff = "Púlsalo para que se oiga en los clips", "Click to hear it in your clips";
    HomeHeardAdd = "Elegir más programas", "Choose more programs";
    HomeHeardMore = "Volumen y micrófono", "Volume and microphone";
    HomeRecent = "Últimos clips", "Latest clips";
    HomeAll = "Ver todos", "See all";
    HomeEmpty = "Cuando pase algo bueno, pulsa {} y aparecerá aquí",
        "When something good happens, press {} and it will show up here";
    HomeEmptyNoKey = "Elige un atajo en Ajustes para guardar tu primer clip",
        "Pick a shortcut in Settings to save your first clip";
    StateStarting = "Preparando la captura", "Getting capture ready";
    StatePaused = "En pausa. No se está capturando nada", "Paused. Nothing is being captured";
    StateBehind = "El juego está en segundo plano. Se guardan su última imagen y el sonido",
        "The game is in the background. Its last frame and the sound are being kept";
    StateAway = "El juego está en segundo plano. La captura sigue al volver",
        "The game is in the background. Capture resumes when you return";
    StateRecording = "Grabando desde hace {}", "Recording for {}";
    VideoLine = "{}×{} a {} fps en {}, {}", "{}×{} at {} fps in {}, {}";
    VideoInMemory = "{} de memoria", "{} of memory";
    VideoOnDisk = "{} en disco", "{} on disk";
    VideoDropped = "Imágenes perdidas: {}", "Dropped frames: {}";

    // Clips.
    ClipsAll = "Todos", "All";
    ClipsFavorites = "Favoritos", "Favorites";
    ClipsEveryGame = "Todos los juegos", "All games";
    ClipsFolder = "Abrir la carpeta", "Open folder";
    ClipsNoFolder = "La carpeta todavía no existe", "The folder doesn't exist yet";
    ClipsNoFolderHint = "Se creará con el primer clip", "It's created with your first clip";
    ClipsCount = "{} clips, {}", "{} clips, {}";
    ClipsCountOne = "{} clip, {}", "{} clip, {}";
    ClipsEmpty = "Aún no hay clips", "No clips yet";
    ClipsNoMatch = "Ningún clip coincide", "No clips match";
    ClipsNoMatchHint = "Prueba a quitar algún filtro", "Try removing a filter";
    ClipOpen = "Abrir", "Open";
    ClipStar = "Favorito", "Favorite";
    ClipUnstar = "Quitar de favoritos", "Remove from favorites";
    ClipCopy = "Copiar para pegarlo en un chat", "Copy to paste in a chat";
    ClipReveal = "Ver en la carpeta", "Show in folder";
    ClipTrash = "Mover a la papelera", "Move to recycle bin";
    ClipCopied = "Clip copiado", "Clip copied";
    ClipCopiedHint = "Pégalo donde quieras con Ctrl+V", "Paste it anywhere with Ctrl+V";
    ClipCopyFailed = "No se pudo copiar el clip", "Couldn't copy the clip";
    ClipTrashFailed = "No se pudo mover a la papelera", "Couldn't move it to the recycle bin";

    // Editor.
    EditorBack = "Volver", "Back";
    EditorPlayTip = "Reproducir o pausar (espacio)", "Play or pause (space)";
    EditorHint = "Arrastra los extremos para recortar", "Drag the ends to trim";
    EditorKeeps = "Quedan {} s", "{} s left";
    EditorSave = "Guardar", "Save";
    EditorSaveTip = "Este clip se queda con los cambios. El completo se aparta, por si lo necesitas",
        "This clip keeps the changes. The full one is set aside in case you need it";
    EditorSaveTipBin = "Este clip se queda con los cambios. El completo va a la papelera de Windows",
        "This clip keeps the changes. The full one goes to the Windows recycle bin";
    EditorCopy = "Guardar una copia", "Save a copy";
    EditorCopyTip = "Los cambios van a un clip nuevo. Este se queda como está",
        "The changes go to a new clip. This one stays as it is";
    EditorCutting = "Guardando", "Saving";
    EditorBefore = "antes", "before";
    EditorSuffix = "recorte", "trim";
    EditorSaved = "Clip guardado", "Clip saved";
    EditorSavedFull = "Si te falta algo, aquí mismo puedes recuperar el completo",
        "If something's missing, you can bring the full one back from here";
    EditorSavedBin = "El completo está en la papelera de Windows", "The full one is in the Windows recycle bin";
    EditorCopied = "Copia guardada", "Copy saved";
    EditorCopiedHint = "El clip original sigue en su sitio", "The original clip is still there";
    EditorFailed = "No se pudo guardar el clip", "Couldn't save the clip";
    EditorRecover = "Recuperar el clip completo", "Bring back the full clip";
    EditorRecoverDays = "Se borra en {} días", "Deleted in {} days";
    EditorRecoverDay = "Se borra hoy o mañana", "Deleted today or tomorrow";
    EditorRecoverRestart = "Se borra al reiniciar Eklypse", "Deleted when Eklypse restarts";
    EditorRecovered = "Clip completo recuperado", "Full clip is back";
    EditorRecoveredHint = "El recorte sigue marcado. Mueve los extremos y guárdalo otra vez",
        "Your trim is still marked. Move the ends and save it again";
    EditorRecoveredCopy = "Está en Clips, junto al recorte", "It's in Clips, next to the trim";
    EditorRecoverFailed = "No se pudo recuperar el clip completo", "Couldn't bring back the full clip";

    // Volumen.
    VolumeListen = "Volumen al verlo (flechas arriba y abajo). No cambia el clip",
        "Playback volume (up and down arrows). Doesn't change the clip";
    VolumeMute = "Silenciar (M)", "Mute (M)";
    VolumeClip = "Sonido del clip", "Clip sound";
    VolumeHint = "Lo oyes al momento, y se queda en el clip al guardarlo",
        "You hear it right away, and saving keeps it in the clip";
    VolumeWhole = "Todo el clip", "Whole clip";
    VolumeTracks = "Ajustar cada pista", "Adjust each track";
    VolumeOneTrack = "Este clip lleva todo el sonido en una sola pista",
        "This clip has all its sound on one track";
    VolumeSplit = "Separar las pistas en los próximos clips", "Use separate tracks in new clips";
    VolumeReset = "Dejarlo como estaba", "Reset";
    VolumeOff = "Una pista a cero se quita del clip", "A track at zero is removed from the clip";
    EditorRenameFailed = "No se pudo cambiar el nombre", "Couldn't rename the clip";
    EditorFacts = "{}, {}×{}, {}", "{}, {}×{}, {}";
    EditorNoHevc = "Windows necesita su extensión de vídeo HEVC para verlo aquí. Recortar sí funciona.",
        "Windows needs its HEVC video extension to play it here. Trimming still works.";
    EditorNoPlay = "Este clip no se puede reproducir aquí. Recortar sí funciona.",
        "This clip can't be played here. Trimming still works.";
    EditorOutside = "Abrir con otro programa", "Open with another program";

    // Juegos.
    GamesSearch = "Buscar un juego", "Search games";
    GamesAdd = "Añadir un juego", "Add a game";
    GamesRescan = "Volver a buscar", "Scan again";
    GamesEmpty = "No se ha encontrado ningún juego", "No games found";
    GamesEmptyHint = "Abre uno y se reconocerá solo, o añádelo a mano",
        "Open one and it will be recognized, or add it yourself";
    GamesNoMatch = "Ningún juego se llama así", "No game has that name";
    GamesNoMatchHint = "Prueba con menos letras", "Try fewer letters";
    GameName = "Nombre", "Name";
    GameCapture = "Capturar al abrirlo", "Capture when it opens";
    GameAsProfile = "Como el perfil", "Same as profile";
    GameLength = "Duración del clip", "Clip length";
    GameLengthProfile = "La del perfil ({})", "Same as profile ({})";
    GameProfile = "Perfil que se activa", "Profile to switch to";
    GameProfileNone = "Seguir con el que haya", "Keep the current one";
    GameLook = "Carátula y colores", "Cover and colors";
    GameCover = "Elegir carátula", "Choose cover";
    GameLookReset = "Volver a los originales", "Back to the original";
    GameCoverFailed = "No se pudo usar esa imagen", "Couldn't use that image";
    GameCoverFailedHint = "Prueba con un JPG, PNG o WebP", "Try a JPG, PNG or WebP";
    GameRemove = "Quitar de la lista", "Remove from list";

    // Perfiles.
    ProfileMain = "Principal", "Main";
    ProfileNameless = "Sin nombre", "Unnamed";
    ProfileInUse = "En uso", "In use";
    ProfileFacts = "Clips de {} a {} fps", "{} clips at {} fps";
    ProfileNew = "Nuevo perfil", "New profile";
    ProfileNewName = "Perfil nuevo", "New profile";
    ProfileCopyName = "{} (copia)", "{} (copy)";
    ProfileName = "Nombre del perfil", "Profile name";
    ProfileUse = "Usar este perfil", "Use this profile";
    ProfileTune = "Cambiar sus ajustes", "Change its settings";
    ProfileDuplicate = "Duplicar", "Duplicate";
    ProfileDelete = "Eliminar", "Delete";
    ProfileDeleteSure = "Pulsa otra vez para eliminarlo", "Press again to delete it";
    Emblem = "Emblema", "Emblem";
    EmblemDrag = "Arrastra la luna", "Drag the moon";
    EmblemColor = "Color", "Color";
    EmblemRays = "Rayos", "Rays";
    EmblemRaysHint = "Con cero queda solo el eclipse", "At zero only the eclipse is left";
    EmblemMoon = "Luna", "Moon";
    EmblemMoonHint = "También puedes arrastrarla en el dibujo", "You can also drag it on the drawing";
    EmblemImage = "Usar una imagen", "Use an image";
    EmblemImageHint = "Se recorta en círculo y se queda en este equipo",
        "It's cropped to a circle and stays on this computer";
    EmblemPick = "Elegir imagen", "Choose image";

    // Ajustes.
    TabCapture = "Captura", "Capture";
    TabSound = "Sonido", "Sound";
    TabControls = "Controles", "Controls";
    TabKeys = "Atajos", "Shortcuts";
    TabAlerts = "Avisos", "Alerts";
    TabLook = "Aspecto", "Look";
    TabMotion = "Movimiento", "Motion";
    TabStorage = "Guardado", "Saving";
    GenRecover = "Guardar el clip completo al recortar", "Keep the full clip when trimming";
    GenRecoverHint = "Por si se te va la mano. Espera en una carpeta aparte y se borra solo. Apagado, va directo a la papelera de Windows",
        "In case you cut too much. It waits in a separate folder and is deleted on its own. When off, it goes straight to the Windows recycle bin";
    GenRecoverFor = "Se guarda", "Keep it for";
    KeepRestart = "Hasta reiniciar", "Until restart";
    KeepDay = "1 día", "1 day";
    KeepWeek = "7 días", "7 days";
    KeepMonth = "30 días", "30 days";
    TabGeneral = "General", "General";
    SettingsOfProfile = "Estos ajustes son del perfil {}", "These settings belong to {}";
    SettingsOther = "Elegir otro", "Choose another";

    CapLength = "Duración del clip", "Clip length";
    CapLengthHint = "Lo que se guarda hacia atrás al pulsar el atajo",
        "How far back the shortcut saves";
    CapAuto = "Empezar al abrir un juego", "Start when a game opens";
    CapAutoHint = "Si lo apagas, tendrás que reanudar la captura cada vez",
        "When off, you'll need to resume capture each time";
    CapQuality = "Calidad", "Quality";
    CapQualityHint = "Más calidad ocupa más memoria, no gasta más procesador",
        "Higher quality takes more memory, not more CPU";
    QualityLight = "Ligera", "Light";
    QualityBalanced = "Media", "Medium";
    QualityHigh = "Alta", "High";
    QualityCustom = "A medida", "Custom";
    CapBitrate = "Caudal", "Bitrate";
    CapSize = "Tamaño", "Size";
    CapSizeHint = "Nunca se amplía la imagen del juego", "The game's image is never upscaled";
    SizeSource = "El del juego", "Same as game";
    CapFps = "Imágenes por segundo", "Frames per second";
    CapBuffer = "Dónde esperan los últimos segundos", "Where the last seconds wait";
    CapCostMemory = "Unos {} de memoria a {}×{}", "About {} of memory at {}×{}";
    CapCostDisk = "Unos {} de disco a {}×{}", "About {} of disk at {}×{}";
    BufferMemory = "Memoria", "Memory";
    BufferDisk = "Disco", "Disk";
    CapCodec = "Formato", "Format";
    CapCodecHint = "HEVC ocupa un tercio menos, pero hay programas que no lo abren",
        "HEVC takes a third less space, but some programs can't open it";
    CapTiming = "Ritmo", "Pacing";
    CapTimingHint = "Ahorrando, las imágenes repetidas no se graban. Algún editor lo lleva mal",
        "Saving skips repeated frames. Some editors dislike it";
    TimingFixed = "Fijo", "Fixed";
    TimingSaving = "Ahorrando", "Saving";
    CapMethod = "Qué se captura", "What is captured";
    CapMethodHint = "Cambia a pantalla si un juego sale en negro",
        "Switch to screen if a game comes out black";
    MethodScreen = "Pantalla", "Screen";
    MethodWindow = "Ventana", "Window";
    CapCursor = "Mostrar el cursor", "Show the cursor";
    CapBehind = "Seguir con el juego en segundo plano", "Keep going in the background";
    CapBehindHint = "El vídeo se queda en la última imagen del juego, sin enseñar otras ventanas, y el sonido sigue. Si no estás grabando, ocupa como mucho la mitad del clip",
        "The video holds the game's last frame, without showing other windows, and sound goes on. Unless you're recording, it takes up to half the clip";
    GameBehind = "Juego en segundo plano", "Game in the background";

    SoundList = "Qué se oye en los clips", "What you hear in clips";
    SoundListHint = "Lo que enciendas se oye. Lo que apagues no, aunque esté sonando",
        "What's on is heard. What's off isn't, even if it's playing";
    SoundOthers = "Todo lo demás", "Everything else";
    SoundOthersHint = "Cualquier otro programa que suene", "Any other program that plays sound";
    SoundVolume = "Volumen", "Volume";
    SoundGame = "El juego", "The game";
    SoundComputer = "El equipo", "The computer";
    SoundComputerHint = "Todo lo que suene y no esté en esta lista",
        "Anything that plays sound and isn't on this list";
    SoundPlaying = "Sonando ahora", "Playing now";
    SoundOpen = "Abierto", "Open";
    SoundClosed = "Cerrado", "Closed";
    SoundClosedOn = "Cerrado. Se oirá en cuanto lo abras",
        "Closed. It will be heard as soon as you open it";
    SoundForget = "Quitar de la lista", "Remove from the list";
    SoundMissing = "¿Falta algún programa?", "Missing a program?";
    SoundMissingHint = "Los que suenan salen aquí solos. Los demás se añaden a mano",
        "The ones playing show up on their own. Add the rest by hand";
    SoundAdd = "Añadir", "Add";
    SoundBrowse = "Buscar en el equipo", "Browse this computer";
    SoundVoice = "Tu voz", "Your voice";
    SoundMic = "Micrófono", "Microphone";
    SoundMicHint = "Solo se escucha mientras hay captura", "It only listens while capturing";
    SoundMicDevice = "Dispositivo", "Device";
    SoundMicDefault = "El predeterminado de Windows", "Windows default";
    SoundMicMissing = "No está conectado", "Not connected";
    SoundMicNow = "Ahora, {}", "Right now, {}";
    SoundMicWireless = "Los auriculares Bluetooth suenan peor mientras se usa su micrófono",
        "Bluetooth headphones sound worse while their microphone is in use";
    SoundTry = "Comprobar que se te oye", "Check that you can be heard";
    SoundTryHint = "Escucha unos segundos sin grabar nada",
        "Listens for a few seconds without recording anything";
    SoundTryStart = "Probar", "Test";
    SoundTryStop = "Parar", "Stop";
    SoundTrySpeak = "Di algo", "Say something";
    SoundTryGood = "Se te oye bien", "You sound good";
    SoundTryLow = "Se te oye flojo. Sube el volumen", "You sound quiet. Turn up the volume";
    SoundTryNothing = "No llega nada. Puede que esté silenciado",
        "Nothing is coming in. It may be muted";
    SoundTryFailed = "No se puede escuchar ese micrófono", "Can't listen to that microphone";
    SoundTryFailedHint = "Mira que esté conectado y que Windows lo permita en Configuración › Privacidad",
        "Check that it's connected and allowed in Windows Settings › Privacy";
    SoundFile = "En el archivo", "In the file";
    SoundSplit = "Cada cosa en su pista", "Each source on its own track";
    SoundSplitHint = "Además de la mezcla. Sirve para bajar o quitar algo al editar",
        "On top of the mix, so you can lower or remove something when editing";
    SoundQuality = "Calidad del sonido", "Sound quality";

    CtrlShow = "Enseñar los controles en los clips", "Show your controls in clips";
    CtrlShowHint = "Se dibujan en el vídeo y se encienden según los usas. En tu pantalla no sale nada",
        "They're drawn on the video and light up as you use them. Nothing shows on your screen";
    CtrlBoth = "Guardar también el clip limpio", "Save the clean clip too";
    CtrlBothHint = "Cada vez tendrás dos: uno con los controles y otro sin ellos. Gasta más mientras juegas",
        "You get two each time: one with the controls and one without. Uses more while you play";
    CtrlBoard = "Teclado", "Keyboard";
    CtrlBoardHint = "Las letras son las de tu teclado", "The letters match your keyboard";
    BoardSmall = "Básico", "Basic";
    BoardHalf = "Medio", "Half";
    BoardArrows = "Flechas", "Arrows";
    CtrlMouse = "Ratón", "Mouse";
    CtrlMouseHint = "Los botones, la rueda y hacia dónde lo mueves",
        "Its buttons, the wheel and which way you move it";
    CtrlPad = "Mando", "Controller";
    CtrlPadHint = "Sale en lugar del teclado mientras juegues con él. Vale cualquiera compatible con Xbox",
        "Takes the keyboard's place while you play with it. Any Xbox-compatible one works";
    CtrlPadFound = "Conectado. Muévelo para verlo arriba", "Connected. Move it to see it above";
    CtrlTyping = "También se verá lo que escribas dentro del juego, como en el chat. Fuera del vídeo no se guarda qué pulsas",
        "Whatever you type inside the game will show too, such as chat. Your key presses aren't stored anywhere else";
    CtrlDesktop = "Grabando el escritorio, solo se encienden cuando hay un juego delante",
        "While recording the desktop, they only light up when a game is in front";

    KeySaveHint = "Funciona aunque el juego esté a pantalla completa",
        "Works even when the game is full screen";
    KeyRecord = "Empezar o terminar una grabación", "Start or stop a recording";
    KeyRecordHint = "Para partidas enteras, sin límite de tiempo", "For whole matches, with no time limit";
    KeyPause = "Pausar o reanudar", "Pause or resume";
    KeyPauseHint = "En pausa no se captura nada", "Nothing is captured while paused";
    KeyOpenHint = "Trae esta ventana al frente", "Brings this window to the front";
    KeyPress = "Pulsa las teclas", "Press the keys";
    KeyNone = "Sin atajo", "No shortcut";
    KeyClear = "Quitar", "Clear";
    KeyUnsafe = "Añade Ctrl, Alt o usa una tecla F: esa sola no podrías escribirla",
        "Add Ctrl, Alt or use an F key: you couldn't type that one anymore";

    AlertOverlay = "Aviso sobre el juego", "Alert over the game";
    AlertOverlayHint = "Aparece unos segundos y nunca sale en los clips",
        "Shows for a few seconds and never appears in clips";
    Corner = "Esquina", "Corner";
    CornerTopLeft = "Arriba a la izquierda", "Top left";
    CornerTopRight = "Arriba a la derecha", "Top right";
    CornerBottomLeft = "Abajo a la izquierda", "Bottom left";
    CornerBottomRight = "Abajo a la derecha", "Bottom right";
    AlertSound = "Sonido al guardar", "Sound when saving";
    AlertSoundHint = "Dos notas suaves", "Two soft notes";
    AlertVolume = "Volumen", "Volume";
    AlertTry = "Probar el aviso", "Try the alert";

    LookColor = "Colores", "Colors";
    LookCover = "De la carátula", "From the cover";
    LookFixed = "Fijos", "Fixed";
    LookSystem = "De Windows", "From Windows";
    LookCoverHint = "La ventana toma los colores de cada juego", "The window takes on each game's colors";
    LookFixedHint = "Siempre los mismos, juegues a lo que juegues",
        "Always the same, whatever you play";
    LookSystemHint = "El color de énfasis que tengas en Windows", "Your Windows accent color";
    LookGround = "Fondo", "Background";
    LookAccent = "Acento", "Accent";
    LookBase = "Luz", "Light";
    LookBaseHint = "El negro puro apaga los píxeles en pantallas OLED",
        "Pure black turns pixels off on OLED screens";
    BaseDusk = "Crepúsculo", "Dusk";
    BaseBlack = "Negro", "Black";
    BaseDay = "Día", "Day";
    LookTint = "Cuánto se tiñe el fondo", "Background tint";
    LookTintHint = "A cero queda gris neutro", "At zero it stays neutral gray";
    LookScale = "Tamaño de la interfaz", "Interface size";

    MotionOn = "Animaciones", "Animations";
    MotionOnHint = "Sin ellas todo cambia al instante", "Without them everything changes instantly";
    MotionInterface = "Botones y páginas", "Buttons and pages";
    MotionInterfaceHint = "Transiciones cortas al pasar y al pulsar",
        "Short transitions on hover and press";
    MotionEclipse = "Eclipse", "Eclipse";
    MotionEclipseHint = "La luna que pasa al cambiar de juego y la corona que se desenrolla al guardar",
        "The moon crossing when the game changes and the corona unrolling when you save";
    MotionColor = "Cambio de colores", "Color changes";
    MotionColorHint = "Fundido al pasar de un juego a otro", "Fades from one game to the next";
    MotionSpeed = "Velocidad", "Speed";
    MotionSystem = "Hacer caso a Windows", "Follow Windows";
    MotionSystemHint = "Se apagan si Windows tiene las animaciones desactivadas",
        "They turn off when Windows has animations disabled";
    MotionSystemOff = "Windows tiene las animaciones desactivadas, así que ahora no se ven",
        "Windows has animations disabled, so they are off right now";

    StoreFolder = "Carpeta de los clips", "Clips folder";
    StoreChoose = "Cambiar", "Change";
    StoreReset = "Volver a Vídeos", "Back to Videos";
    StoreByGame = "Una carpeta por juego", "One folder per game";
    StoreByGameHint = "Se crea al guardar el primer clip de cada uno",
        "Created with the first clip of each game";
    StoreName = "Nombre de los archivos", "File names";
    StoreNameHint = "Puedes usar {game}, {date}, {time} y {profile}",
        "You can use {game}, {date}, {time} and {profile}";
    StoreExampleGame = "Mi juego", "My game";

    GenLanguage = "Idioma", "Language";
    GenLanguageAuto = "El de Windows", "Same as Windows";
    GenDesktop = "Qué se ve en los clips", "What clips show";
    GenDesktopHint = "En Inicio puedes cambiarlo solo hasta que cierres Eklypse",
        "On Home you can change it just until you quit Eklypse";
    GenAutostart = "Arrancar con Windows", "Start with Windows";
    GenAutostartHint = "Se queda junto al reloj, sin abrir la ventana",
        "It stays by the clock without opening the window";
    GenCovers = "Buscar carátulas en internet", "Look for covers online";
    GenCoversHint = "Se piden a Steam solo las que no estén ya en el equipo",
        "Only the ones missing on this computer are requested from Steam";
    GenFiles = "Archivos de Eklypse", "Eklypse files";
    GenFilesHint = "Perfiles y ajustes en texto. Copiar la carpeta de un perfil es exportarlo",
        "Profiles and settings as text. Copying a profile's folder exports it";
    GenFilesOpen = "Abrir", "Open";
    GenLog = "Registro", "Log";
    GenLogHint = "Se queda en este equipo. Ábrelo si algo falla",
        "It stays on this computer. Open it if something fails";
    GenLogOpen = "Abrir", "Open";
    GenQuit = "Salir del todo", "Quit completely";
    GenQuitHint = "Cerrar esta ventana no detiene la captura",
        "Closing this window doesn't stop capture";

    // Créditos.
    CreditsBy = "Creado por iXarvox, con ayuda de Claude", "Created by iXarvox, with help from Claude";
    CreditsVersion = "Versión {}, licencia MIT", "Version {}, MIT license";
    CreditsSource = "Código fuente", "Source code";
    CreditsLicenses = "Licencias completas", "Full licenses";
    CreditsPieces = "Hecho con", "Made with";
    CreditsRest = "Y Rust, además de las piezas en las que se apoyan. La lista entera va con el código.",
        "And Rust, plus the crates these rely on. The full list ships with the code.";
    CreditsAssets = "Letra e imágenes", "Type and images";
    CreditsFont = "Bahnschrift y Segoe UI, de Microsoft, son las que ya trae Windows.",
        "Bahnschrift and Segoe UI, by Microsoft, are the ones that ship with Windows.";
    CreditsCovers = "Las carátulas pertenecen a sus autores. El logotipo es de Eklypse.",
        "Covers belong to their authors. The logo is Eklypse's own.";
    UseWindow = "La ventana", "The window";
    UseWindows = "Captura, vídeo y sonido", "Capture, video and sound";
    UseImages = "Carátulas y miniaturas", "Covers and thumbnails";
    UseDialogs = "Elegir archivos", "File pickers";
    UseData = "Ajustes y mensajes", "Settings and messages";
    UseDates = "Fechas", "Dates";
    UseFolders = "Carpetas del sistema", "System folders";
    UseErrors = "Registro y errores", "Log and errors";
    UseIcon = "Icono del programa", "Program icon";

    // Capturas de pantalla.
    ShotTake = "Hacer una captura de pantalla", "Take a screenshot";
    ShotSaved = "Captura de pantalla guardada", "Screenshot saved";
    ShotHint = "Guarda una imagen del juego, sin lo que haya alrededor",
        "Saves a picture of the game, without what's around it";
    ShotAnywhere = "Hacer capturas de pantalla siempre", "Take screenshots anywhere";
    ShotAnywhereHint =
        "Sin un juego delante sale la pantalla entera. Apagado, el atajo solo funciona en los juegos",
        "Without a game in front it takes the whole screen. When off, the shortcut only works in games";
    ProblemShot = "No hay ningún juego delante", "There's no game in front";
    ProblemShotHint = "En Ajustes, Atajos, puedes permitir capturas de cualquier cosa",
        "In Settings, Shortcuts, you can allow screenshots of anything";

    // Organizar los clips.
    ClipsSearch = "Buscar por título, juego o carpeta", "Search by title, game or folder";
    ClipsKindAll = "Clips y capturas", "Clips and screenshots";
    ClipsKindVideo = "Solo clips", "Only clips";
    ClipsKindShot = "Solo capturas", "Only screenshots";
    ClipsAnyDate = "Cualquier fecha", "Any date";
    ClipsToday = "De hoy", "Today";
    ClipsWeek = "Últimos 7 días", "Last 7 days";
    ClipsMonth = "Últimos 30 días", "Last 30 days";
    ClipsYear = "Este año", "This year";
    SortRecent = "Más recientes", "Newest first";
    SortOldest = "Más antiguos", "Oldest first";
    SortLongest = "Más largos", "Longest first";
    SortHeaviest = "Los que más ocupan", "Largest first";
    SortTitle = "Por título", "By title";
    ClipsClear = "Quitar filtros", "Clear filters";
    ClipsFolderEmpty = "Esta carpeta está vacía", "This folder is empty";
    ClipsFolderEmptyHint = "Arrastra clips hasta su nombre, o elígela en el botón de carpeta de cada uno",
        "Drag clips onto its name, or pick it from each clip's folder button";
    ClipsLast = "Ir al último que has visto (Inicio)", "Go to the last one you watched (Home)";
    ClipLast = "Último visto", "Last watched";
    FolderNew = "Nueva carpeta", "New folder";
    FolderName = "Nombre de la carpeta", "Folder name";
    FolderRename = "Cambiar el nombre", "Rename";
    FolderRemove = "Quitar la carpeta", "Remove folder";
    FolderRemoved = "Carpeta quitada", "Folder removed";
    FolderRemovedHint = "Sus clips siguen en Todos", "Its clips are still in All";
    FolderNone = "Sin carpeta", "No folder";
    FolderCreate = "Crear", "Create";
    ClipMove = "Meter en una carpeta", "Put in a folder";
    ClipTitle = "Ponle un título", "Give it a title";
    ClipTitleDo = "Cambiar el título", "Change title";
    PickedOne = "{} elegido", "{} selected";
    PickedMany = "{} elegidos", "{} selected";
    PickedDone = "Listo", "Done";
    LibraryFailed = "No se pudo guardar el cambio", "Couldn't save the change";

    // El visor.
    ViewerBefore = "Anterior (Re Pág)", "Previous (Page Up)";
    ViewerAfter = "Siguiente (Av Pág)", "Next (Page Down)";
    ViewerFull = "Pantalla completa (F)", "Full screen (F)";
    ViewerFullExit = "Salir de pantalla completa (Esc)", "Exit full screen (Esc)";

    // Colores sin carátula.
    LookSpare = "Cuando no haya carátula", "When there's no cover";
    LookSpareHint = "Por ejemplo, sin ningún juego abierto", "For example, with no game open";
    LookSpareEclipse = "Los de Eklypse", "Eklypse's";
    LookSpareOwn = "Los míos", "My own";
    LookSpareLast = "Los últimos vistos", "Last seen";

    // Carpetas con clips de antes.
    StoreMore = "¿Tienes clips en otra carpeta?", "Clips in another folder?";
    StoreMoreHint = "Añádela y saldrán junto a los demás. No se mueve ni se cambia ningún archivo",
        "Add it and they'll show up with the rest. No file is moved or changed";
    StoreMoreAdd = "Añadir carpeta", "Add folder";
    StoreMoreRemove = "Dejar de mirar aquí", "Stop looking here";

    // Actualizaciones.
    UpdateFound = "Eklypse {} está lista", "Eklypse {} is out";
    UpdateFoundHint = "Ocupa {}. Tus clips, perfiles y ajustes se quedan como están",
        "It's a {} download. Your clips, profiles and settings stay as they are";
    UpdateGet = "Actualizar", "Update";
    UpdateLater = "Ahora no", "Not now";
    UpdateGetting = "Descargando Eklypse {}", "Downloading Eklypse {}";
    UpdateChecking = "Comprobando la descarga", "Checking the download";
    UpdatePlacing = "Cambiando a la versión nueva", "Switching to the new version";
    UpdateFailed = "No se pudo actualizar", "Couldn't update";
    UpdateOffline = "No hay conexión con GitHub. Prueba más tarde",
        "Can't reach GitHub. Try again later";
    UpdateBroken = "La descarga ha llegado dañada. Vuelve a intentarlo",
        "The download arrived damaged. Try again";
    UpdateBusy = "Hay una grabación en marcha. Termínala antes de actualizar",
        "A recording is running. Stop it before updating";
    ProblemUpdate = "No se pudo cambiar de versión", "Couldn't switch versions";
    ProblemUpdateHint = "Sigues con la de antes. Mira si Eklypse está en una carpeta protegida",
        "You still have the old one. Check whether Eklypse is in a protected folder";
    GenUpdates = "Buscar versiones nuevas", "Check for new versions";
    GenUpdatesHint = "Se pregunta a GitHub al abrir esta ventana. Instalar lo decides tú",
        "It asks GitHub when this window opens. Installing is up to you";
    GenUpdateNow = "Buscar ahora", "Check now";
    GenUpdateNone = "Tienes la última versión, la {}", "You have the latest version, {}";

    // Novedades.
    NewsTitle = "Novedades de Eklypse {}", "What's new in Eklypse {}";
    NewsClose = "Entendido", "Got it";
    NewsVolume = "Volumen para cada clip, entero o pista por pista",
        "Volume for each clip, as a whole or track by track";
    NewsSave = "Al recortar, guarda el cambio en el mismo clip o en una copia",
        "When trimming, save the change to the same clip or to a copy";
    NewsRecover = "Si recortas de más, el clip completo se puede recuperar durante unos días",
        "If you trim too much, the full clip can be brought back for a few days";
    NewsBehind = "Al salir del juego, la grabación sigue con su última imagen",
        "Leave the game and recording goes on with its last frame";

    // Consejos.
    TipsOff = "No enseñar más consejos", "Stop showing tips";
    GenNews = "Novedades de esta versión", "What's new in this version";
    GenNewsOpen = "Ver", "Show";
    GenTips = "Consejos", "Tips";
    GenTipsHint = "Uno cada vez que abres la ventana, arriba", "One each time the window opens, at the top";
    TipFolder = "¿Faltan clips de antes?", "Missing older clips?";
    TipFolderText = "Ahora se buscan en {}. Si los guardabas en otro sitio, dime dónde",
        "They're now read from {}. If you kept them somewhere else, show me where";
    TipFolderDo = "Elegir carpeta", "Choose folder";
    TipSound = "Se oye todo lo que suene", "Everything that plays is heard";
    TipSoundText = "También las llamadas de Discord. En Sonido puedes bajar o apagar cada programa",
        "Discord calls too. In Sound you can turn each program down or off";
    TipSoundDo = "Ver el sonido", "See sound";
    TipShots = "Capturas de pantalla", "Screenshots";
    TipShotsText = "{} guarda una imagen del juego. Sale en Clips, con lo demás",
        "{} saves a picture of the game. It shows up in Clips with the rest";
    TipShotsDo = "Ver los atajos", "See shortcuts";
    TipFolders = "Ordena tus clips", "Sort your clips";
    TipFoldersText = "Crea carpetas y arrastra clips hasta ellas. Con Ctrl pulsado eliges varios a la vez",
        "Create folders and drag clips onto them. Hold Ctrl to pick several at once";
    TipFoldersDo = "Ver los clips", "See clips";
    TipViewer = "Del clip al siguiente", "From one clip to the next";
    TipViewerText = "Con un clip abierto, Av Pág y Re Pág pasan de uno a otro, y F lo pone a pantalla completa",
        "With a clip open, Page Down and Page Up move between clips, and F makes it full screen";
    TipViewerDo = "Ver los clips", "See clips";
    TipDesktop = "No solo juegos", "Not just games";
    TipDesktopText = "En Inicio, junto a «Se ve», puedes grabar todo el escritorio",
        "On Home, next to “Picture”, you can record the whole desktop";
    TipDesktopDo = "Ir a Inicio", "Go to Home";
    TipColors = "Los colores son tuyos", "The colors are yours";
    TipColorsText = "Salen de cada carátula, pero puedes fijarlos o elegir los de cuando no hay juego",
        "They come from each cover, but you can fix them or pick the ones used with no game";
    TipColorsDo = "Ver el aspecto", "See the look";

    // Instalar.
    SetupTitle = "Instalar Eklypse", "Install Eklypse";
    SetupUpdateTitle = "Actualizar Eklypse", "Update Eklypse";
    SetupWhat = "Guarda los últimos segundos de tu partida sin que el juego lo note",
        "Keeps the last seconds of your game without the game noticing";
    SetupKeeps = "Ya lo tienes instalado. Tus clips, perfiles y ajustes se quedan como están",
        "It's already installed. Your clips, profiles and settings stay as they are";
    SetupDesktop = "Acceso directo en el escritorio", "Desktop shortcut";
    SetupStartup = "Arrancar con Windows", "Start with Windows";
    SetupGo = "Instalar", "Install";
    SetupGoUpdate = "Actualizar", "Update";
    SetupPlace = "Se instala solo para ti, en {}", "Installs just for you, in {}";
    SetupWorking = "Instalando", "Installing";
    SetupDone = "Eklypse está instalado", "Eklypse is installed";
    SetupDoneHint = "Búscalo con la tecla Windows cuando quieras", "Find it with the Windows key any time";
    SetupOpen = "Abrir Eklypse", "Open Eklypse";
    SetupFailed = "No se pudo instalar", "Couldn't install";
    SetupRemoveTitle = "Desinstalar Eklypse", "Uninstall Eklypse";
    SetupRemoveHint = "Tus clips no se tocan", "Your clips aren't touched";
    SetupRemoveData = "Borrar también perfiles y ajustes", "Delete profiles and settings too";
    SetupRemove = "Desinstalar", "Uninstall";
    SetupRemoving = "Quitando Eklypse", "Removing Eklypse";
    SetupRemoveFailed = "No se pudo desinstalar", "Couldn't uninstall";
    SetupRemoved = "Eklypse ya no está en este equipo", "Eklypse is no longer on this computer";
    SetupRemovedHint = "Tus clips siguen en su carpeta", "Your clips are still in their folder";
    SetupClose = "Cerrar", "Close";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_huecos_coinciden_en_los_dos_idiomas() {
        for key in T::ALL {
            let (es, en) = (key.get(Lang::Es), key.get(Lang::En));
            assert!(!es.is_empty() && !en.is_empty(), "{key:?}");
            assert_eq!(es.matches("{}").count(), en.matches("{}").count(), "{key:?}");
        }
        assert_eq!(T::MonthsShort.get(Lang::Es).split(' ').count(), 12);
        assert_eq!(T::MonthsShort.get(Lang::En).split(' ').count(), 12);
    }

    #[test]
    fn idioma_segun_el_sistema() {
        assert_eq!(Lang::from_locale("es-MX"), Lang::Es);
        assert_eq!(Lang::from_locale("en_US.UTF-8"), Lang::En);
        assert_eq!(Lang::from_locale("ja-JP"), Lang::En);
        assert_eq!(Lang::from_locale(""), Lang::En);
    }
}
