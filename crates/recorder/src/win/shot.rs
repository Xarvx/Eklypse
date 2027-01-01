//! Capturas de pantalla: una imagen y se acabó.
//!
//! Las hace un proceso que nace y muere con cada una. Así vale lo mismo que se esté
//! grabando, en pausa o sin nada abierto, y el residente no carga con la gráfica.

use std::fs::{self, File};
use std::io::{self, BufWriter};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, bail};
use chrono::Local;
use eklypse_core::clip;
use eklypse_core::protocol::{Problem, SavedClip, Shot, ShotReply};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};

use super::gpu::Gpu;
use super::screen::{Grab, Screen};
use super::session::region;

/// Lo que se espera a que Windows dé la imagen. Suele ser la primera vez.
const PATIENCE: Duration = Duration::from_millis(600);

/// Una imagen en RGB.
struct Picture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

pub fn shoot(shot: &Shot) -> ShotReply {
    // SAFETY: antes de crear ninguna ventana; sin esto Windows mentiría sobre el tamaño
    // del juego en pantallas con escala.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let when = Local::now();
    let picture = match look(HWND(shot.window as usize as *mut _)) {
        Ok(picture) => picture,
        Err(e) => {
            log::error!("no se pudo ver la pantalla: {e:#}");
            return ShotReply::Failed(Problem::CaptureDenied);
        }
    };
    let date = when.format(clip::DATE).to_string();
    let stem = clip::file_stem(&shot.template, &shot.game, &shot.profile, when);
    let partial = shot.folder.join(format!("{stem}.{}.parcial", std::process::id()));
    let saved = fs::create_dir_all(&shot.folder)
        .and_then(|()| write(&partial, &picture, shot, &date))
        .and_then(|()| {
            let path = clip::free_path(&shot.folder, &stem, "png");
            fs::rename(&partial, &path)?;
            Ok((fs::metadata(&path)?.len(), path))
        });
    match saved {
        Ok((bytes, path)) => ShotReply::Saved(Box::new(SavedClip {
            path,
            game: shot.game.clone(),
            seconds: 0.0,
            bytes,
            recording: false,
            shot: true,
            copy: None,
        })),
        Err(e) => {
            log::error!("no se pudo guardar la captura de pantalla: {e}");
            let _ = fs::remove_file(&partial);
            let full = e.kind() == io::ErrorKind::StorageFull;
            ShotReply::Failed(if full { Problem::DiskFull } else { Problem::FolderUnavailable })
        }
    }
}

/// Lo que se ve ahora en la ventana, o en toda la pantalla si es cero.
fn look(window: HWND) -> Result<Picture> {
    let place = region(window).context("la ventana no está a la vista")?;
    let gpu = Gpu::for_monitor(place.monitor)?;
    let mut screen = Screen::new(&gpu, false)?;
    let end = Instant::now() + PATIENCE;
    loop {
        match screen.next(&gpu)? {
            Grab::Frame(texture, ..) | Grab::Pointer(texture) => {
                return read(&gpu, &texture, place.rect);
            }
            Grab::Same if Instant::now() > end => bail!("la pantalla no da ninguna imagen"),
            Grab::Same => std::thread::sleep(Duration::from_millis(4)),
        }
    }
}

/// Trae de la gráfica el trozo que interesa.
fn read(gpu: &Gpu, texture: &ID3D11Texture2D, place: RECT) -> Result<Picture> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    // SAFETY: escribe en una variable local.
    unsafe { texture.GetDesc(&mut desc) };
    // Dentro del monitor, aunque la ventana se salga un poco.
    let clamp = |v: i32, base: i32, most: u32| (v - base).clamp(0, most as i32) as u32;
    let (left, right) = (
        clamp(place.left, gpu.desktop.left, desc.Width),
        clamp(place.right, gpu.desktop.left, desc.Width),
    );
    let (top, bottom) = (
        clamp(place.top, gpu.desktop.top, desc.Height),
        clamp(place.bottom, gpu.desktop.top, desc.Height),
    );
    if right <= left || bottom <= top {
        bail!("la ventana está fuera de la pantalla");
    }
    let (width, height) = (right - left, bottom - top);
    let copy = gpu.texture(
        &D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
            ..desc
        },
        None,
    )?;
    let from = D3D11_BOX { left, top, front: 0, right, bottom, back: 1 };
    let mut pixels = Vec::with_capacity(width as usize * height as usize * 3);
    // SAFETY: el trozo cabe en las dos texturas, y de cada fila se lee solo lo que mide.
    unsafe {
        gpu.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, texture, 0, Some(&from));
        let mut map = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
        for y in 0..height as usize {
            let row = map.pData.cast::<u8>().add(y * map.RowPitch as usize);
            let row = std::slice::from_raw_parts(row, width as usize * 4);
            pixels.extend(row.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0]]));
        }
        gpu.context.Unmap(&copy, 0);
    }
    Ok(Picture { width, height, pixels })
}

/// PNG, sin pérdida, con el juego y la fecha escritos dentro.
fn write(path: &Path, picture: &Picture, shot: &Shot, date: &str) -> io::Result<()> {
    let out = BufWriter::new(File::create(path)?);
    let mut png = png::Encoder::new(out, picture.width, picture.height);
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    png.set_compression(png::Compression::Fast);
    let tool = format!("{} {}", clip::shot::MAKER, env!("CARGO_PKG_VERSION"));
    for (key, value) in [
        (clip::shot::TOOL, tool.as_str()),
        (clip::shot::DATE, date),
        (clip::shot::GAME, shot.game.as_str()),
        (clip::shot::GAME_ID, shot.game_id.as_str()),
    ] {
        png.add_itxt_chunk(key.into(), value.into())?;
    }
    let mut png = png.write_header()?;
    png.write_image_data(&picture.pixels)?;
    png.finish()?;
    Ok(())
}
