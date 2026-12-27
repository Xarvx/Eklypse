//! Conseguir una carátula y sacarle los colores.
//!
//! Orden: la que ya ha descargado la tienda, la oficial de Steam y, si no hay
//! ninguna, una compuesta a partir del icono. El resultado siempre tiene el
//! mismo tamaño y formato, para que la interfaz no tenga casos especiales.

use std::fs;
use std::io::Cursor;
use std::path::Path;

use eklypse_core::color::Rgb;
use eklypse_core::game::{Game, slug};
use eklypse_core::palette::{self, CoverColors};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageReader, RgbImage, RgbaImage};

pub const COVER_SIZE: (u32, u32) = (400, 600);
/// Ninguna carátula razonable pasa de esto.
const LIMIT: usize = 12 << 20;

/// Deja en `folder` una carátula lista para usar y anota sus colores en el
/// juego. Devuelve si ha encontrado algo.
pub fn illustrate(game: &mut Game, folder: &Path, online: bool) -> bool {
    let target = folder.join(format!("{}.jpg", game.id));
    let done = game.colors.is_some() && game.cover.as_deref() == Some(&target);
    if done && target.is_file() {
        return true;
    }
    let local = game.cover.take().and_then(|p| load(&fs::read(p).ok()?));
    // Un fondo de pantalla llena el hueco. Y no es un juego que buscar en internet.
    if game.is_desktop() {
        let (w, h) = COVER_SIZE;
        let filled = local.map(|p| crop(&p.to_rgb8(), w, h, FilterType::CatmullRom));
        return filled.is_some_and(|picture| finish(game, &picture, &target));
    }
    let picture = local
        .or_else(|| if online { download(game) } else { None })
        .map(|p| fit(&p.to_rgb8()))
        .or_else(|| icon(game).map(|i| from_icon(&i)));
    match picture {
        Some(picture) => finish(game, &picture, &target),
        None => false,
    }
}

/// Usa una imagen elegida por la persona.
pub fn import(game: &mut Game, picture: &Path, folder: &Path) -> bool {
    let Some(image) = fs::read(picture).ok().and_then(|d| load(&d)) else { return false };
    let target = folder.join(format!("{}.jpg", game.id));
    finish(game, &fit(&image.to_rgb8()), &target)
}

fn finish(game: &mut Game, picture: &RgbImage, target: &Path) -> bool {
    let rgba = DynamicImage::ImageRgb8(imageops::thumbnail(picture, 100, 150)).to_rgba8();
    game.colors = palette::extract(rgba.as_raw());
    let mut data = Vec::new();
    // El codificador no copia metadatos: la imagen sale limpia.
    let encoded = JpegEncoder::new_with_quality(&mut data, 88).encode_image(picture);
    if encoded.is_err() || eklypse_core::store::write_atomic(target, &data).is_err() {
        return false;
    }
    game.cover = Some(target.to_owned());
    true
}

fn load(data: &[u8]) -> Option<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format().ok()?;
    // Una imagen hostil no debe pedir gigas de memoria.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);
    let picture = reader.decode().ok()?;
    (picture.width() >= 32 && picture.height() >= 32).then_some(picture)
}

/// Lleva cualquier imagen a 2:3. Las que ya son verticales se recortan; las
/// apaisadas se ponen enteras sobre una copia ampliada y desenfocada.
fn fit(picture: &RgbImage) -> RgbImage {
    let (w, h) = COVER_SIZE;
    let ratio = picture.width() as f32 / picture.height() as f32;
    if ratio < 0.85 {
        return crop(picture, w, h, FilterType::CatmullRom);
    }
    // Desenfocar en pequeño y ampliar cuesta cien veces menos.
    let small = imageops::blur(&crop(picture, w / 10, h / 10, FilterType::Triangle), 3.0);
    let mut out = imageops::resize(&small, w, h, FilterType::CatmullRom);
    for px in out.pixels_mut() {
        px.0 = px.0.map(|v| (f32::from(v) * 0.7) as u8);
    }
    let height = (w as f32 / ratio).round() as u32;
    let front = imageops::resize(picture, w, height.max(1), FilterType::CatmullRom);
    imageops::replace(&mut out, &front, 0, i64::from(h.saturating_sub(height)) / 2);
    out
}

