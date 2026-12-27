//! El búfer de repetición: los últimos segundos, ya comprimidos.
//!
//! Los paquetes se escriben seguidos en bloques de 1 MiB. Cuando un bloque
//! caduca se reutiliza, así que en marcha no se pide memoria al sistema. Una
//! instantánea para guardar un clip solo clona referencias: no detiene la
//! captura ni duplica el búfer.

use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use crate::SECOND;

const BLOCK: usize = 1 << 20;
const SPARES: usize = 3;

/// Pista del otro vídeo, cuando cada imagen se codifica dos veces.
pub const TWIN: u8 = u8::MAX;

/// Cuál de los vídeos es una pista. `None` si es de audio.
pub fn film(track: u8) -> Option<usize> {
    match track {
        0 => Some(0),
        TWIN => Some(1),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Packet {
    /// 0 es el vídeo; las demás, audio, salvo [`TWIN`].
    pub track: u8,
    pub key: bool,
    pub time: i64,
    pub len: u32,
    offset: u32,
    block: u64,
}

/// Bloque cerrado. Ya no cambia, así que se comparte sin bloqueos.
pub enum Block {
    Memory(Vec<u8>),
    Disk { spool: Arc<Spool>, slot: u32 },
}

impl Block {
    /// Bytes de un paquete; `scratch` solo se usa si están en disco.
    pub fn read<'a>(&'a self, packet: &Packet, scratch: &'a mut Vec<u8>) -> io::Result<&'a [u8]> {
        let (from, len) = (packet.offset as usize, packet.len as usize);
        match self {
            Self::Memory(data) => Ok(&data[from..from + len]),
            Self::Disk { spool, slot } => {
                scratch.resize(len, 0);
                let at = u64::from(*slot) * BLOCK as u64 + from as u64;
                read_at(&spool.file, scratch, at)?;
                Ok(scratch)
            }
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if let Self::Disk { spool, slot } = self {
            spool.free.lock().unwrap_or_else(PoisonError::into_inner).0.push(*slot);
        }
    }
}

/// Archivo temporal para búferes demasiado grandes para la RAM. Windows lo
/// borra solo al cerrarse, aunque el proceso muera.
pub struct Spool {
    file: File,
    /// Huecos libres y total de huecos creados.
    free: Mutex<(Vec<u32>, u32)>,
}

impl Spool {
    pub fn create(dir: &Path) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join(format!("bufer-{}.tmp", std::process::id()));
        let mut options = File::options();
        options.read(true).write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const DELETE_ON_CLOSE: u32 = 0x0400_0000;
            const TEMPORARY: u32 = 0x100;
            options.custom_flags(DELETE_ON_CLOSE).attributes(TEMPORARY);
        }
        let file = options.open(&path)?;
        #[cfg(unix)]
        std::fs::remove_file(&path)?;
        Ok(Self { file, free: Mutex::default() })
    }

    fn store(self: &Arc<Self>, data: &[u8]) -> io::Result<Block> {
        let slot = {
            let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
            free.0.pop().unwrap_or_else(|| {
                free.1 += 1;
                free.1 - 1
            })
        };
        // Se crea antes de escribir para que un error devuelva el hueco.
        let block = Block::Disk { spool: self.clone(), slot };
        write_at(&self.file, data, u64::from(slot) * BLOCK as u64)?;
        Ok(block)
    }
}

#[cfg(windows)]
fn read_at(file: &File, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_read(buf, at)?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        buf = &mut buf[n..];
        at += n as u64;
    }
    Ok(())
}

#[cfg(windows)]
fn write_at(file: &File, mut buf: &[u8], mut at: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buf.is_empty() {
        let n = file.seek_write(buf, at)?;
        buf = &buf[n..];
        at += n as u64;
    }
    Ok(())
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, at)
}

