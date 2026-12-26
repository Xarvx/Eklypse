//! Registro mínimo en un archivo, compartido por todos los procesos.
//!
//! Se queda en el equipo: Eklypse no envía informes a ninguna parte.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use chrono::Local;
use log::{LevelFilter, Log, Metadata, Record};

/// Al pasar de este tamaño se empieza otro y se conserva el anterior.
const LIMIT: u64 = 512 * 1024;

struct Logger {
    file: Option<Mutex<File>>,
    process: &'static str,
    console: bool,
}

impl Log for Logger {
    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        metadata.target().starts_with("eklypse") || metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &Record<'_>) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let when = Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
        let line = format!("{when} {:5} {}: {}\n", record.level(), self.process, record.args());
        if self.console {
            eprint!("{line}");
        }
        // Una sola escritura por línea: varios procesos comparten el archivo.
        if let Some(Ok(mut file)) = self.file.as_ref().map(Mutex::lock) {
            let _ = file.write_all(line.as_bytes());
        }
    }

    fn flush(&self) {}
}

/// `owner`: este proceso se encarga de que el archivo no crezca sin fin.
pub fn start(path: &Path, process: &'static str, owner: bool) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if owner && fs::metadata(path).is_ok_and(|m| m.len() > LIMIT) {
        let _ = fs::rename(path, path.with_extension("anterior.log"));
    }
    let file = File::options().create(true).append(true).open(path).ok().map(Mutex::new);
    let verbose = std::env::var_os("EKLYPSE_LOG").is_some();
    let logger = Logger { file, process, console: cfg!(debug_assertions) };
    if log::set_boxed_logger(Box::new(logger)).is_ok() {
        log::set_max_level(if verbose { LevelFilter::Debug } else { LevelFilter::Info });
    }
    std::panic::set_hook(Box::new(|info| log::error!("pánico: {info}")));
}
