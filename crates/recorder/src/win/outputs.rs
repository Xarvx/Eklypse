//! Los altavoces del equipo: quién suena por cada uno y cómo de fuerte.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::Result;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::core::{Interface, Ref, implement};

use super::apps::Sound;
use super::stream::take_string;

/// Por debajo de esto no suena nada que merezca la pena oír.
pub const FAINT: f32 = 0.002;

/// Alguien con el sonido abierto.
pub struct Session {
    pub pid: u32,
    /// Identificador de los altavoces.
    pub output: Arc<str>,
    control: IAudioSessionControl,
}

impl Session {
    pub fn sound(&self) -> Sound {
        // SAFETY: consulta corriente.
        match unsafe { self.control.GetState() } {
            Ok(state) if state == AudioSessionStateActive => Sound::Playing,
            Ok(state) if state == AudioSessionStateInactive => Sound::Ready,
            _ => Sound::Never,
        }
    }

    /// Lo fuerte que suena ahora mismo según Windows, de 0 a 1.
    pub fn level(&self) -> f32 {
        let read = || -> windows::core::Result<f32> {
            // SAFETY: consultas corrientes.
            unsafe {
                let peak = self.control.cast::<IAudioMeterInformation>()?.GetPeakValue()?;
                // El medidor no cuenta el volumen que se le haya puesto al programa.
                let knob: ISimpleAudioVolume = self.control.cast()?;
                let muted = peak == 0.0 || knob.GetMute()?.as_bool();
                Ok(if muted { 0.0 } else { peak * knob.GetMasterVolume()? })
            }
        };
        read().unwrap_or(0.0)
    }
}

/// Los que tienen el sonido abierto ahora, en cualquier altavoz.
pub fn sessions() -> Result<Vec<Session>> {
    let mut out = Vec::new();
    for (id, device) in active(&enumerator()?)? {
        // SAFETY: llamada COM corriente.
        let manager = unsafe { device.Activate(CLSCTX_ALL, None) };
        // Un dispositivo que se desconecta justo ahora no estropea el resto.
        let _ = manager.and_then(|manager| list(&manager, &id, &mut out));
    }
    Ok(out)
}

fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: llamada COM corriente.
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}

/// Programas que recogen lo que suena en unos altavoces y lo repiten por otros.
/// Oírlos también en los segundos daría eco.
const REPEATERS: [&str; 10] = [
    "audiodg.exe",
    "audiorelay.exe",
    "audiorepeater.exe",
    "cablein_asio_bridge.exe",
    "nvidia broadcast.exe",
    "steelseriessonar.exe",
    "steelseriesggclient.exe",
    "voicemeeter",
    "wavelink",
    "elgato wave link",
];

/// Por qué altavoces, además de los predeterminados, suena algo que hay que oír. Cada
/// sesión es unos altavoces y el programa que los usa.
pub fn beside(main: &str, sessions: &[(Arc<str>, String)]) -> Vec<Arc<str>> {
    let repeats = |exe: &str| REPEATERS.iter().any(|name| exe.starts_with(name));
    let mut out: Vec<Arc<str>> = Vec::new();
    for (output, _) in sessions.iter().filter(|(output, _)| **output != *main) {
        let echo = sessions.iter().any(|(other, exe)| other == output && repeats(exe));
        if !echo && !out.contains(output) {
            out.push(output.clone());
        }
    }
    out
}

/// Los altavoces encendidos.
fn active(all: &IMMDeviceEnumerator) -> Result<Vec<(Arc<str>, IMMDevice)>> {
    // SAFETY: llamadas COM corrientes; los identificadores se copian y se liberan.
    unsafe {
        let devices = all.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..devices.GetCount()? {
            let device = devices.Item(i)?;
            out.push((take_string(device.GetId()?).into(), device));
        }
        Ok(out)
    }
}

