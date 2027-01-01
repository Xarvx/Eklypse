//! Los procesos auxiliares: el grabador y el que busca juegos y carátulas.

use std::io::{self, BufReader, stdin, stdout};
use std::sync::mpsc::channel;
use std::sync::{Mutex, PoisonError};
use std::thread;

use eklypse_core::game::{Game, Origin};
use eklypse_core::paths::Paths;
use eklypse_core::protocol::{Order, Shot, receive, send};
use eklypse_games::{Library, illustrate};

use crate::brain::{LibraryReply, LibraryTask};

/// Obedece hasta que el proceso central cierra la tubería.
pub fn recorder() {
    let (orders, inbox) = channel::<Order>();
    thread::spawn(move || {
        for order in receive(BufReader::new(stdin())) {
            if orders.send(order).is_err() {
                return;
            }
        }
    });
    let out = Mutex::new(stdout());
    eklypse_recorder::run(inbox, move |report| {
        let mut out = out.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = send(&mut *out, &report);
    });
}

/// Hace una captura de pantalla y termina.
pub fn shot() -> io::Result<()> {
    let Some(shot) = receive::<Shot>(BufReader::new(stdin())).next() else { return Ok(()) };
    send(&mut stdout(), &eklypse_recorder::shoot(&shot))
}

/// Una sola tarea y termina.
pub fn library(paths: &Paths) -> io::Result<()> {
    let Some(task) = receive::<LibraryTask>(BufReader::new(stdin())).next() else { return Ok(()) };
    let covers = paths.covers();
    let mut out = stdout();
    let mut games = task.games;
    if task.scan {
        games = merge(eklypse_games::scan(), games);
        games = Library::new(games, &task.manual).into_games();
        let found = games.iter().filter(|g| g.origin != Origin::Manual).cloned().collect();
        send(&mut out, &LibraryReply::Found(found))?;
    }
    for mut game in games {
        let before = game.clone();
        if game.is_desktop() {
            game.cover = eklypse_games::wallpaper();
        }
        if illustrate(&mut game, &covers, task.online) && game != before {
            send(&mut out, &LibraryReply::Ready(Box::new(game)))?;
        }
    }
    Ok(())
}

/// Conserva la carátula y los colores de lo ya conocido, y los juegos sueltos
/// que sigan en su sitio.
fn merge(found: Vec<Game>, known: Vec<Game>) -> Vec<Game> {
    let mut out: Vec<Game> = found
        .into_iter()
        .map(|mut game| {
            if let Some(old) = known.iter().find(|k| k.id == game.id && k.colors.is_some()) {
                game.cover.clone_from(&old.cover);
                game.colors = old.colors;
            }
            game
        })
        .collect();
    let loose = known.into_iter().filter(|g| {
        matches!(g.origin, Origin::Known | Origin::Engine | Origin::Windows)
            && g.exe.as_deref().is_some_and(std::path::Path::is_file)
    });
    for game in loose {
        // Uno que se reconoció suelto puede ser ahora de una tienda.
        let same = |g: &Game| {
            let ours = g.dir.as_deref().zip(game.exe.as_deref());
            g.id == game.id || ours.is_some_and(|(dir, exe)| eklypse_games::inside(exe, dir))
        };
        if !out.iter().any(same) {
            out.push(game);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use eklypse_core::palette::CoverColors;

    use super::*;

    #[test]
    fn una_busqueda_no_olvida_lo_aprendido() {
        let steam = Game::new(Origin::Steam, "1", "Uno");
        let known = Game {
            cover: Some("uno.jpg".into()),
            colors: Some(CoverColors::TOTALITY),
            ..steam.clone()
        };
        let gone = Game { exe: Some("no-existe.exe".into()), ..Game::new(Origin::Known, "x", "X") };
        let here =
            Game { exe: std::env::current_exe().ok(), ..Game::new(Origin::Engine, "y", "Y") };
        let old_store = Game::new(Origin::Epic, "z", "Desinstalado");
        let all = merge(vec![steam], vec![known.clone(), gone, here.clone(), old_store]);
        assert_eq!(all, [known, here.clone()]);
        // El mismo programa, ahora que se sabe de qué tienda es.
        let dir = here.exe.as_ref().and_then(|exe| exe.parent()).map(Into::into);
        let store = Game { dir, ..Game::new(Origin::Epic, "y", "Y de verdad") };
        assert_eq!(merge(vec![store.clone()], vec![here]), [store]);
    }
}
