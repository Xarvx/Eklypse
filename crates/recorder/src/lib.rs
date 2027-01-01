//! El grabador: del juego a un búfer de vídeo comprimido y de ahí al disco.
//!
//! Todo ocurre en la GPU salvo mover los paquetes ya comprimidos. Vive en su
//! propio proceso, que solo existe mientras hay un juego abierto.

mod cadence;
mod mix;
mod nal;
mod ring;
mod save;
mod split;

#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::{
    Device, Ear, Listener, Pads, Program, Sound, controls, encoders, microphones, programs, remix,
    run, shoot, text, voices,
};

#[cfg(not(windows))]
mod other {
    use std::sync::mpsc::Receiver;

    use eklypse_core::protocol::{Order, Problem, Report, Shot, ShotReply};

    /// Aún no hay captura fuera de Windows: responde con claridad y termina.
    pub fn run(orders: Receiver<Order>, report: impl Fn(Report) + Send + Sync + 'static) {
        for order in orders {
            match order {
                Order::Start(_) => report(Report::Failed(Problem::NotSupported)),
                Order::Stop => return,
                _ => {}
            }
        }
    }

    pub fn shoot(_: &Shot) -> ShotReply {
        ShotReply::Failed(Problem::NotSupported)
    }
}

#[cfg(not(windows))]
pub use other::{run, shoot};

/// Unidad de tiempo interna: 100 ns, la que usan Windows y Media Foundation.
pub(crate) const SECOND: i64 = 10_000_000;