fn crop(picture: &RgbImage, w: u32, h: u32, filter: FilterType) -> RgbImage {
    let (pw, ph) = picture.dimensions();
    let scale = (pw as f32 / w as f32).min(ph as f32 / h as f32);
    let (cw, ch) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
    let (cw, ch) = (cw.clamp(1, pw), ch.clamp(1, ph));
    let view = imageops::crop_imm(picture, (pw - cw) / 2, (ph - ch) / 2, cw, ch).to_image();
    imageops::resize(&view, w, h, filter)
}

/// El icono centrado sobre un fondo sacado de sus propios colores.
fn from_icon(icon: &RgbaImage) -> RgbImage {
    let (w, h) = COVER_SIZE;
    let colors = palette::extract(icon.as_raw()).unwrap_or(CoverColors::TOTALITY);
    let (top, bottom) = (colors.ground.mix(colors.accent, 0.35), colors.ground);
    let mut out = RgbImage::from_fn(w, h, |_, y| {
        let Rgb(r, g, b) = top.mix(bottom, y as f32 / h as f32);
        image::Rgb([r, g, b])
    });
    // Los iconos pequeños se amplían a saltos exactos para no emborronarlos.
    let side = icon.width().max(icon.height());
    let (size, filter) = if side >= 128 {
        (200, FilterType::Lanczos3)
    } else {
        (side * (200 / side).max(1), FilterType::Nearest)
    };
    let icon = imageops::resize(icon, size, size, filter);
    let (left, up) = ((w - size) / 2, (h - size) / 2);
    for (x, y, px) in icon.enumerate_pixels() {
        let under = out.get_pixel_mut(left + x, up + y);
        let alpha = u32::from(px[3]);
        for c in 0..3 {
            let mixed = u32::from(px[c]) * alpha + u32::from(under[c]) * (255 - alpha);
            under[c] = (mixed / 255) as u8;
        }
    }
    out
}

#[cfg(windows)]
fn icon(game: &Game) -> Option<RgbaImage> {
    crate::win::icon::of(game.exe.as_deref()?)
}

#[cfg(not(windows))]
fn icon(_: &Game) -> Option<RgbaImage> {
    None
}

#[cfg(windows)]
use crate::win::http::get;

/// En Linux aún no hay cliente propio: se usan las carátulas locales.
#[cfg(not(windows))]
fn get(_: &str, _: &str, _: usize) -> Option<Vec<u8>> {
    None
}

/// Solo viaja el identificador público del juego o, si no se conoce, su nombre.
fn download(game: &Game) -> Option<DynamicImage> {
    let app = game.steam_app.or_else(|| search(&game.name))?;
    let direct = format!("/store_item_assets/steam/apps/{app}/library_600x900.jpg");
    if let Some(picture) = get("shared.steamstatic.com", &direct, LIMIT).and_then(|d| load(&d)) {
        return Some(picture);
    }
    // Los juegos recientes tienen la imagen en una ruta con un código variable.
    let query = format!("/api/appdetails?appids={app}&filters=basic");
    let details = get("store.steampowered.com", &query, 1 << 20)?;
    let details: serde_json::Value = serde_json::from_slice(&details).ok()?;
    let url = details.get(app.to_string())?.pointer("/data/header_image")?.as_str()?;
    let (host, path) = url.strip_prefix("https://")?.split_once('/')?;
    // La dirección viene de la red: solo se siguen las de Steam.
    if !host.ends_with(".steamstatic.com") {
        return None;
    }
    load(&get(host, &format!("/{path}"), LIMIT)?)
}

fn search(name: &str) -> Option<u32> {
    let term: String = name
        .bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => char::from(b).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect();
    let query = format!("/api/storesearch/?term={term}&l=english&cc=US");
    best_match(&get("store.steampowered.com", &query, 1 << 20)?, name)
}

