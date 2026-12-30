//! What the LaunchBox games database has of a game, for where Microsoft has
//! nothing: discs with no title id in the list, games the store has no record
//! of, and whatever a record leaves out.
//!
//! `assets/launchbox.bin`, made by `tools/gen_launchbox.py`, has a line for
//! each game, with tabs between the fields: first the names it goes by, as
//! [`crate::shop::key`] has them, and the title ids it is known by, commas
//! between each.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::shop;

const TABLE: &[u8] = include_bytes!("../assets/launchbox.bin");
pub const SERVER: &str = "https://images.launchbox-app.com";

/// A game. Its pictures are each the number one goes by here, which stands
/// where a title id would.
#[derive(Clone, Copy, Debug, Default)]
pub struct Game {
    /// The front of its box.
    pub front: Option<u32>,
    /// A wide picture.
    pub back: Option<u32>,
    shots: [u32; 4],
    shot_count: u8,
    /// Stars out of five in hundredths, and how many people gave them.
    pub rating: u16,
    pub ratings: u32,
    /// The day it came out, as `2010-07-06`.
    pub released: &'static str,
    /// Commas between, named as Microsoft names them.
    pub genres: &'static str,
    pub developer: &'static str,
    pub publisher: &'static str,
    pub about: &'static str,
}

impl Game {
    /// Its screenshots.
    pub fn shots(&self) -> &[u32] {
        &self.shots[..usize::from(self.shot_count)]
    }
}

#[derive(Default)]
struct Table {
    games: Vec<Game>,
    /// Which game each name and each title id is.
    names: HashMap<&'static str, u32>,
    titles: HashMap<u32, u32>,
    /// Each picture's own name, by the number it goes by.
    pictures: HashMap<u32, &'static str>,
}

impl Table {
    /// The number a picture goes by, which is noted: the first eight figures
    /// of its name, after any word before it (`r2_`).
    fn number(&mut self, picture: &'static str) -> Option<u32> {
        let number = u32::from_str_radix(picture.rsplit('_').next()?.get(..8)?, 16).ok()?;
        self.pictures.insert(number, picture);
        Some(number)
    }

    fn read(text: &'static str) -> Self {
        let mut table = Self::default();
        for line in text.lines() {
            let mut fields = line.split('\t');
            let (Some(names), Some(titles), Some(front)) = (fields.next(), fields.next(), fields.next()) else { continue };
            let mut next = || fields.next().unwrap_or_default();
            let mut game = Game { front: table.number(front), back: table.number(next()), ..Game::default() };
            for shot in next().split(',') {
                if usize::from(game.shot_count) < game.shots.len()
                    && let Some(number) = table.number(shot)
                {
                    game.shots[usize::from(game.shot_count)] = number;
                    game.shot_count += 1;
                }
            }
            game.rating = next().parse().unwrap_or(0);
            game.ratings = next().parse().unwrap_or(0);
            (game.released, game.genres, game.developer, game.publisher, game.about) = (next(), next(), next(), next(), next());
            let at = table.games.len() as u32;
            table.games.push(game);
            table.names.extend(names.split(',').filter(|name| !name.is_empty()).map(|name| (name, at)));
            table.titles.extend(titles.split(',').filter_map(|title| u32::from_str_radix(title, 16).ok()).map(|title| (title, at)));
        }
        table
    }
}

fn table() -> &'static Table {
    static TEXT: OnceLock<String> = OnceLock::new();
    static READ: OnceLock<Table> = OnceLock::new();
    READ.get_or_init(|| Table::read(TEXT.get_or_init(|| miniz_oxide::inflate::decompress_to_vec(TABLE).ok().and_then(|text| String::from_utf8(text).ok()).unwrap_or_default())))
}

/// The game called `name`, or else the one known by `title_id`. The name comes
/// first as editions share an id.
pub fn game(title_id: Option<u32>, name: &str) -> Option<&'static Game> {
    let table = table();
    let at = table.names.get(shop::key(name).as_str()).or_else(|| table.titles.get(&title_id?))?;
    table.games.get(*at as usize)
}

/// The file of the picture with this number.
pub fn file(number: u32) -> Option<String> {
    table().pictures.get(&number).map(|picture| format!("{picture}.jpg"))
}

/// Where the picture with this number is.
pub fn address(number: u32) -> Option<String> {
    file(number).map(|file| format!("{SERVER}/{file}"))
}

/// Reads the table on a thread of its own, which runs `worker` first: it is
/// not to be done while a frame waits.
pub fn prepare(worker: fn()) {
    std::thread::Builder::new()
        .spawn(move || {
            worker();
            table();
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn games_are_found_by_name() {
        let found = game(None, "Grand Theft Auto - Episodes from Liberty City").expect("in the table");
        assert!(address(found.front.unwrap()).unwrap().starts_with(SERVER));
        assert!(found.back.is_some() && !found.about.is_empty());
        assert!(found.rating > 0 && found.genres.starts_with("Action & Adventure") && found.released.starts_with("2009"));
        assert!(game(None, "Halo 3").is_some_and(|halo| halo.shots().iter().all(|&shot| address(shot).is_some()) && !halo.shots().is_empty()));
        assert!(game(None, "No Such Game At All").is_none());
    }

    #[test]
    fn a_game_named_otherwise_is_found_by_its_title_id() {
        let same = |a: Option<&'static Game>, b: Option<&'static Game>| a.zip(b).is_some_and(|(a, b)| std::ptr::eq(a, b));
        assert!(same(game(Some(0x4D53_07E6), "h3 rip"), game(None, "Halo 3")));
        // Another edition has the same id, and its name says which it is.
        assert!(same(game(Some(0x5454_082B), "rdr"), game(None, "Red Dead Redemption")));
        let undead = game(Some(0x5454_082B), "Red Dead Redemption - Undead Nightmare");
        assert!(undead.is_some() && !same(undead, game(None, "Red Dead Redemption")));
        assert!(game(Some(1), "h3 rip").is_none());
    }
}
