//! Nombres de archivo y formato de duraciones, tamaños y fechas.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};

use crate::i18n::{Lang, T};

/// Lo que va escrito dentro de una captura de pantalla para reconocerla después.
pub mod shot {
    pub const TOOL: &str = "Software";
    /// Con lo que empieza el nombre de quien la hizo.
    pub const MAKER: &str = "Eklypse";
    /// Con la forma de [`super::DATE`].
    pub const DATE: &str = "Creation Time";
    pub const GAME: &str = "Eklypse Game";
    pub const GAME_ID: &str = "Eklypse Game Id";
}

/// Cómo se escribe la fecha dentro de los archivos.
pub const DATE: &str = "%Y-%m-%dT%H:%M:%S";

/// Aplica la plantilla y devuelve un nombre válido en cualquier sistema.
pub fn file_stem(template: &str, game: &str, profile: &str, when: DateTime<Local>) -> String {
    let name = template
        .replace("{game}", game)
        .replace("{profile}", profile)
        .replace("{date}", &when.format("%Y-%m-%d").to_string())
        .replace("{time}", &when.format("%H-%M-%S").to_string());
    sanitize(&name)
}

/// Quita lo que Windows no admite en un nombre. Se aplica también en Linux para
/// que los clips se puedan mover entre sistemas.
pub fn sanitize(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        let ch = match ch {
            '<' | '>' | '"' | '|' | '?' | '*' | '/' | '\\' => ' ',
            ':' => ' ',
            c if c.is_control() => ' ',
            c => c,
        };
        if ch != ' ' || !out.ends_with(' ') {
            out.push(ch);
        }
    }
    // Windows descarta en silencio los puntos y espacios finales.
    let mut out: String = out.trim().trim_end_matches(['.', ' ']).chars().take(120).collect();
    out.truncate(out.trim_end_matches(['.', ' ']).len());
    if out.is_empty() {
        return "Clip".into();
    }
    let base = out.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.as_bytes()[3].is_ascii_digit());
    if reserved { format!("_{out}") } else { out }
}

/// Título puesto a mano que lleva el nombre de un archivo, si es que lleva uno: los que
/// pone Eklypse tienen la fecha o son solo el juego.
pub fn given_name<'a>(name: &'a str, game: &str, when: DateTime<Local>) -> Option<&'a str> {
    let (date, time) = (when.format("%Y-%m-%d").to_string(), when.format("%H-%M-%S").to_string());
    let game = sanitize(game);
    let rest = name.strip_prefix(game.as_str()).unwrap_or(name).trim();
    let numbered = rest.strip_prefix('(').and_then(|r| r.strip_suffix(')'));
    let own = rest.is_empty() || numbered.is_some_and(|n| n.parse::<u32>().is_ok());
    (!own && !name.contains(&date) && !name.contains(&time)).then_some(name)
}

/// Deja un texto listo para compararlo sin que importen mayúsculas ni tildes.
pub fn fold(text: &str) -> String {
    let plain = |c: char| match c {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'é' | 'è' | 'ê' | 'ë' => 'e',
        'í' | 'ì' | 'î' | 'ï' => 'i',
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' => 'o',
        'ú' | 'ù' | 'û' | 'ü' => 'u',
        'ñ' => 'n',
        'ç' => 'c',
        other => other,
    };
    text.chars().flat_map(char::to_lowercase).map(plain).collect()
}

/// Carpeta donde va un clip.
pub fn folder_for(root: &Path, by_game: bool, game: &str) -> PathBuf {
    if by_game { root.join(sanitize(game)) } else { root.to_path_buf() }
}

/// Primera ruta libre: `nombre.mp4`, `nombre (2).mp4`…
pub fn free_path(dir: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{extension}"));
    if !first.exists() {
        return first;
    }
    (2u32..)
        .map(|n| dir.join(format!("{stem} ({n}).{extension}")))
        .find(|path| !path.exists())
        .unwrap_or(first)
}

/// Cuánto se oye un clip: entero y, si las tiene, cada una de sus pistas.
#[derive(Clone, Debug, PartialEq)]
pub struct Levels {
    /// 1 es como se grabó.
    pub whole: f32,
    /// De cada cosa que tiene pista propia, en el orden del archivo.
    pub tracks: Vec<f32>,
}

impl Levels {
    /// Lo más que se puede subir.
    pub const MAX: f32 = 2.0;

    pub fn new(tracks: usize) -> Self {
        Self { whole: 1.0, tracks: vec![1.0; tracks] }
    }

    pub fn changed(&self) -> bool {
        self.whole != 1.0 || self.uneven()
    }

    /// Alguna pista suena distinta de como se grabó, así que la mezcla ya no vale.
    pub fn uneven(&self) -> bool {
        self.tracks.iter().any(|v| *v != 1.0)
    }
}

