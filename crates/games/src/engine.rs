//! Reconocer un juego por el motor con el que está hecho.
//!
//! Es el último recurso, para juegos sueltos que ninguna tienda conoce. Basta
//! con mirar qué archivos acompañan al ejecutable.

use std::fs;
use std::path::Path;

/// Bibliotecas que solo lleva un juego.
const LIBRARIES: &[&str] = &[
    "UnityPlayer.dll",
    "GameAssembly.dll",
    "steam_api64.dll",
    "steam_api.dll",
    "EOSSDK-Win64-Shipping.dll",
    "FNA.dll",
    "FNA3D.dll",
    "MonoGame.Framework.dll",
    "love.dll",
    "CryRenderD3D11.dll",
    "galaxy64.dll",
    "PhysXCore64.dll",
    "bink2w64.dll",
    "fmodex64.dll",
];

/// Datos propios de un motor junto al ejecutable.
const DATA: &[&str] = &["data.win", "renpy", "www/data/System.json", "Engine/Binaries"];

pub fn looks_like_a_game(exe: &Path) -> bool {
    let (Some(dir), Some(stem)) = (exe.parent(), exe.file_stem().and_then(|s| s.to_str())) else {
        return false;
    };
    unreal(exe)
        || dir.join(format!("{stem}_Data")).is_dir()
        || dir.join(format!("{stem}.pck")).is_file()
        || LIBRARIES.iter().chain(DATA).any(|name| dir.join(name).exists())
}

/// Unreal deja el ejecutable en `Proyecto/Binaries/Win64`.
fn unreal(exe: &Path) -> bool {
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_ascii_lowercase();
    if stem.ends_with("-win64-shipping") || stem.ends_with("-wingdk-shipping") {
        return true;
    }
    exe.ancestors().nth(3).is_some_and(|root| root.join("Content/Paks").is_dir())
}

/// Carpeta que contiene todo el juego, no solo el ejecutable.
pub fn root(exe: &Path) -> Option<&Path> {
    if unreal(exe) {
        return exe.ancestors().nth(4).filter(|p| p.parent().is_some());
    }
    exe.parent()
}

/// Nombre que Unity guarda junto a los datos: empresa y producto.
pub fn unity_name(exe: &Path) -> Option<String> {
    let stem = exe.file_stem()?.to_str()?;
    let info = fs::read_to_string(exe.with_file_name(format!("{stem}_Data")).join("app.info"));
    let name = info.ok()?.lines().nth(1)?.trim().to_owned();
    (!name.is_empty()).then_some(name)
}

/// Un nombre presentable a partir del ejecutable: `MareaBaja` → `Marea Baja`.
pub fn tidy(stem: &str) -> String {
    let mut stem = stem.trim();
    for tail in ["-Win64-Shipping", "-WinGDK-Shipping", "_x64", "-x64", "64", "_dx11", "_dx12"] {
        stem = stem.strip_suffix(tail).filter(|s| s.len() > 2).unwrap_or(stem);
    }
    let mut out = String::new();
    let mut previous = ' ';
    for ch in stem.chars() {
        let ch = if matches!(ch, '_' | '-') { ' ' } else { ch };
        let edge = previous.is_lowercase() && (ch.is_uppercase() || ch.is_ascii_digit());
        if edge && previous != ' ' {
            out.push(' ');
        }
        if !(ch == ' ' && previous == ' ') {
            out.push(ch);
        }
        previous = ch;
    }
    let mut chars = out.trim().chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_presentables() {
        assert_eq!(tidy("MareaBaja"), "Marea Baja");
        assert_eq!(tidy("Pal-Win64-Shipping"), "Pal");
        assert_eq!(tidy("super_meat_boy"), "Super meat boy");
        assert_eq!(tidy("Hades2"), "Hades 2");
        assert_eq!(tidy("DOOM64"), "DOOM");
        assert_eq!(tidy("n64"), "N 64");
    }

    #[test]
    fn huellas_de_motores() {
        let root = std::env::temp_dir().join(format!("ek-motor-{}", std::process::id()));
        let unity = root.join("unity");
        fs::create_dir_all(unity.join("Juego_Data")).unwrap();
        fs::write(unity.join("Juego_Data/app.info"), "Estudio\nMi Juego\n").unwrap();
        let godot = root.join("godot");
        fs::create_dir_all(&godot).unwrap();
        fs::write(godot.join("Otro.pck"), "").unwrap();
        let plain = root.join("normal");
        fs::create_dir_all(&plain).unwrap();

        assert!(looks_like_a_game(&unity.join("Juego.exe")));
        assert_eq!(unity_name(&unity.join("Juego.exe")).as_deref(), Some("Mi Juego"));
        assert!(looks_like_a_game(&godot.join("Otro.exe")));
        assert!(!looks_like_a_game(&godot.join("Distinto.exe")));
        assert!(!looks_like_a_game(&plain.join("notas.exe")));
        let shipping = root.join("Pal/Pal/Binaries/Win64/Pal-Win64-Shipping.exe");
        assert!(looks_like_a_game(&shipping));
        assert_eq!(super::root(&shipping), Some(root.join("Pal").as_path()));
        fs::remove_dir_all(root).unwrap();
    }
}
