//! Enseña qué juegos encuentra Eklypse en este equipo y cuánto tarda.
//!
//! `cargo run -p eklypse-games --example detectar -- [carpeta de carátulas] [red]`

use std::time::Instant;

use eklypse_games::{Library, illustrate};

fn main() {
    let start = Instant::now();
    let library = Library::new(eklypse_games::scan(), &[]);
    println!("{} juegos en {:.1?}", library.games().len(), start.elapsed());
    let folder = std::env::args().nth(1);
    let online = std::env::args().nth(2).as_deref() == Some("red");
    for game in library.games() {
        let mut game = game.clone();
        let origin = game.origin.label();
        let cover = folder.as_ref().map(|folder| {
            let start = Instant::now();
            let found = illustrate(&mut game, folder.as_ref(), online);
            format!(
                "{} {:?} en {:.0?}",
                if found { "✓" } else { "✗" },
                game.colors,
                start.elapsed()
            )
        });
        println!("  {} ({origin}) {}", game.name, cover.unwrap_or_default());
    }
    #[cfg(windows)]
    if let Some(seen) = eklypse_games::foreground(|_| false) {
        println!("en primer plano: {:?}", library.identify(&seen).map(|g| g.name));
    }
}
