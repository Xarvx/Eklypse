//! Los demás programas que suenan: cuáles hay y qué procesos escuchar de cada
//! uno.
//!
//! Muchos se reparten en varios procesos y el que suena no es el que se ve.
//! Windows deja escuchar un proceso con todo lo que cuelga de él, así que basta
//! con encontrar el que está arriba del todo.

use std::collections::HashMap;
use std::path::PathBuf;

use anyhow::Result;
use windows::Win32::Foundation::{FILETIME, HWND, LPARAM};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Threading::{
    GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetWindow, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsWindowVisible,
};
use windows::core::{BOOL, PWSTR};

use super::{Owned, Runtime, outputs};

/// Un programa abierto que se puede elegir.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    /// Su ejecutable, en minúsculas y sin ruta.
    pub exe: String,
    /// La ruta completa, o solo su nombre si Windows no la dice.
    pub path: PathBuf,
    pub sound: Sound,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sound {
    /// Está abierto y nada más.
    Never,
    /// Tiene el sonido preparado, aunque ahora calle.
    Ready,
    Playing,
}

/// Los programas abiertos, sin contar el juego ni Eklypse. Tarda: mejor desde un
/// hilo aparte, y nunca desde el de una ventana, donde COM no lo permite.
pub fn programs(game: u32) -> Vec<Program> {
    list(game).unwrap_or_else(|e| {
        log::warn!("no se pudieron listar los programas: {e:#}");
        Vec::new()
    })
}

fn list(game: u32) -> Result<Vec<Program>> {
    let _runtime = Runtime::start()?;
    let table = Processes::now()?;
    let me = table.owner(std::process::id()).map(|p| p.exe.clone());
    let system = std::env::var_os("SystemRoot").map_or_else(|| r"C:\Windows".into(), PathBuf::from);
    let sounding = outputs::sessions()?.into_iter().map(|s| (s.pid, s.sound()));
    let shown = visible().into_iter().map(|pid| (pid, Sound::Never));
    let mut out: Vec<Program> = Vec::new();
    for (pid, sound) in sounding.filter(|s| s.1 > Sound::Never).chain(shown) {
        let Some(owner) = table.owner(pid) else { continue };
        if Some(&owner.exe) == me.as_ref() || table.under(pid, game) {
            continue;
        }
        if let Some(known) = out.iter_mut().find(|p| p.exe == owner.exe) {
            known.sound = known.sound.max(sound);
            continue;
        }
        let path = image(owner.pid).unwrap_or_else(|| owner.exe.clone().into());
        // El escritorio y los ajustes de Windows tienen ventana y no suenan.
        if sound > Sound::Never || !path.starts_with(&system) {
            out.push(Program { exe: owner.exe.clone(), path, sound });
        }
    }
    Ok(out)
}

/// Procesos con alguna ventana a la vista.
fn visible() -> Vec<u32> {
    unsafe extern "system" fn each(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: `list` es el vector de abajo, que nadie más toca mientras tanto.
        // El resto son consultas que admiten ventanas ya cerradas.
        unsafe {
            let mut cloaked = 0u32;
            let into = (&raw mut cloaked).cast();
            let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, into, size_of::<u32>() as u32);
            let owned = GetWindow(window, GW_OWNER).is_ok_and(|w| !w.is_invalid());
            let shown = IsWindowVisible(window).as_bool() && cloaked == 0 && !owned;
            if shown && GetWindowTextLengthW(window) > 0 {
                let mut pid = 0;
                GetWindowThreadProcessId(window, Some(&mut pid));
                (*(list.0 as *mut Vec<u32>)).push(pid);
            }
        }
        true.into()
    }
    let mut out = Vec::new();
    // SAFETY: la función se llama solo durante `EnumWindows`, con `out` vivo.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM((&raw mut out) as isize));
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Process {
    pid: u32,
    parent: u32,
    exe: String,
}

/// Los procesos que hay abiertos ahora.
pub type Processes = Table<fn(u32, u32) -> bool>;

impl Processes {
    pub fn now() -> Result<Self> {
        Self::read(started_before)
    }
}

/// Todos los procesos y quién abrió a quién.
pub struct Table<F> {
    all: HashMap<u32, Process>,
    /// ¿Es el primero más antiguo que el segundo? Windows reutiliza los números:
    /// si el que abrió a otro ya se ha cerrado, el suyo puede ser de cualquiera.
    older: F,
}

