//! Instalar, actualizar y desinstalar. Todo es del usuario: no hace falta permiso de
//! administrador, ni hay más instalador que el propio programa.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::time::Duration;
use std::{fs, io, thread};

use eklypse_core::news::VERSION;
use eklypse_core::paths::Paths;
use eklypse_core::store::{Store, write_atomic};
use windows::Win32::Foundation::{CloseHandle, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, IPersistFile, STGM_READ,
};
use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT,
    SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify, SHGetKnownFolderPath, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetWindowThreadProcessId, PostThreadMessageW, WM_QUIT,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};
use windows_registry::CURRENT_USER;

use super::instance;

const EXE: &str = "eklypse.exe";
/// La versión anterior, apartada mientras siga en marcha.
const OLD: &str = "eklypse.anterior.exe";
const LINK: &str = "Eklypse.lnk";
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

/// Lo que acompaña al programa. Sus licencias piden que viajen juntos.
const PAPERS: [(&str, &[u8]); 3] = [
    ("LICENSE.txt", include_bytes!("../../../../LICENSE")),
    ("CREDITS.md", include_bytes!("../../../../CREDITS.md")),
    ("LICENSES-THIRD-PARTY.txt", include_bytes!("../../../../LICENSES-THIRD-PARTY.txt")),
];

/// Dónde va cada cosa.
pub struct Places {
    pub dir: PathBuf,
    desktop: PathBuf,
    menu: PathBuf,
    /// Clave con la que Windows lo enseña en «Aplicaciones».
    key: String,
}

fn known(id: &GUID) -> Option<PathBuf> {
    // SAFETY: la cadena la reserva Windows y se libera tras copiarla.
    unsafe {
        let text = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let path = text.to_string().ok().map(PathBuf::from);
        CoTaskMemFree(Some(text.0.cast::<c_void>()));
        path
    }
}

impl Places {
    /// `EKLYPSE_SETUP` lo lleva todo a otra carpeta, para probar sin instalar nada.
    pub fn discover() -> io::Result<Self> {
        if let Some(root) = std::env::var_os("EKLYPSE_SETUP").map(PathBuf::from) {
            return Ok(Self {
                dir: root.join("programa"),
                desktop: root.join("escritorio"),
                menu: root.join("menu"),
                key: r"Software\Eklypse-prueba".into(),
            });
        }
        let find = |id| known(id).ok_or_else(|| io::Error::other("faltan carpetas de Windows"));
        Ok(Self {
            dir: find(&FOLDERID_LocalAppData)?.join("Programs").join("Eklypse"),
            desktop: find(&FOLDERID_Desktop)?,
            menu: find(&FOLDERID_Programs)?,
            key: r"Software\Microsoft\Windows\CurrentVersion\Uninstall\Eklypse".into(),
        })
    }

    pub fn exe(&self) -> PathBuf {
        self.dir.join(EXE)
    }

    /// Copia este mismo programa a su sitio y lo da a conocer a Windows.
    pub fn install(&self, source: &Path, desktop: bool) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        if !same(source, &self.exe()) {
            replace(source, &self.exe())?;
        }
        self.papers()?;
        link(&self.menu.join(LINK), &self.exe())?;
        if desktop {
            link(&self.desktop.join(LINK), &self.exe())?;
        }
        self.register().map_err(io::Error::other)?;
        // SAFETY: aviso general, sin datos.
        unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
        Ok(())
    }

    fn papers(&self) -> io::Result<()> {
        PAPERS.iter().try_for_each(|(name, text)| write_atomic(&self.dir.join(name), text))
    }

    fn register(&self) -> windows_registry::Result<()> {
        let key = CURRENT_USER.create(&self.key)?;
        let exe = self.exe().display().to_string();
        let size = fs::metadata(self.exe()).map_or(0, |m| m.len() / 1024);
        for (name, value) in [
            ("DisplayName", "Eklypse".to_owned()),
            ("DisplayVersion", VERSION.to_owned()),
            ("Publisher", "iXarvox".to_owned()),
            ("DisplayIcon", exe.clone()),
            ("InstallLocation", self.dir.display().to_string()),
            ("URLInfoAbout", env!("CARGO_PKG_REPOSITORY").to_owned()),
            ("UninstallString", format!("\"{exe}\" --uninstall")),
        ] {
            key.set_string(name, value)?;
        }
        key.set_u32("EstimatedSize", size as u32)?;
        key.set_u32("NoModify", 1)?;
        key.set_u32("NoRepair", 1)
    }

    /// Quita el programa y todo lo que `install` dejó fuera de su carpeta.
    pub fn remove(&self) -> io::Result<()> {
        let exe = self.exe();
        for shortcut in [self.menu.join(LINK), self.desktop.join(LINK)] {
            // Uno que apunte a otra copia no es nuestro.
            if target(&shortcut).is_some_and(|t| same(&t, &exe)) {
                fs::remove_file(shortcut)?;
            }
        }
        let _ = CURRENT_USER.remove_tree(&self.key);
        // Y el arranque con Windows, si no es el de otra copia.
        if let Ok(run) = CURRENT_USER.create(RUN)
            && run.get_string("Eklypse").is_ok_and(|l| l.contains(&*exe.to_string_lossy()))
        {
            let _ = run.remove_value("Eklypse");
        }
        for name in PAPERS.iter().map(|p| p.0).chain([OLD]) {
            let _ = fs::remove_file(self.dir.join(name));
        }
        if fs::remove_file(&exe).is_err() && exe.exists() {
            // Es el que se está ejecutando: Windows deja moverlo, pero no borrarlo.
            let away = format!("eklypse-{}.exe", std::process::id());
            fs::rename(&exe, std::env::temp_dir().join(away))?;
        }
        // Solo si no queda nada más dentro.
        let _ = fs::remove_dir(&self.dir);
        Ok(())
    }
}