/// `0:07`, `1:30`, `1:02:03`.
pub fn duration(seconds: f32) -> String {
    let total = seconds.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, total / 60 % 60, total % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

/// `58 MB`, `1,4 GB`. Con prefijos decimales, como los muestra casi todo.
pub fn size(bytes: u64, lang: Lang) -> String {
    let mb = bytes as f64 / 1e6;
    if mb >= 1000.0 {
        format!("{} GB", decimal(mb / 1000.0, 1, lang))
    } else if mb >= 10.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{} MB", decimal(mb, 1, lang))
    }
}

pub fn decimal(value: f64, digits: usize, lang: Lang) -> String {
    let text = format!("{value:.digits$}");
    if lang == Lang::Es { text.replace('.', ",") } else { text }
}

/// «Hoy, 17:40», «Ayer, 09:12», «12 mar, 21:05» o «12 mar 2025».
pub fn when(date: DateTime<Local>, now: DateTime<Local>, lang: Lang) -> String {
    let days = now.date_naive().signed_duration_since(date.date_naive()).num_days();
    let clock = date.format("%H:%M");
    match days {
        0 => format!("{}, {clock}", T::Today.get(lang)),
        1 => format!("{}, {clock}", T::Yesterday.get(lang)),
        _ => {
            let month = T::MonthsShort
                .get(lang)
                .split(' ')
                .nth(date.format("%m").to_string().parse::<usize>().unwrap_or(1) - 1)
                .unwrap_or_default()
                .to_owned();
            let day = date.format("%-d");
            let same_year = date.format("%Y").to_string() == now.format("%Y").to_string();
            match (lang, same_year) {
                (Lang::Es, true) => format!("{day} {month}, {clock}"),
                (Lang::En, true) => format!("{month} {day}, {clock}"),
                (Lang::Es, false) => format!("{day} {month} {}", date.format("%Y")),
                (Lang::En, false) => format!("{month} {day}, {}", date.format("%Y")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    #[test]
    fn nombres_validos_en_windows() {
        assert_eq!(sanitize("NieR:Automata™"), "NieR Automata™");
        assert_eq!(sanitize("a/b\\c*d?e"), "a b c d e");
        assert_eq!(sanitize("  ... "), "Clip");
        assert_eq!(sanitize("S.T.A.L.K.E.R."), "S.T.A.L.K.E.R");
        assert_eq!(sanitize("CON"), "_CON");
        assert_eq!(sanitize("com1.txt"), "_com1.txt");
        assert_eq!(sanitize("Control"), "Control");
        assert!(sanitize(&"ñ".repeat(500)).chars().count() <= 120);
    }

    #[test]
    fn plantilla() {
        let when = Local.with_ymd_and_hms(2026, 3, 9, 17, 4, 5).unwrap();
        assert_eq!(
            file_stem("{game} {date} {time}", "Half-Life: Alyx", "x", when),
            "Half-Life Alyx 2026-03-09 17-04-05"
        );
        assert_eq!(
            file_stem("{profile} - {game}", "Celeste", "Speedrun", when),
            "Speedrun - Celeste"
        );
        assert_eq!(file_stem("{game}/../../x", "a", "b", when), "a .. .. x");
    }

    #[test]
    fn los_nombres_puestos_a_mano_se_reconocen() {
        let when = Local.with_ymd_and_hms(2026, 3, 9, 17, 4, 5).unwrap();
        let given = |name| given_name(name, "Half-Life: Alyx", when);
        for auto in ["Half-Life Alyx 2026-03-09 17-04-05", "Half-Life Alyx (2)", "17-04-05"] {
            assert_eq!(given(auto), None, "{auto}");
        }
        assert_eq!(given("El susto"), Some("El susto"));
        assert_eq!(given("Half-Life Alyx el susto"), Some("Half-Life Alyx el susto"));
    }

    #[test]
    fn buscar_no_mira_tildes_ni_mayusculas() {
        assert_eq!(fold("Jardín de ÓXIDO"), "jardin de oxido");
        assert_eq!(fold("Pokémon™ Ñ"), "pokemon™ n");
    }

    #[test]
    fn duraciones_y_tamanos() {
        assert_eq!(duration(7.4), "0:07");
        assert_eq!(duration(90.0), "1:30");
        assert_eq!(duration(3723.0), "1:02:03");
        assert_eq!(size(58_400_000, Lang::Es), "58 MB");
        assert_eq!(size(1_440_000_000, Lang::Es), "1,4 GB");
        assert_eq!(size(2_500_000, Lang::En), "2.5 MB");
    }

    #[test]
    fn fechas_cercanas() {
        let now = Local.with_ymd_and_hms(2026, 12, 26, 12, 0, 0).unwrap();
        let at = |y, m, d| Local.with_ymd_and_hms(y, m, d, 9, 5, 0).unwrap();
        assert_eq!(when(at(2026, 12, 26), now, Lang::Es), "Hoy, 09:05");
        assert_eq!(when(at(2026, 12, 25), now, Lang::Es), "Ayer, 09:05");
        assert_eq!(when(at(2026, 3, 9), now, Lang::Es), "9 mar, 09:05");
        assert_eq!(when(at(2026, 3, 9), now, Lang::En), "Mar 9, 09:05");
        assert_eq!(when(at(2025, 3, 9), now, Lang::Es), "9 mar 2025");
    }
}