fn list(
    manager: &IAudioSessionManager2,
    output: &Arc<str>,
    out: &mut Vec<Session>,
) -> windows::core::Result<()> {
    // SAFETY: llamadas COM corrientes.
    unsafe {
        let sessions = manager.GetSessionEnumerator()?;
        for i in 0..sessions.GetCount()? {
            let Ok(control) = sessions.GetSession(i) else { continue };
            let pid = control.cast::<IAudioSessionControl2>().and_then(|s| s.GetProcessId());
            // El 0 son los sonidos del propio Windows.
            if let Ok(pid @ 1..) = pid {
                out.push(Session { pid, output: output.clone(), control });
            }
        }
        Ok(())
    }
}

/// Todos los altavoces encendidos, con un timbre que avisa si alguien más abre el
/// sonido: preguntarlo cada poco sale mucho más caro.
pub struct Outputs {
    all: IMMDeviceEnumerator,
    list: Vec<Output>,
    news: Arc<AtomicBool>,
}

struct Output {
    id: Arc<str>,
    manager: IAudioSessionManager2,
    bell: IAudioSessionNotification,
}

impl Output {
    fn open(
        id: &Arc<str>,
        device: &IMMDevice,
        news: &Arc<AtomicBool>,
    ) -> windows::core::Result<Self> {
        // SAFETY: llamadas COM corrientes. El timbre se quita al soltarlo.
        unsafe {
            let manager: IAudioSessionManager2 = device.Activate(CLSCTX_ALL, None)?;
            let bell = Bell(news.clone()).into();
            manager.RegisterSessionNotification(&bell)?;
            Ok(Self { id: id.clone(), manager, bell })
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        // SAFETY: empareja con el registro de `open`.
        let _ = unsafe { self.manager.UnregisterSessionNotification(&self.bell) };
    }
}

#[implement(IAudioSessionNotification)]
struct Bell(Arc<AtomicBool>);

impl IAudioSessionNotification_Impl for Bell_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> windows::core::Result<()> {
        self.0.store(true, Ordering::Relaxed);
        Ok(())
    }
}

impl Outputs {
    pub fn new(news: Arc<AtomicBool>) -> Result<Self> {
        Ok(Self { all: enumerator()?, list: Vec::new(), news })
    }

    /// Busca altavoces enchufados o quitados. Dice si ha cambiado algo.
    pub fn look(&mut self) -> Result<bool> {
        let now = active(&self.all)?;
        let before = self.list.len();
        self.list.retain(|o| now.iter().any(|(id, _)| *id == o.id));
        let mut changed = self.list.len() != before;
        for (id, device) in &now {
            if self.list.iter().all(|o| o.id != *id) {
                match Output::open(id, device, &self.news) {
                    Ok(output) => self.list.push(output),
                    Err(e) => log::debug!("no se puede mirar quién suena: {e}"),
                }
                changed = true;
            }
        }
        Ok(changed)
    }

    /// Los predeterminados, si hay alguno.
    pub fn main(&self) -> Option<Arc<str>> {
        // SAFETY: llamadas COM corrientes; el identificador se copia y se libera.
        unsafe {
            let device = self.all.GetDefaultAudioEndpoint(eRender, eConsole).ok()?;
            Some(take_string(device.GetId().ok()?).into())
        }
    }

    pub fn sessions(&self) -> Vec<Session> {
        let mut out = Vec::new();
        for output in &self.list {
            let _ = list(&output.manager, &output.id, &mut out);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(list: &[(&str, &str)]) -> Vec<String> {
        let list: Vec<_> = list.iter().map(|(o, exe)| ((*o).into(), (*exe).into())).collect();
        beside("cascos", &list).iter().map(|o| o.to_string()).collect()
    }

    #[test]
    fn la_llamada_suena_por_otros_altavoces() {
        assert!(found(&[("cascos", "juego.exe"), ("cascos", "discord.exe")]).is_empty());
        let two = [("cascos", "juego.exe"), ("usb", "discord.exe"), ("usb", "musica.exe")];
        assert_eq!(found(&two), ["usb"]);
    }

    #[test]
    fn un_mezclador_virtual_no_hace_eco() {
        let list = [
            ("cascos", "juego.exe"),
            ("virtual", "discord.exe"),
            ("reales", "voicemeeterpro.exe"),
            ("reales", "musica.exe"),
        ];
        assert_eq!(found(&list), ["virtual"]);
    }
}