#[cfg(unix)]
fn write_at(file: &File, buf: &[u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::write_all_at(file, buf, at)
}

pub struct Ring {
    /// Cuánto tiempo conservar.
    keep: i64,
    /// Final del clip pedido que aún no se ha podido guardar.
    held: i64,
    spool: Option<Arc<Spool>>,
    open: Vec<u8>,
    /// Bloques cerrados; el primero tiene el número `first`.
    blocks: VecDeque<Arc<Block>>,
    first: u64,
    spares: Vec<Vec<u8>>,
    packets: VecDeque<Packet>,
    /// Momento de cada fotograma clave que sigue en el búfer, de cada vídeo.
    keys: [VecDeque<i64>; 2],
    levels: VecDeque<(i64, u8)>,
    bytes: u64,
}

/// Tramo congelado del búfer, listo para escribirse desde otro hilo.
pub struct Snapshot {
    pub packets: Vec<Packet>,
    /// Desde cuándo se pidió. Cada vídeo empieza en su clave anterior.
    pub from: i64,
    blocks: Vec<Arc<Block>>,
    first: u64,
    pub levels: Vec<(i64, u8)>,
}

impl Snapshot {
    pub fn read<'a>(&'a self, packet: &Packet, scratch: &'a mut Vec<u8>) -> io::Result<&'a [u8]> {
        self.blocks[(packet.block - self.first) as usize].read(packet, scratch)
    }
}

impl Ring {
    pub fn new(keep: i64, spool: Option<Spool>) -> Self {
        Self {
            keep,
            held: i64::MAX,
            spool: spool.map(Arc::new),
            open: Vec::with_capacity(BLOCK),
            blocks: VecDeque::new(),
            first: 0,
            spares: Vec::new(),
            packets: VecDeque::new(),
            keys: Default::default(),
            levels: VecDeque::new(),
            bytes: 0,
        }
    }

    /// Añade un paquete. `fill` lo escribe directamente en el bloque abierto y
    /// devuelve si es un fotograma clave; `hint` es su tamaño aproximado.
    pub fn push(
        &mut self,
        track: u8,
        time: i64,
        hint: usize,
        fill: impl FnOnce(&mut Vec<u8>) -> bool,
    ) -> io::Result<Packet> {
        if self.open.len() + hint > BLOCK && !self.open.is_empty() {
            self.seal()?;
        }
        let offset = self.open.len();
        let key = fill(&mut self.open);
        let len = self.open.len() - offset;
        let packet = Packet {
            track,
            key,
            time,
            len: len as u32,
            offset: offset as u32,
            block: self.first + self.blocks.len() as u64,
        };
        self.bytes += len as u64;
        self.packets.push_back(packet);
        if let Some(film) = film(track) {
            if key {
                self.keys[film].push_back(time);
            }
            self.expire(time);
        }
        Ok(packet)
    }

    /// Bytes del último paquete añadido.
    pub fn last_bytes(&self, packet: &Packet) -> &[u8] {
        &self.open[packet.offset as usize..][..packet.len as usize]
    }

    pub fn push_level(&mut self, time: i64, level: u8) {
        self.levels.push_back((time, level));
    }

    /// Cierra el bloque abierto y prepara otro.
    fn seal(&mut self) -> io::Result<()> {
        let empty = self.spares.pop().unwrap_or_else(|| Vec::with_capacity(BLOCK));
        let mut full = std::mem::replace(&mut self.open, empty);
        let block = match &self.spool {
            // Un paquete gigante no cabe en un hueco del disco: se queda en RAM.
            Some(spool) if full.len() <= BLOCK => {
                let stored = spool.store(&full);
                full.clear();
                self.spares.push(full);
                stored?
            }
            _ => Block::Memory(full),
        };
        self.blocks.push_back(Arc::new(block));
        Ok(())
    }

    /// Hay pedido un clip que acaba en `to`: hasta guardarlo no se tira nada suyo.
    /// `None` cuando ya no quede ninguno.
    pub fn hold(&mut self, to: Option<i64>) {
        self.held = to.unwrap_or(i64::MAX);
    }

    /// Descarta grupos de imágenes enteros: siempre se empieza en una clave.
    fn expire(&mut self, now: i64) {
        let now = now.min(self.held);
        for keys in &mut self.keys {
            while keys.get(1).is_some_and(|&second| second <= now - self.keep) {
                keys.pop_front();
            }
        }
        let Some(&main) = self.keys[0].front() else { return };
        // El otro vídeo puede tener su clave algo antes. Pero si se hubiera atascado, no
        // va a retener lo de este para siempre.
        let twin = self.keys[1].front().filter(|key| **key > main - 2 * SECOND);
        let start = twin.map_or(main, |twin| main.min(*twin));
        while self.packets.front().is_some_and(|p| p.time < start) {
            if let Some(old) = self.packets.pop_front() {
                self.bytes -= u64::from(old.len);
            }
        }
        while self.levels.front().is_some_and(|l| l.0 < start) {
            self.levels.pop_front();
        }
        let oldest = self.packets.front().map_or(u64::MAX, |p| p.block);
        while self.first < oldest {
            let Some(block) = self.blocks.pop_front() else { break };
            self.first += 1;
            // Si nadie está guardando un clip con él, se reutiliza.
            if let Some(mut block) = Arc::into_inner(block)
                && let Block::Memory(data) = &mut block
                && data.capacity() == BLOCK
                && self.spares.len() < SPARES
            {
                let mut data = std::mem::take(data);
                data.clear();
                self.spares.push(data);
            }
        }
    }

    /// Congela desde el fotograma clave anterior a `from` hasta `to`.
    pub fn snapshot(&mut self, from: i64, to: i64) -> io::Result<Snapshot> {
        self.seal()?;
        let last = |keys: &VecDeque<i64>| {
            keys.iter().rev().find(|key| **key <= from).or(keys.front()).copied()
        };
        let start = self.keys.iter().filter_map(last).min().unwrap_or(i64::MAX);
        let packets: Vec<Packet> =
            self.packets.iter().filter(|p| (start..to).contains(&p.time)).copied().collect();
        let low = packets.iter().map(|p| p.block).min().unwrap_or(self.first);
        let high = packets.iter().map(|p| p.block).max().map_or(low, |b| b + 1);
        let range = (low - self.first) as usize..(high - self.first) as usize;
        Ok(Snapshot {
            packets,
            from,
            blocks: self.blocks.range(range).cloned().collect(),
            first: low,
            levels: self.levels.iter().filter(|l| (start..to).contains(&l.0)).copied().collect(),
        })
    }

    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Segundos disponibles, sin pasar de lo pedido.
    pub fn seconds(&self) -> f32 {
        let newest = self.packets.iter().rev().find(|p| p.track == 0).map(|p| p.time);
        let span = newest.zip(self.keys[0].front()).map_or(0, |(n, k)| n - k);
        span.min(self.keep) as f32 / SECOND as f32
    }

    /// Un valor por segundo, del más antiguo al más reciente. Sin sonido se usa
    /// cuánto ocupa el vídeo, que sube con el movimiento.
    pub fn per_second(&self) -> Vec<u8> {
        let Some(&start) = self.keys[0].front() else { return Vec::new() };
        let mut out: Vec<u32> = Vec::new();
        let index = |time: i64| ((time - start).max(0) / SECOND) as usize;
        let audible = !self.levels.is_empty();
        if audible {
            for &(time, level) in &self.levels {
                let i = index(time);
                out.resize(out.len().max(i + 1), 0);
                out[i] = out[i].max(u32::from(level));
            }
        } else {
            for p in self.packets.iter().filter(|p| p.track == 0) {
                let i = index(p.time);
                out.resize(out.len().max(i + 1), 0);
                out[i] += p.len;
            }
            let max = out.iter().copied().max().unwrap_or(0).max(1);
            for v in &mut out {
                *v = (u64::from(*v) * 200 / u64::from(max)) as u32;
            }
        }
        let limit = (self.keep / SECOND) as usize;
        let skip = out.len().saturating_sub(limit);
        out[skip..].iter().map(|v| (*v).min(255) as u8).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(ring: &mut Ring, frames: std::ops::Range<i64>, size: usize) {
        for i in frames {
            let time = i * SECOND / 60;
            ring.push(0, time, size, |out| {
                out.extend(std::iter::repeat_n(i as u8, size));
                i % 60 == 0
            })
            .unwrap();
            if i % 3 == 0 {
                ring.push(1, time, 64, |out| {
                    out.extend([i as u8; 64]);
                    true
                })
                .unwrap();
            }
        }
    }

    fn verify(shot: &Snapshot) {
        let mut scratch = Vec::new();
        for p in &shot.packets {
            let i = (p.time * 60 + SECOND / 2) / SECOND;
            assert!(shot.read(p, &mut scratch).unwrap().iter().all(|b| *b == i as u8));
        }
    }

    #[test]
    fn conserva_lo_pedido_y_nada_mas() {
        let mut ring = Ring::new(10 * SECOND, None);
        fill(&mut ring, 0..60 * 60, 20_000);
        assert_eq!(ring.seconds(), 10.0);
        // 10 s más el grupo que se está completando, a 60 × 20 kB por segundo.
        assert!(ring.bytes() < 11 * 60 * 20_000 + 40_000, "{}", ring.bytes());
        assert!(ring.blocks.len() <= 15, "{}", ring.blocks.len());
        assert!(ring.packets.front().unwrap().key);
    }

    #[test]
    fn en_marcha_no_crece() {
        let mut ring = Ring::new(5 * SECOND, None);
        fill(&mut ring, 0..1200, 30_000);
        let (packets, blocks) = (ring.packets.capacity(), ring.blocks.capacity());
        fill(&mut ring, 1200..12_000, 30_000);
        assert_eq!((ring.packets.capacity(), ring.blocks.capacity()), (packets, blocks));
    }

    #[test]
    fn una_instantanea_sobrevive_a_que_el_bufer_siga() {
        let mut ring = Ring::new(5 * SECOND, None);
        fill(&mut ring, 0..900, 25_000);
        let shot = ring.snapshot(12 * SECOND, 14 * SECOND).unwrap();
        fill(&mut ring, 900..3000, 25_000);
        assert_eq!(shot.packets.iter().find(|p| p.track == 0).unwrap().time, 12 * SECOND);
        assert_eq!(shot.packets.iter().filter(|p| p.track == 0).count(), 120);
        verify(&shot);
    }

    #[test]
    fn esperar_para_guardar_no_se_come_el_principio() {
        let mut ring = Ring::new(5 * SECOND, None);
        fill(&mut ring, 0..600, 1000);
        ring.hold(Some(10 * SECOND));
        fill(&mut ring, 600..780, 1000);
        let shot = ring.snapshot(5 * SECOND, 10 * SECOND).unwrap();
        assert_eq!(shot.packets.iter().filter(|p| p.track == 0).count(), 300);
        ring.hold(None);
        fill(&mut ring, 780..781, 1000);
        assert_eq!(ring.keys[0].front(), Some(&(8 * SECOND)), "luego sigue como siempre");
    }

    #[test]
    fn cada_video_conserva_su_clave_anterior() {
        let mut ring = Ring::new(4 * SECOND, None);
        let push = |ring: &mut Ring, track: u8, i: i64, key: bool| {
            let write = |out: &mut Vec<u8>| {
                out.extend([0; 500]);
                key
            };
            ring.push(track, i * SECOND / 60, 500, write).unwrap();
        };
        // Las claves del segundo van un cuarto de segundo por delante.
        for i in 0..1200 {
            push(&mut ring, 0, i, i % 30 == 0);
            push(&mut ring, TWIN, i, i % 30 == 15);
        }
        let from = ring.keys[0].back().unwrap() - 7 * SECOND / 2;
        let shot = ring.snapshot(from, 20 * SECOND).unwrap();
        for track in [0, TWIN] {
            let key = shot.packets.iter().find(|p| p.track == track && p.key).unwrap().time;
            assert!(key <= from && key > from - SECOND / 2, "{track}: {key} para {from}");
        }
        // Se queda atascado: no puede hacer crecer el búfer.
        let before = ring.packets.len();
        for i in 1200..6000 {
            push(&mut ring, 0, i, i % 30 == 0);
        }
        assert!(ring.packets.len() <= before, "{} y antes {before}", ring.packets.len());
        assert_eq!(ring.seconds(), 4.0);
    }

    #[test]
    fn en_disco_da_lo_mismo_y_recicla_huecos() {
        let dir = std::env::temp_dir().join(format!("ek-spool-{}", std::process::id()));
        let spool = Spool::create(&dir).unwrap();
        let mut ring = Ring::new(4 * SECOND, Some(spool));
        fill(&mut ring, 0..3000, 40_000);
        let shot = ring.snapshot(47 * SECOND, 50 * SECOND).unwrap();
        fill(&mut ring, 3000..3600, 40_000);
        verify(&shot);
        let created = ring.spool.as_ref().unwrap().free.lock().unwrap().1;
        assert!(created < 40, "{created} huecos para 4 s");
        drop((shot, ring));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "no debe quedar rastro");
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn paquetes_mayores_que_un_bloque() {
        let mut ring = Ring::new(5 * SECOND, None);
        fill(&mut ring, 0..61, BLOCK + 10);
        verify(&ring.snapshot(0, 2 * SECOND).unwrap());
    }

    #[test]
    fn los_niveles_son_uno_por_segundo() {
        let mut ring = Ring::new(3 * SECOND, None);
        fill(&mut ring, 0..240, 1000);
        assert!(ring.per_second().len() <= 3, "sin audio usa el vídeo");
        for i in 0..16 {
            ring.push_level(i * SECOND / 4, (i * 10) as u8);
        }
        ring.expire(240 * SECOND / 60);
        assert_eq!(ring.per_second(), [70, 110, 150]);
    }
}