fn same(a: &Path, b: &Path) -> bool {
    let plain = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    plain(a).as_os_str().eq_ignore_ascii_case(plain(b).as_os_str())
}

/// Pone un programa en el sitio de otro, que puede estar en marcha. Si algo falla, el de
/// antes sigue donde estaba.
pub fn replace(source: &Path, target: &Path) -> io::Result<()> {
    let (fresh, old) = (target.with_extension("nuevo"), target.with_file_name(OLD));
    fs::copy(source, &fresh)?;
    if fs::metadata(&fresh)?.len() != fs::metadata(source)?.len() {
        let _ = fs::remove_file(&fresh);
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let there = target.exists();
    if there {
        // Puede quedar uno de otra vez, todavía en marcha.
        if fs::remove_file(&old).is_err() && old.exists() {
            fs::rename(&old, old.with_extension(format!("{}", std::process::id())))?;
        }
        fs::rename(target, &old)?;
    }
    let placed = fs::rename(&fresh, target);
    if placed.is_err() {
        let _ = fs::remove_file(&fresh);
        if there {
            let _ = fs::rename(&old, target);
        }
    }
    placed
}

/// Cambia este programa por el que se ha descargado. Falta volver a abrirlo.
pub fn update(paths: &Paths) -> io::Result<()> {
    let fresh = paths.update();
    if !fs::read(&fresh)?.starts_with(b"MZ") {
        return Err(io::ErrorKind::InvalidData.into());
    }
    replace(&fresh, &std::env::current_exe()?)?;
    let _ = fs::remove_file(fresh);
    Ok(())
}

/// Borra lo que quedara de la versión anterior, cuando termine de cerrarse.
pub fn sweep() {
    let Ok(exe) = std::env::current_exe() else { return };
    let old = exe.with_file_name(OLD);
    if !old.exists() {
        return;
    }
    thread::spawn(move || {
        for _ in 0..30 {
            if fs::remove_file(&old).is_ok() {
                return;
            }
            thread::sleep(Duration::from_secs(1));
        }
    });
}

/// Recién actualizado: que Windows sepa qué versión es, si está instalado.
pub fn upgraded() -> io::Result<()> {
    let places = Places::discover()?;
    if !same(&std::env::current_exe()?, &places.exe()) {
        return Ok(());
    }
    places.papers()?;
    places.register().map_err(io::Error::other)
}

/// Cierra el Eklypse que esté en marcha, dejando que termine sus archivos. Vale para
/// cualquier versión.
pub fn close(config: &Path) -> io::Result<()> {
    const PATIENCE: u32 = 20_000;
    // SAFETY: la ventana puede desaparecer en cualquier momento; todas las llamadas lo
    // admiten. El handle se cierra una vez.
    unsafe {
        let Ok(window) = FindWindowW(&HSTRING::from(instance(config)), PCWSTR::null()) else {
            return Ok(());
        };
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(window, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) else { return Ok(()) };
        let asked = PostThreadMessageW(thread, WM_QUIT, WPARAM(0), LPARAM(0));
        let done = asked.is_ok() && WaitForSingleObject(process, PATIENCE).0 == 0;
        let _ = CloseHandle(process);
        if done { Ok(()) } else { Err(io::ErrorKind::TimedOut.into()) }
    }
}

/// Borra perfiles y ajustes. Los clips, nunca.
pub fn forget(paths: &Paths) -> io::Result<()> {
    // Nadie debería guardar clips entre los ajustes, pero si es así no se borran.
    let store = Store::new(&paths.config);
    let clips: Vec<PathBuf> =
        store.load_profiles().into_iter().filter_map(|p| p.storage.folder).collect();
    for dir in [&paths.cache, &paths.config] {
        if dir.exists() && !clips.iter().any(|c| c.starts_with(dir)) {
            fs::remove_dir_all(dir)?;
        }
    }
    Ok(())
}

fn shell_link() -> windows::core::Result<IShellLinkW> {
    // SAFETY: creación estándar de un objeto COM, usado en este mismo hilo.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
    }
}