impl<F: Fn(u32, u32) -> bool> Table<F> {
    fn read(older: F) -> Result<Self> {
        let mut all = HashMap::new();
        // SAFETY: `entry` lleva su tamaño, como pide la función.
        unsafe {
            let list = Owned(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?);
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut more = Process32FirstW(list.0, &mut entry).is_ok();
            while more {
                let end = entry.szExeFile.iter().position(|c| *c == 0);
                let name = &entry.szExeFile[..end.unwrap_or(entry.szExeFile.len())];
                let exe = String::from_utf16_lossy(name).to_lowercase();
                let (pid, parent) = (entry.th32ProcessID, entry.th32ParentProcessID);
                all.insert(pid, Process { pid, parent, exe });
                more = Process32NextW(list.0, &mut entry).is_ok();
            }
        }
        Ok(Self { all, older })
    }

    fn parent(&self, of: &Process) -> Option<&Process> {
        self.all.get(&of.parent).filter(|p| p.pid != of.pid && (self.older)(p.pid, of.pid))
    }

    /// Un proceso, quien lo abrió, quien abrió a ese…
    fn line(&self, pid: u32) -> impl Iterator<Item = &Process> {
        std::iter::successors(self.all.get(&pid), |p| self.parent(p)).take(32)
    }

    /// Programa al que pertenece un proceso.
    fn owner(&self, pid: u32) -> Option<&Process> {
        let mut line = self.line(pid).peekable();
        let mut last = line.next()?;
        while let Some(up) = line.next_if(|up| up.exe == last.exe || helps(&last.exe, &up.exe)) {
            last = up;
        }
        Some(last)
    }

    /// El ejecutable de ese programa.
    pub fn program(&self, pid: u32) -> Option<String> {
        Some(self.owner(pid)?.exe.clone())
    }

    /// Procesos de un programa que no ha abierto él mismo.
    fn roots(&self, exe: &str) -> impl Iterator<Item = u32> {
        self.all
            .values()
            .filter(move |p| p.exe == exe && self.parent(p).is_none_or(|up| up.exe != exe))
            .map(|p| p.pid)
    }

    /// Si un proceso cuelga de otro, o es él mismo. El 0 no es ninguno: es lo que se dice
    /// cuando no hay un juego.
    pub fn under(&self, pid: u32, top: u32) -> bool {
        top != 0 && self.line(pid).any(|p| p.pid == top)
    }

    /// Los demás que suenan. `apart` ya se escucha por su lado, o no se tiene que oír, y
    /// los programas de `off` tampoco. Quien los haya abierto a ellos los traería
    /// consigo, así que se queda fuera.
    pub fn rest(&self, sounding: &[u32], apart: &[u32], off: &[String]) -> Vec<u32> {
        let quiet: Vec<u32> = off.iter().flat_map(|exe| self.roots(exe)).collect();
        let clear = |pid: &u32| {
            self.owner(*pid).is_some_and(|program| !off.contains(&program.exe))
                && !apart.iter().any(|top| self.under(*pid, *top))
                && !apart.iter().chain(&quiet).any(|low| self.under(*low, *pid))
        };
        self.tops(sounding.iter().copied().filter(clear).collect())
    }

    /// Deja solo los de arriba: escuchando a uno ya se oye todo lo que cuelga de él.
    fn tops(&self, mut list: Vec<u32>) -> Vec<u32> {
        list.sort_unstable();
        list.dedup();
        let all = list.clone();
        list.retain(|pid| !all.iter().any(|top| top != pid && self.under(*pid, *top)));
        list
    }

