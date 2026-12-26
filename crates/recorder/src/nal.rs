//! De la salida del codificador (Annex B) al formato que guarda un MP4.

use eklypse_core::profile::Codec;

/// Trozos entre códigos de inicio `00 00 01` / `00 00 00 01`.
pub fn units(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut at = find_start(data, 0).map(|(_, body)| body);
    std::iter::from_fn(move || {
        let begin = at?;
        let end = match find_start(data, begin) {
            Some((code, body)) => {
                at = Some(body);
                code
            }
            None => {
                at = None;
                data.len()
            }
        };
        Some(&data[begin..end])
    })
    .filter(|unit| !unit.is_empty())
}

/// Inicio del código y del contenido que lo sigue.
fn find_start(data: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 3 <= data.len() {
        // El tercer byte decide cuánto se puede saltar sin mirar los demás.
        match data[i + 2] {
            0 => i += 1,
            1 if data[i] == 0 && data[i + 1] == 0 => {
                let code = if i > from && data[i - 1] == 0 { i - 1 } else { i };
                return Some((code, i + 3));
            }
            _ => i += 3,
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Vps,
    Sps,
    Pps,
    /// Delimitadores y relleno: en un MP4 no pintan nada.
    Skip,
    Key,
    Other,
}

fn role(codec: Codec, unit: &[u8]) -> Role {
    match codec {
        Codec::H264 => match unit[0] & 0x1F {
            5 => Role::Key,
            7 => Role::Sps,
            8 => Role::Pps,
            9 | 12 => Role::Skip,
            _ => Role::Other,
        },
        Codec::Hevc => match (unit[0] >> 1) & 0x3F {
            16..=21 => Role::Key,
            32 => Role::Vps,
            33 => Role::Sps,
            34 => Role::Pps,
            35 | 38 => Role::Skip,
            _ => Role::Other,
        },
    }
}

/// Conjuntos de parámetros del vídeo.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Params {
    pub vps: Vec<u8>,
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

impl Params {
    pub fn collect(&mut self, codec: Codec, data: &[u8]) {
        for unit in units(data) {
            let slot = match role(codec, unit) {
                Role::Vps => &mut self.vps,
                Role::Sps => &mut self.sps,
                Role::Pps => &mut self.pps,
                _ => continue,
            };
            if slot != unit {
                unit.clone_into(slot);
            }
        }
    }

    pub fn complete(&self, codec: Codec) -> bool {
        !self.sps.is_empty()
            && !self.pps.is_empty()
            && (codec == Codec::H264 || !self.vps.is_empty())
    }
}

/// Añade a `out` el fotograma con longitudes de 4 bytes en lugar de códigos de
/// inicio. Devuelve si es un fotograma clave.
pub fn append(codec: Codec, data: &[u8], out: &mut Vec<u8>) -> bool {
    let mut key = false;
    for unit in units(data) {
        match role(codec, unit) {
            Role::Vps | Role::Sps | Role::Pps | Role::Skip => continue,
            Role::Key => key = true,
            Role::Other => {}
        }
        out.extend_from_slice(&(unit.len() as u32).to_be_bytes());
        out.extend_from_slice(unit);
    }
    key
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: &[u8] = &[
        0, 0, 0, 1, 0x09, 0xF0, // delimitador
        0, 0, 0, 1, 0x67, 1, 2, 3, // SPS
        0, 0, 1, 0x68, 4, 5, // PPS
        0, 0, 1, 0x65, 9, 0, 0, 3, 0, 9, // IDR
    ];

    #[test]
    fn separa_codigos_de_tres_y_cuatro_bytes() {
        let found: Vec<&[u8]> = units(FRAME).collect();
        assert_eq!(
            found,
            [&[0x09, 0xF0][..], &[0x67, 1, 2, 3], &[0x68, 4, 5], &[0x65, 9, 0, 0, 3, 0, 9]]
        );
        assert_eq!(units(&[1, 2, 3]).count(), 0);
        assert_eq!(units(&[]).count(), 0);
        assert_eq!(units(&[0, 0, 1]).count(), 0);
    }

    #[test]
    fn convierte_y_reconoce_los_fotogramas_clave() {
        let mut out = Vec::new();
        assert!(append(Codec::H264, FRAME, &mut out));
        assert_eq!(out, [0, 0, 0, 7, 0x65, 9, 0, 0, 3, 0, 9]);
        out.clear();
        assert!(!append(Codec::H264, &[0, 0, 1, 0x41, 7], &mut out));
        assert_eq!(out, [0, 0, 0, 2, 0x41, 7]);
    }

    #[test]
    fn junta_los_parametros() {
        let mut params = Params::default();
        params.collect(Codec::H264, FRAME);
        assert!(params.complete(Codec::H264));
        assert!(!params.complete(Codec::Hevc));
        assert_eq!(params.sps, [0x67, 1, 2, 3]);
        let hevc = [0, 0, 1, 0x40, 1, 9, 0, 0, 1, 0x42, 1, 8, 0, 0, 1, 0x44, 1, 7];
        let mut params = Params::default();
        params.collect(Codec::Hevc, &hevc);
        assert!(params.complete(Codec::Hevc));
    }
}
