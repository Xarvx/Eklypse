//! Buscar una versión nueva de Eklypse y traerla.
//!
//! Se pregunta a GitHub, que no recibe nada más que la propia pregunta. Lo descargado no se
//! usa hasta comprobar que es, byte a byte, lo que se publicó.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use egui::Context;
use eklypse_core::i18n::T;
use eklypse_core::news::VERSION;
use eklypse_core::settings::newer;
use eklypse_core::store::write_atomic;
use serde::Deserialize;

const HOST: &str = "github.com";
const API: (&str, &str) = ("api.github.com", "/repos/Xarvx/Eklypse/releases/latest");
/// De donde vienen las descargas. Ninguna otra dirección vale.
const FROM: &str = "https://github.com/Xarvx/Eklypse/releases/download/";
const LIMIT: usize = 64 << 20;

/// Una versión que se puede instalar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub bytes: u64,
    path: String,
    hash: [u8; 32],
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    Looking,
    /// Se tiene la última.
    Newest,
    Offline,
    Found(Release),
    /// De 0 a 1.
    Getting(Release, f32),
    Checking,
    Placing,
    Failed(Release, T),
}

impl Stage {
    /// A medio bajar, para la demostración.
    pub fn sample() -> Self {
        let release =
            Release { version: "9.9.0".into(), bytes: 0, path: String::new(), hash: [0; 32] };
        Self::Getting(release, 0.43)
    }
}

#[derive(Default)]
pub struct Updater {
    pub stage: Stage,
    /// Se ha pedido a mano, así que también se cuenta que no hay nada.
    pub asked: bool,
    /// Ahora no. Hasta la próxima vez que se abra la ventana.
    pub later: bool,
    news: Option<Receiver<Stage>>,
}

impl Updater {
    fn work(&mut self, ctx: &Context, job: impl FnOnce(&dyn Fn(Stage)) + Send + 'static) {
        let (outbox, inbox): (Sender<Stage>, _) = channel();
        self.news = Some(inbox);
        let ctx = ctx.clone();
        thread::spawn(move || {
            job(&|stage| {
                let _ = outbox.send(stage);
                ctx.request_repaint();
            });
        });
    }

    pub fn look(&mut self, ctx: &Context, asked: bool) {
        if matches!(self.stage, Stage::Looking | Stage::Getting(..) | Stage::Placing) {
            return;
        }
        (self.asked, self.later) = (asked, false);
        self.stage = Stage::Looking;
        self.work(ctx, |tell| {
            let answer = eklypse_games::download(API.0, API.1, 1 << 20, &mut |_| {});
            tell(match answer {
                None => Stage::Offline,
                Some(data) => match Release::read(&data).filter(|r| newer(&r.version, VERSION)) {
                    Some(release) => Stage::Found(release),
                    None => Stage::Newest,
                },
            });
        });
    }

    pub fn get(&mut self, ctx: &Context, release: Release, target: PathBuf) {
        self.stage = Stage::Getting(release.clone(), 0.0);
        self.work(ctx, move |tell| {
            let mut told = 0;
            let data = eklypse_games::download(HOST, &release.path, LIMIT, &mut |bytes| {
                let percent = bytes as u64 * 100 / release.bytes.max(1);
                if percent != told {
                    told = percent;
                    tell(Stage::Getting(release.clone(), percent.min(100) as f32 / 100.0));
                }
            });
            let Some(data) = data else {
                return tell(Stage::Failed(release, T::UpdateOffline));
            };
            tell(Stage::Checking);
            if eklypse_games::sha256(&data) != Some(release.hash) || !data.starts_with(b"MZ") {
                return tell(Stage::Failed(release, T::UpdateBroken));
            }
            match write_atomic(&target, &data) {
                Ok(()) => tell(Stage::Placing),
                Err(e) => {
                    log::error!("no se pudo guardar la versión nueva: {e}");
                    tell(Stage::Failed(release, T::ProblemDiskHint));
                }
            }
        });
    }

    /// Recoge lo que haya pasado. `true` justo cuando ya se puede cambiar de versión.
    pub fn poll(&mut self) -> bool {
        let mut ready = false;
        while let Some(stage) = self.news.as_ref().and_then(|n| n.try_recv().ok()) {
            ready = stage == Stage::Placing;
            self.stage = stage;
        }
        ready
    }
}

#[derive(Deserialize)]
struct Answer {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
    browser_download_url: String,
}

impl Release {
    /// Saca de la respuesta de GitHub el instalador, que es el propio programa.
    fn read(data: &[u8]) -> Option<Self> {
        let answer: Answer = serde_json::from_slice(data).ok()?;
        if answer.draft || answer.prerelease {
            return None;
        }
        let is = |a: &&Asset| a.name.to_lowercase().ends_with("setup.exe");
        let asset = answer.assets.iter().find(is)?;
        let rest = asset.browser_download_url.strip_prefix(FROM)?;
        let clean = |c: char| c.is_ascii_alphanumeric() || "./-_+".contains(c);
        if rest.contains("..") || !rest.chars().all(clean) {
            return None;
        }
        Some(Self {
            version: answer.tag_name.trim_start_matches('v').to_owned(),
            bytes: asset.size,
            path: FROM.strip_prefix("https://github.com")?.to_owned() + rest,
            hash: hash(asset.digest.as_deref()?.strip_prefix("sha256:")?)?,
        })
    }
}

fn hash(text: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if text.len() != 64 || !text.is_ascii() {
        return None;
    }
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(url: &str, digest: &str) -> String {
        format!(
            r#"{{"tag_name":"v0.4.0","draft":false,"prerelease":false,"assets":[
            {{"name":"Eklypse-v0.4.0-windows-x64.zip","size":5,"browser_download_url":"x"}},
            {{"name":"Eklypse-v0.4.0-Setup.exe","size":9,"digest":"{digest}",
              "browser_download_url":"{url}"}}]}}"#
        )
    }

    #[test]
    fn se_encuentra_el_instalador() {
        let digest = format!("sha256:{}", "0f".repeat(32));
        let good = format!("{FROM}v0.4.0/Eklypse-v0.4.0-Setup.exe");
        let release = Release::read(answer(&good, &digest).as_bytes()).unwrap();
        assert_eq!((release.version.as_str(), release.bytes), ("0.4.0", 9));
        assert_eq!(
            release.path,
            "/Xarvx/Eklypse/releases/download/v0.4.0/Eklypse-v0.4.0-Setup.exe"
        );
        assert_eq!(release.hash, [0x0F; 32]);

        // De otro sitio, o sin huella con la que compararlo, no se baja nada.
        let read = |url: &str, digest: &str| Release::read(answer(url, digest).as_bytes());
        assert_eq!(read("https://example.com/Setup.exe", &digest), None);
        assert_eq!(read(&format!("{FROM}../../otro/Setup.exe"), &digest), None);
        assert_eq!(read(&good, "sha256:corta"), None);
        assert_eq!(read(&good, ""), None);
    }

    #[cfg(windows)]
    #[test]
    fn la_huella_es_la_de_siempre() {
        let known = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(eklypse_games::sha256(b"abc"), hash(known));
    }
}
