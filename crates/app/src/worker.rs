//! Procesos hijos que hablan JSON por líneas.

use std::io::{self, BufReader};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::thread;

use eklypse_core::protocol::{receive, send};
use serde::Serialize;
use serde::de::DeserializeOwned;

/// Otra copia de Eklypse haciendo una tarea concreta. Al soltarlo se cierra su
/// entrada, que es la señal para que termine por las buenas.
pub struct Worker {
    child: Child,
    input: ChildStdin,
}

impl Worker {
    /// `inbox` recibe cada mensaje y, al final, `None`.
    pub fn start<T: DeserializeOwned + 'static>(
        mode: &str,
        inbox: impl Fn(Option<T>) + Send + 'static,
    ) -> io::Result<Self> {
        let mut command = Command::new(std::env::current_exe()?);
        command.arg(mode).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = command.spawn()?;
        let missing = || io::Error::other("sin tuberías");
        let (input, output) = (child.stdin.take(), child.stdout.take());
        let (input, output) = (input.ok_or_else(missing)?, output.ok_or_else(missing)?);
        thread::Builder::new().name(mode.into()).stack_size(128 * 1024).spawn(move || {
            for message in receive(BufReader::new(output)) {
                inbox(Some(message));
            }
            inbox(None);
        })?;
        Ok(Self { child, input })
    }

    pub fn id(&self) -> u32 {
        self.child.id()
    }

    /// Un fallo significa que el proceso ya no está; de eso avisa el `None`.
    pub fn send(&mut self, message: &impl Serialize) {
        if let Err(e) = send(&mut self.input, message) {
            log::debug!("mensaje sin entregar: {e}");
        }
    }

    /// Cierra su entrada y espera a que acabe lo que tenga entre manos.
    pub fn finish(self) {
        let Self { mut child, input } = self;
        drop(input);
        let _ = child.wait();
    }
}
