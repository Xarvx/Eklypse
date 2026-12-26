//! Dibuja la marca en `assets/`: el icono del programa y el PNG del README.
//!
//! ```text
//! cargo run -p eklypse-core --example marca
//! ```

use std::io::Cursor;
use std::path::Path;

use eklypse_core::raster::{Mark, mark};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

/// Los tamaños que Windows pide según dónde se enseñe el icono.
const SIZES: [usize; 7] = [16, 20, 24, 32, 48, 64, 256];

fn png(size: usize) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    let pixels = mark(size, Mark::default()).to_rgba();
    PngEncoder::new(&mut out)
        .write_image(&pixels, size as u32, size as u32, ExtendedColorType::Rgba8)
        .expect("codificar en memoria no falla");
    out.into_inner()
}

/// Un .ico es un índice seguido de las imágenes, que pueden ser PNG.
fn ico() -> Vec<u8> {
    let images = SIZES.map(png);
    let mut out = vec![0, 0, 1, 0, SIZES.len() as u8, 0];
    let mut offset = 6 + 16 * SIZES.len();
    for (size, image) in SIZES.iter().zip(&images) {
        // 256 no cabe en un byte y se escribe como 0.
        let side = *size as u8;
        out.extend([side, side, 0, 0, 1, 0, 32, 0]);
        out.extend((image.len() as u32).to_le_bytes());
        out.extend((offset as u32).to_le_bytes());
        offset += image.len();
    }
    out.extend(images.into_iter().flatten());
    out
}

fn main() -> std::io::Result<()> {
    let assets = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets");
    std::fs::write(assets.join("eklypse.ico"), ico())?;
    std::fs::write(assets.join("eklypse.png"), png(512))
}
