//! Cajas de configuración de cada códec (`stsd`).

use crate::write::{Buf, full, nested};

/// H.264. `sps` y `pps` son las unidades NAL completas, sin código de inicio.
pub fn avc1(width: u32, height: u32, sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let mut config = Buf::default();
    let byte = |i: usize| sps.get(i).copied().unwrap_or(0);
    config.bytes(&[1, byte(1), byte(2), byte(3), 0xFF, 0xE1]);
    config.u16(sps.len() as u16);
    config.bytes(sps);
    config.bytes(&[1]);
    config.u16(pps.len() as u16);
    config.bytes(pps);
    if matches!(byte(1), 100 | 110 | 122 | 144) {
        // 4:2:0 de 8 bits, que es lo único que se graba.
        config.bytes(&[0xFD, 0xF8, 0xF8, 0]);
    }
    visual(b"avc1", width, height, b"avcC", &config.0)
}

/// HEVC con los conjuntos de parámetros en la cabecera.
pub fn hvc1(width: u32, height: u32, vps: &[u8], sps: &[u8], pps: &[u8]) -> Vec<u8> {
    let rbsp = unescape(sps);
    // Tras los 2 bytes de cabecera NAL va uno con las subcapas y luego los 12
    // de perfil, compatibilidad y nivel, que se copian tal cual.
    let layers = rbsp.get(2).copied().unwrap_or(1);
    let mut level = [0u8; 12];
    if let Some(found) = rbsp.get(3..15) {
        level.copy_from_slice(found);
    }
    let mut config = Buf::default();
    config.bytes(&[1]);
    config.bytes(&level);
    config.bytes(&[0xF0, 0x00, 0xFC, 0xFD, 0xF8, 0xF8, 0, 0]);
    let temporal = (((layers >> 1) & 7) + 1) << 3 | (layers & 1) << 2 | 3;
    config.bytes(&[temporal, 3]);
    for (kind, nal) in [(32u8, vps), (33, sps), (34, pps)] {
        config.bytes(&[0x80 | kind]);
        config.u16(1);
        config.u16(nal.len() as u16);
        config.bytes(nal);
    }
    visual(b"hvc1", width, height, b"hvcC", &config.0)
}

/// AAC. `config` es el `AudioSpecificConfig`.
pub fn mp4a(rate: u32, channels: u16, bitrate: u32, config: &[u8]) -> Vec<u8> {
    let mut out = Buf::default();
    nested(&mut out, b"mp4a", |b| {
        b.bytes(&[0; 6]);
        b.u16(1);
        b.bytes(&[0; 8]);
        b.u16(channels);
        b.u16(16);
        b.u32(0);
        b.u32(rate << 16);
        full(b, b"esds", 0, 0, |b| {
            let specific = config.len() as u8;
            b.bytes(&[0x03, 3 + 2 + 13 + 2 + specific + 3, 0, 0, 0]);
            b.bytes(&[0x04, 13 + 2 + specific, 0x40, 0x15, 0, 0, 0]);
            b.u32(bitrate);
            b.u32(bitrate);
            b.bytes(&[0x05, specific]);
            b.bytes(config);
            b.bytes(&[0x06, 1, 2]);
        });
    });
    out.0
}

/// Caudal de una pista guardada con [`mp4a`], si es el sonido que graba Eklypse: AAC-LC
/// estéreo a 48 kHz.
pub fn own_sound(entry: &[u8]) -> Option<u32> {
    let bitrate = u32::from_be_bytes(entry.get(60..64)?.try_into().ok()?);
    (entry == mp4a(48_000, 2, bitrate, &[0x11, 0x90])).then_some(bitrate)
}

fn visual(name: &[u8; 4], width: u32, height: u32, config: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Buf::default();
    nested(&mut out, name, |b| {
        b.bytes(&[0; 6]);
        b.u16(1);
        b.bytes(&[0; 16]);
        b.u16(width as u16);
        b.u16(height as u16);
        b.u32(0x0048_0000);
        b.u32(0x0048_0000);
        b.u32(0);
        b.u16(1);
        b.bytes(&[0; 32]);
        b.u16(0x18);
        b.u16(0xFFFF);
        nested(b, config, |b| b.bytes(data));
        // BT.709 en rango limitado: sin esto, cada reproductor adivina.
        nested(b, b"colr", |b| {
            b.bytes(b"nclx");
            b.u16(1);
            b.u16(1);
            b.u16(1);
            b.bytes(&[0]);
        });
        nested(b, b"pasp", |b| {
            b.u32(1);
            b.u32(1);
        });
    });
    out.0
}

/// Quita los bytes de protección (`00 00 03`) de una unidad NAL.
fn unescape(nal: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(nal.len());
    let mut zeros = 0;
    for &b in nal {
        if zeros >= 2 && b == 3 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}