/// Solo se acepta el mismo nombre: mejor sin carátula que con la de otro juego.
fn best_match(answer: &[u8], name: &str) -> Option<u32> {
    let answer: serde_json::Value = serde_json::from_slice(answer).ok()?;
    let clean = |s: &str| slug(&s.replace(['™', '®', '©'], ""));
    let wanted = clean(name);
    let found = answer.get("items")?.as_array()?.iter().find(|item| {
        item.get("name").and_then(|n| n.as_str()).is_some_and(|n| clean(n) == wanted)
    })?;
    found.get("id")?.as_u64()?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use eklypse_core::game::Origin;

    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ek-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn todas_acaban_con_el_mismo_tamano() {
        for size in [(600, 900), (460, 215), (100, 1000), (512, 512), (33, 40)] {
            let picture = RgbImage::from_pixel(size.0, size.1, image::Rgb([200, 40, 30]));
            assert_eq!(fit(&picture).dimensions(), COVER_SIZE, "{size:?}");
        }
        for side in [16, 32, 48, 256] {
            let icon = RgbaImage::from_pixel(side, side, image::Rgba([20, 90, 200, 255]));
            assert_eq!(from_icon(&icon).dimensions(), COVER_SIZE);
        }
    }

    #[test]
    fn importar_saca_los_colores() {
        let dir = temp("portada");
        let source = dir.join("mia.png");
        RgbImage::from_pixel(300, 450, image::Rgb([210, 60, 40])).save(&source).unwrap();
        let mut game = Game::new(Origin::Manual, "mio", "Mío");
        assert!(import(&mut game, &source, &dir));
        assert_eq!(game.cover.as_deref(), Some(dir.join("exe-mio.jpg").as_path()));
        assert!(game.colors.is_some());
        // Ya está hecho: no vuelve a tocar el archivo.
        let before = game.clone();
        assert!(illustrate(&mut game, &dir, false));
        assert_eq!(game, before);
        fs::write(&source, "no es una imagen").unwrap();
        assert!(!import(&mut game, &source, &dir));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn el_fondo_de_pantalla_llena_la_caratula() {
        let dir = temp("fondo");
        let source = dir.join("fondo.png");
        // Verde en el centro y rojo en los lados, que son lo que sobra.
        let picture = RgbImage::from_fn(1600, 900, |x, _| {
            image::Rgb(if (500..1100).contains(&x) { [30, 170, 60] } else { [220, 20, 20] })
        });
        picture.save(&source).unwrap();
        let mut desktop = Game { cover: Some(source), ..Game::desktop() };
        assert!(illustrate(&mut desktop, &dir, true));
        let cover = image::open(desktop.cover.unwrap()).unwrap().to_rgb8();
        assert_eq!(cover.dimensions(), COVER_SIZE);
        assert!([(5, 5), (200, 300), (395, 595)].iter().all(|(x, y)| {
            let px = cover.get_pixel(*x, *y);
            px[1] > 120 && px[0] < 90
        }));
        // Con un color liso no hay nada que enseñar, y tampoco se busca fuera.
        assert!(!illustrate(&mut Game::desktop(), &dir, true));
        fs::remove_dir_all(dir).unwrap();
    }

    /// Necesita internet: `cargo test -p eklypse-games -- --ignored`.
    #[test]
    #[ignore]
    fn descarga_de_steam() {
        let dir = temp("red");
        let mut known =
            Game { steam_app: Some(620), ..Game::new(Origin::Steam, "620", "Portal 2") };
        assert!(illustrate(&mut known, &dir, true));
        let mut named = Game::new(Origin::Manual, "portal", "Portal 2");
        assert!(illustrate(&mut named, &dir, true));
        assert_eq!(known.colors, named.colors);
        assert_eq!(image::open(known.cover.unwrap()).unwrap().to_rgb8().dimensions(), COVER_SIZE);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn solo_vale_el_mismo_nombre() {
        let answer = r#"{"total":2,"items":[{"name":"Hades II","id":1145350},
            {"name":"Hades™","id":1145360}]}"#;
        assert_eq!(best_match(answer.as_bytes(), "Hades"), Some(1_145_360));
        assert_eq!(best_match(answer.as_bytes(), "Hades III"), None);
        assert_eq!(best_match(b"<html>", "Hades"), None);
    }
}