/// Crea un acceso directo, o lo cambia si ya había uno.
fn link(at: &Path, exe: &Path) -> io::Result<()> {
    let make = || -> windows::core::Result<()> {
        let link = shell_link()?;
        // SAFETY: las cadenas viven durante cada llamada.
        unsafe {
            link.SetPath(&HSTRING::from(exe))?;
            link.SetWorkingDirectory(&HSTRING::from(exe.parent().unwrap_or(exe)))?;
            link.SetIconLocation(&HSTRING::from(exe), 0)?;
            link.SetDescription(&HSTRING::from("Eklypse"))?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(at), true)
        }
    };
    make().map_err(io::Error::other)
}

/// A dónde lleva un acceso directo.
fn target(shortcut: &Path) -> Option<PathBuf> {
    if !shortcut.is_file() {
        return None;
    }
    let link = shell_link().ok()?;
    let mut path = [0u16; 1024];
    // SAFETY: el búfer se pasa con su tamaño.
    unsafe {
        link.cast::<IPersistFile>().ok()?.Load(&HSTRING::from(shortcut), STGM_READ).ok()?;
        link.GetPath(&mut path, std::ptr::null_mut(), 0).ok()?;
    }
    let len = path.iter().position(|c| *c == 0)?;
    (len > 0).then(|| String::from_utf16_lossy(&path[..len]).into())
}

pub fn launch(exe: &Path) -> io::Result<()> {
    std::process::Command::new(exe).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bench(name: &str) -> (PathBuf, Places) {
        let root = std::env::temp_dir().join(format!("eklypse-pon-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for dir in ["escritorio", "menu"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        let places = Places {
            dir: root.join("programa"),
            desktop: root.join("escritorio"),
            menu: root.join("menu"),
            key: format!(r"Software\Eklypse-prueba-{name}-{}", std::process::id()),
        };
        (root, places)
    }

    #[test]
    fn instalar_actualizar_y_quitar() {
        let (root, places) = bench("ciclo");
        let setup = root.join("Eklypse-Setup.exe");
        fs::write(&setup, b"MZ uno").unwrap();
        places.install(&setup, true).unwrap();
        assert_eq!(fs::read(places.exe()).unwrap(), b"MZ uno");
        assert!(places.dir.join("LICENSE.txt").is_file());
        for dir in [&places.menu, &places.desktop] {
            assert!(same(&target(&dir.join(LINK)).unwrap(), &places.exe()));
        }
        let key = CURRENT_USER.open(&places.key).unwrap();
        assert_eq!(key.get_string("DisplayVersion").unwrap(), VERSION);
        drop(key);

        // Encima de la anterior, y sin volver a poner el del escritorio si se quitó.
        fs::write(&setup, b"MZ dos").unwrap();
        fs::remove_file(places.desktop.join(LINK)).unwrap();
        places.install(&setup, false).unwrap();
        assert_eq!(fs::read(places.exe()).unwrap(), b"MZ dos");
        assert_eq!(fs::read(places.dir.join(OLD)).unwrap(), b"MZ uno");
        assert!(!places.desktop.join(LINK).exists());

        // El acceso directo de otra copia y los archivos ajenos se respetan.
        link(&places.desktop.join(LINK), &setup).unwrap();
        fs::write(places.dir.join("mío.txt"), "hola").unwrap();
        places.remove().unwrap();
        assert!(!places.exe().exists() && !places.menu.join(LINK).exists());
        assert!(places.desktop.join(LINK).exists() && places.dir.join("mío.txt").exists());
        assert!(CURRENT_USER.open(&places.key).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn si_no_se_puede_cambiar_sigue_el_de_antes() {
        let (root, places) = bench("fallo");
        fs::create_dir_all(&places.dir).unwrap();
        fs::write(places.exe(), b"MZ uno").unwrap();
        assert!(replace(&root.join("no existe"), &places.exe()).is_err());
        assert_eq!(fs::read(places.exe()).unwrap(), b"MZ uno");

        let paths = Paths::under(&root.join("casa"));
        fs::create_dir_all(paths.update().parent().unwrap()).unwrap();
        fs::write(paths.update(), "<html>error</html>").unwrap();
        assert_eq!(update(&paths).unwrap_err().kind(), io::ErrorKind::InvalidData);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn un_programa_en_marcha_se_puede_cambiar() {
        let (root, places) = bench("vivo");
        fs::create_dir_all(&places.dir).unwrap();
        let system = PathBuf::from(std::env::var("SystemRoot").unwrap()).join("System32");
        fs::copy(system.join("ping.exe"), places.exe()).unwrap();
        let quiet = std::process::Stdio::null;
        let mut child = std::process::Command::new(places.exe())
            .args(["-n", "20", "127.0.0.1"])
            .stdout(quiet())
            .spawn()
            .unwrap();
        let fresh = root.join("nuevo.exe");
        fs::write(&fresh, b"MZ nuevo").unwrap();
        replace(&fresh, &places.exe()).unwrap();
        assert_eq!(fs::read(places.exe()).unwrap(), b"MZ nuevo");
        assert!(child.try_wait().unwrap().is_none(), "el de antes sigue");
        child.kill().unwrap();
        child.wait().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