    /// Qué escuchar para oír cada programa y nada más. El juego va aparte y no
    /// puede sonar dos veces.
    pub fn targets(
        &self,
        wanted: &[String],
        game: u32,
        sounding: impl Fn() -> Vec<u32>,
    ) -> Vec<(String, u32)> {
        let mut out: Vec<(String, u32)> = Vec::new();
        for exe in wanted {
            // Lo que cuelga del juego ya se oye con él.
            let (above, clear): (Vec<u32>, Vec<u32>) = self
                .roots(exe)
                .filter(|pid| !self.under(*pid, game))
                .partition(|pid| self.under(game, *pid));
            out.extend(clear.into_iter().map(|pid| (exe.clone(), pid)));
            if !above.is_empty() {
                // El juego lo ha abierto este programa, y escucharlo entero lo
                // traería otra vez. Se buscan los procesos suyos que suenan.
                let own = sounding().into_iter().filter(|pid| {
                    !self.under(*pid, game)
                        && !self.under(game, *pid)
                        && above.iter().any(|top| self.under(*pid, *top))
                        && self.owner(*pid).is_some_and(|p| p.exe == *exe)
                });
                out.extend(own.map(|pid| (exe.clone(), pid)));
            }
        }
        let tops = self.tops(out.iter().map(|(_, pid)| *pid).collect());
        out.sort_by_key(|(_, pid)| *pid);
        out.dedup_by_key(|(_, pid)| *pid);
        out.retain(|(_, pid)| tops.contains(pid));
        out
    }
}

/// Procesos auxiliares, que suenan en nombre de quien los abrió.
fn helps(exe: &str, parent: &str) -> bool {
    let shells = ["explorer.exe", "svchost.exe", "services.exe", "sihost.exe"];
    ["helper", "webview", "webengine", "subprocess"].iter().any(|word| exe.contains(word))
        && !shells.contains(&parent)
}

fn started_before(first: u32, second: u32) -> bool {
    match (started(first), started(second)) {
        (Some(a), Some(b)) => a <= b,
        // Windows no lo dice de los suyos.
        _ => true,
    }
}

/// Un proceso con el permiso mínimo que existe.
fn open(pid: u32) -> Option<Owned> {
    // SAFETY: consulta corriente; el handle se cierra al soltarlo.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok().map(Owned)
}

fn started(pid: u32) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [born, end, kernel, user] = &mut times;
    let process = open(pid)?;
    // SAFETY: escribe en variables locales.
    unsafe { GetProcessTimes(process.0, born, end, kernel, user) }.ok()?;
    Some(u64::from(born.dwHighDateTime) << 32 | u64::from(born.dwLowDateTime))
}

