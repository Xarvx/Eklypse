//! Qué trae cada versión y los consejos que se enseñan en la ventana.

use crate::i18n::T;
use crate::settings::Settings;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Lo nuevo de esta versión, en una frase cada cosa.
pub const NEWS: [T; 7] = [
    T::NewsShots,
    T::NewsSound,
    T::NewsFolders,
    T::NewsViewer,
    T::NewsScrub,
    T::NewsColor,
    T::NewsUpdates,
];

/// Un consejo. Sale uno cada vez que se abre la ventana, y solo hasta que se lee.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    /// Decir dónde están los clips, al venir de una versión anterior.
    Folder,
    Sound,
    Shots,
    Folders,
    Viewer,
    Desktop,
    Colors,
}

impl Tip {
    const ALL: [Self; 7] = [
        Self::Folder,
        Self::Sound,
        Self::Shots,
        Self::Folders,
        Self::Viewer,
        Self::Desktop,
        Self::Colors,
    ];

    /// Con qué nombre se apunta que ya se ha leído.
    pub fn id(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Sound => "sound",
            Self::Shots => "shots",
            Self::Folders => "folders",
            Self::Viewer => "viewer",
            Self::Desktop => "desktop",
            Self::Colors => "colors",
        }
    }

    /// Qué cuenta y qué ofrece hacer.
    pub fn words(self) -> (T, T, T) {
        match self {
            Self::Folder => (T::TipFolder, T::TipFolderText, T::TipFolderDo),
            Self::Sound => (T::TipSound, T::TipSoundText, T::TipSoundDo),
            Self::Shots => (T::TipShots, T::TipShotsText, T::TipShotsDo),
            Self::Folders => (T::TipFolders, T::TipFoldersText, T::TipFoldersDo),
            Self::Viewer => (T::TipViewer, T::TipViewerText, T::TipViewerDo),
            Self::Desktop => (T::TipDesktop, T::TipDesktopText, T::TipDesktopDo),
            Self::Colors => (T::TipColors, T::TipColorsText, T::TipColorsDo),
        }
    }

    /// El que toca ahora. Nada mientras queden novedades por leer.
    pub fn next(settings: &Settings) -> Option<Self> {
        if !settings.tips || settings.news {
            return None;
        }
        let fits = |tip: &Self| *tip != Self::Folder || !settings.came_from.is_empty();
        let seen = |tip: &Self| settings.tips_seen.iter().any(|id| id == tip.id());
        Self::ALL.into_iter().filter(fits).find(|tip| !seen(tip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn los_consejos_salen_de_uno_en_uno() {
        let mut settings = Settings::default();
        assert_eq!(Tip::next(&settings), Some(Tip::Sound), "sin actualizar, nada que recolocar");
        settings.came_from = "0.2.0".into();
        settings.news = true;
        assert_eq!(Tip::next(&settings), None, "antes, las novedades");
        settings.news = false;
        let mut seen = Vec::new();
        while let Some(tip) = Tip::next(&settings) {
            settings.tips_seen.push(tip.id().into());
            seen.push(tip);
        }
        assert_eq!(seen, Tip::ALL);
        settings.tips_seen.clear();
        settings.tips = false;
        assert_eq!(Tip::next(&settings), None);
    }
}