fn image(pid: u32) -> Option<PathBuf> {
    let process = open(pid)?;
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: `len` lleva el tamaño del búfer y vuelve con lo escrito.
    unsafe {
        let into = PWSTR(path.as_mut_ptr());
        QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, into, &mut len).ok()?;
    }
    Some(String::from_utf16_lossy(&path[..len as usize]).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(list: &[(u32, u32, &str)]) -> Processes {
        let all = list
            .iter()
            .map(|&(pid, parent, exe)| (pid, Process { pid, parent, exe: exe.into() }))
            .collect();
        Table { all, older: |_, _| true }
    }

    fn found(t: &Processes, wanted: &[&str], game: u32, sounding: &[u32]) -> Vec<u32> {
        let wanted: Vec<String> = wanted.iter().map(|s| (*s).into()).collect();
        t.targets(&wanted, game, || sounding.to_vec()).into_iter().map(|(_, pid)| pid).collect()
    }

    #[test]
    fn basta_con_escuchar_el_proceso_de_arriba() {
        let t = table(&[
            (4, 0, "system"),
            (10, 4, "explorer.exe"),
            (20, 10, "llamadas.exe"),
            (21, 20, "llamadas.exe"),
            (22, 20, "llamadas.exe"),
            (30, 10, "juego.exe"),
            (40, 10, "musica.exe"),
        ]);
        assert_eq!(found(&t, &["llamadas.exe"], 30, &[21]), [20]);
        assert_eq!(found(&t, &["llamadas.exe", "musica.exe"], 30, &[]), [20, 40]);
        assert!(found(&t, &["no-esta.exe"], 30, &[]).is_empty());
        assert!(found(&t, &["juego.exe"], 30, &[]).is_empty(), "el juego ya va aparte");
    }

    #[test]
    fn el_juego_no_suena_dos_veces() {
        // La tienda ha abierto el juego y suena a través de su ayudante.
        let t = table(&[
            (20, 1, "tienda.exe"),
            (21, 20, "tiendawebhelper.exe"),
            (22, 21, "tiendawebhelper.exe"),
            (30, 20, "juego.exe"),
            (31, 30, "tienda.exe"),
        ]);
        assert_eq!(found(&t, &["tienda.exe"], 30, &[22, 30, 31]), [22]);
        assert!(found(&t, &["tienda.exe"], 30, &[]).is_empty(), "calla hasta que suene");
        // Si quien suena es justo quien abrió el juego, no hay forma de separarlos.
        assert!(found(&t, &["tienda.exe"], 30, &[20]).is_empty());
        // Otro juego, abierto por su cuenta.
        assert_eq!(found(&t, &["tienda.exe"], 99, &[]), [20]);
    }

    #[test]
    fn uno_dentro_de_otro_cuenta_una_vez() {
        let t = table(&[(20, 1, "a.exe"), (21, 20, "b.exe"), (22, 21, "b.exe")]);
        assert_eq!(found(&t, &["b.exe", "a.exe"], 0, &[]), [20]);
    }

    #[test]
    fn todo_lo_demas_menos_lo_apagado() {
        let t = table(&[
            (10, 4, "explorer.exe"),
            (20, 10, "llamadas.exe"),
            (21, 20, "llamadas.exe"),
            (30, 10, "juego.exe"),
            (31, 30, "motor.exe"),
            (40, 10, "navegador.exe"),
            (41, 40, "navegador.exe"),
            (50, 20, "navegador.exe"),
            (60, 10, "musica.exe"),
            (61, 60, "musicahelper.exe"),
        ]);
        let all = [10, 21, 31, 41, 50, 60, 61, 99];
        let rest = |apart: &[u32], off: &[&str]| {
            let off: Vec<String> = off.iter().map(|s| (*s).into()).collect();
            t.rest(&all, apart, &off)
        };
        // El escritorio lo ha abierto todo: escucharlo a él traería también el juego.
        assert_eq!(rest(&[30], &[]), [21, 41, 50, 60]);
        assert_eq!(rest(&[30, 20], &[]), [41, 60], "lo que cuelga de un elegido va con él");
        assert_eq!(rest(&[30], &["llamadas.exe"]), [41, 50, 60], "abrir un enlace no lo calla");
        assert_eq!(rest(&[30], &["llamadas.exe", "musica.exe"]), [41, 50]);
        assert_eq!(rest(&[30], &["navegador.exe"]), [21, 60]);
        // Un programa que ha abierto a otro apagado no se puede oír sin él.
        let t = table(&[(20, 1, "a.exe"), (21, 20, "b.exe"), (22, 21, "a.exe")]);
        assert!(t.rest(&[20, 21], &[], &["b.exe".into()]).is_empty());
        assert_eq!(t.rest(&[20, 21], &[], &["a.exe".into()]), [21; 0]);
    }

    #[test]
    fn los_ayudantes_suenan_en_nombre_de_su_programa() {
        let t = table(&[
            (10, 4, "explorer.exe"),
            (20, 10, "correo.exe"),
            (21, 20, "msedgewebview2.exe"),
            (22, 21, "msedgewebview2.exe"),
            (30, 10, "otrohelper.exe"),
            (40, 20, "navegador.exe"),
        ]);
        let owner = |pid| t.owner(pid).unwrap().exe.as_str();
        assert_eq!(owner(22), "correo.exe");
        assert_eq!(owner(30), "otrohelper.exe", "no es cosa del escritorio");
        assert_eq!(owner(40), "navegador.exe", "abrir un enlace no lo hace suyo");
    }

    #[test]
    fn un_numero_reutilizado_no_confunde() {
        // El instalador (21) abrió el programa y se cerró; su número es ahora de
        // un hijo.
        let mut t = table(&[(20, 21, "a.exe"), (21, 20, "a.exe")]);
        assert!(found(&t, &["a.exe"], 0, &[]).is_empty(), "sin mirar la hora no se sabe");
        t.older = |a, b| (a, b) == (20, 21);
        assert_eq!(found(&t, &["a.exe"], 0, &[]), [20]);
    }

    #[test]
    fn la_lista_de_verdad_se_puede_leer() {
        let t = Processes::now().unwrap();
        let me = std::process::id();
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().to_string_lossy().to_lowercase();
        assert_eq!(t.all[&me].exe, name);
        assert!(t.line(me).count() > 1, "alguien ha abierto esta prueba");
        assert!(t.roots(&name).any(|pid| t.under(me, pid)));
        assert_eq!(image(me), Some(exe));
        assert!(programs(0).iter().all(|p| p.exe != name), "uno mismo no se ofrece");
    }
}
