//! The Marketplace's shop window: each game once, with what Microsoft's
//! catalogue says of it and which add-ons are its own, and the rows that help
//! find something to play.
//!
//! What is known of the games is baked into `store.bin` (`tools/gen_store.py`),
//! so that the rows are there at once and need no network.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::launchbox;
use crate::archive::{self, Kind, Title};
use crate::discsets::Sets;

const FACTS: &[u8] = include_bytes!("../assets/store.bin");

/// What the catalogue says of a game.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Facts {
    /// Stars out of five in hundredths, and how many people gave them.
    pub rating: u16,
    pub ratings: u32,
    /// The day it came out, as `2010-07-06`.
    pub released: &'static str,
    /// Commas between.
    pub genres: &'static str,
    pub developer: &'static str,
    pub publisher: &'static str,
    /// How many screenshots the store has, and whether it has a wide picture.
    pub shots: u8,
    pub background: bool,
}

/// What is known of every game, by title id.
fn facts() -> HashMap<u32, Facts> {
    static TEXT: OnceLock<String> = OnceLock::new();
    let text = TEXT.get_or_init(|| miniz_oxide::inflate::decompress_to_vec(FACTS).ok().and_then(|text| String::from_utf8(text).ok()).unwrap_or_default());
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let id = u32::from_str_radix(fields.next()?, 16).ok()?;
            let rating = fields.next()?.parse().ok()?;
            let ratings = fields.next()?.parse().ok()?;
            let released = fields.next()?;
            let genres = fields.next()?;
            let developer = fields.next()?;
            let publisher = fields.next()?;
            let shots = fields.next()?.parse().ok()?;
            let background = fields.next()? == "1";
            Some((id, Facts { rating, ratings, released, genres, developer, publisher, shots, background }))
        })
        .collect()
}

/// Microsoft's record of a game, with what it leaves out as LaunchBox has it.
fn filled(stored: Option<&Facts>, theirs: Option<&'static launchbox::Game>) -> Option<Facts> {
    let Some(theirs) = theirs else { return stored.copied() };
    let mut facts = stored.copied().unwrap_or_default();
    if facts.ratings == 0 {
        (facts.rating, facts.ratings) = (theirs.rating, theirs.ratings);
    }
    for (field, other) in [(&mut facts.released, theirs.released), (&mut facts.genres, theirs.genres), (&mut facts.developer, theirs.developer), (&mut facts.publisher, theirs.publisher)] {
        if field.is_empty() {
            *field = other;
        }
    }
    if facts.shots == 0 {
        facts.shots = theirs.shots().len() as u8;
    }
    facts.background |= theirs.back.is_some();
    Some(facts)
}

/// Which part of the store a game is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aisle {
    Games,
    Arcade,
    Indie,
}

/// A game as the store has it: one file, or a game from discs.
pub struct Product {
    pub name: String,
    pub aisle: Aisle,
    pub kind: Kind,
    /// Its title id, if known.
    pub id: Option<u32>,
    /// The file that stands for it, among the titles.
    pub lead: u32,
    /// The game from discs it is.
    pub set: Option<u32>,
    /// Its add-ons and title updates, among the titles, by name.
    pub addons: Vec<u32>,
}

/// The orders a grid of games can be in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Popular,
    Rating,
    Newest,
    Name,
}

impl Order {
    pub fn name(self) -> &'static str {
        match self {
            Order::Popular => "Most popular",
            Order::Rating => "Top rated",
            Order::Newest => "Newest",
            Order::Name => "A to Z",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Order::Popular => Order::Rating,
            Order::Rating => Order::Newest,
            Order::Newest => Order::Name,
            Order::Name => Order::Popular,
        }
    }
}

/// A series that has a card of its own: what it is called, and how its games'
/// names begin.
pub const SERIES: [(&str, &[&str]); 24] = [
    ("Halo", &["Halo"]),
    ("Call of Duty", &["Call of Duty"]),
    ("Grand Theft Auto", &["Grand Theft Auto"]),
    ("Gears of War", &["Gears of War"]),
    ("Assassin's Creed", &["Assassin's Creed"]),
    ("Forza", &["Forza"]),
    ("Batman", &["Batman", "LEGO Batman"]),
    ("Battlefield", &["Battlefield"]),
    ("LEGO", &["LEGO"]),
    ("The Elder Scrolls", &["The Elder Scrolls", "Elder Scrolls"]),
    ("Need for Speed", &["Need for Speed"]),
    ("Mass Effect", &["Mass Effect"]),
    ("Far Cry", &["Far Cry"]),
    ("Resident Evil", &["Resident Evil"]),
    ("Sonic", &["Sonic"]),
    ("BioShock", &["BioShock"]),
    ("Fable", &["Fable"]),
    ("Fallout", &["Fallout"]),
    ("Tom Clancy's", &["Tom Clancy"]),
    ("Metal Gear", &["Metal Gear"]),
    ("Final Fantasy", &["Final Fantasy"]),
    ("Dead Space", &["Dead Space"]),
    ("Tomb Raider", &["Tomb Raider", "Rise of the Tomb Raider", "Lara Croft"]),
    ("Minecraft", &["Minecraft"]),
];

/// The publishers with cards, and what of the catalogue's names marks theirs.
pub const PUBLISHERS: [(&str, &[&str]); 14] = [
    ("Microsoft", &["microsoft", "xbox game studios"]),
    ("Activision", &["activision"]),
    ("Electronic Arts", &["electronic arts", "ea ", "ea sports"]),
    ("Ubisoft", &["ubisoft"]),
    ("Rockstar Games", &["rockstar"]),
    ("Capcom", &["capcom"]),
    ("SEGA", &["sega"]),
    ("Square Enix", &["square enix", "eidos"]),
    ("Warner Bros.", &["warner", "wb games"]),
    ("2K", &["2k"]),
    ("Bethesda", &["bethesda"]),
    ("Konami", &["konami"]),
    ("Bandai Namco", &["namco", "bandai"]),
    ("Disney", &["disney"]),
];

/// The genres a grid can be kept to, as the catalogue names them, and what
/// they are called here.
pub const GENRES: [(&str, &str); 12] = [
    ("Action & Adventure", "Action"),
    ("Shooter", "Shooters"),
    ("Racing & Flying", "Racing"),
    ("Sports & Recreation", "Sports"),
    ("Role Playing", "RPGs"),
    ("Fighting", "Fighting"),
    ("Platformer", "Platformers"),
    ("Strategy & Simulation", "Strategy"),
    ("Puzzle & Trivia", "Puzzle"),
    ("Music", "Music"),
    ("Family", "Family"),
    ("Kinect", "Kinect"),
];

/// How a row of the front page is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// One large game with four beside it.
    Hero,
    /// Games' tiles.
    Tiles,
    /// Wide cards: series and publishers.
    Cards,
}

/// What stands in a row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    /// Among the products.
    Game(u32),
    /// Among [`SERIES`] and [`PUBLISHERS`].
    Series(u8),
    Publisher(u8),
}

#[derive(Debug)]
pub struct Shelf {
    pub title: String,
    pub style: Style,
    pub items: Vec<Item>,
}

/// The most games a row of the front page holds.
const ROW: usize = 24;

#[derive(Default)]
pub struct Shop {
    /// By name.
    pub products: Vec<Product>,
    facts: HashMap<u32, Facts>,
    /// What is known of each product: Microsoft's record of it, with what it
    /// leaves out taken from LaunchBox.
    known: Vec<Option<Facts>>,
    /// LaunchBox's of each product.
    theirs: Vec<Option<&'static launchbox::Game>>,
    /// The product best known by each title id.
    by_id: HashMap<u32, u32>,
    /// The product each add-on's file belongs to.
    owners: HashMap<u32, u32>,
    /// Add-ons no game here was found for.
    pub loose: Vec<u32>,
    /// The game whose picture stands on each of [`SERIES`]'s cards.
    faces: Vec<Option<u32>>,
    /// The product whose own file each is: a game from discs by its lead.
    files: HashMap<u32, u32>,
}

/// A name as it is compared: letters and figures alone, "and" for "&".
pub(crate) fn key(name: &str) -> String {
    let name = name.replace('&', " and ");
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// A file's name without its ending and what its brackets say.
fn plain(file: &str) -> &str {
    let mut base = file.strip_suffix(".zip").unwrap_or(file).trim();
    while base.ends_with(')') {
        let Some(open) = base.rfind(" (") else { break };
        base = base[..open].trim_end();
    }
    base
}

/// Names that add-ons use for a game that goes by another.
const ALIASES: [(&str, &str); 2] = [("rockbandnetwork", "rockband3"), ("senkonoronderevx", "senkounoronderevx")];

/// Makers' names that stand before some games' own, and that add-ons leave out.
const OWNERS: [&str; 4] = ["Disney-Pixar ", "Disney ", "DreamWorks ", "Marvel's "];

impl Shop {
    pub fn new(titles: &[Title], sets: &Sets) -> Self {
        let mut products: Vec<Product> = Vec::new();
        let mut by_set = HashMap::new();
        for (at, title) in titles.iter().enumerate() {
            if matches!(title.kind, Kind::AddOn | Kind::Update) {
                continue;
            }
            let at = at as u32;
            if let Some((set, _)) = sets.of(at as usize) {
                let found = *by_set.entry(set).or_insert_with(|| {
                    let name = sets.get(set).map_or_else(|| title.name.to_string(), |set| set.name.to_string());
                    let lead = sets.get(set).map_or(at, |set| set.lead);
                    products.push(Product { name, aisle: Aisle::Games, kind: Kind::Image, id: None, lead, set: Some(set as u32), addons: Vec::new() });
                    products.len() - 1
                });
                // Any of its discs may be the one whose id is known.
                products[found].id = products[found].id.or(title.game);
                continue;
            }
            let aisle = match title.kind {
                Kind::Arcade => Aisle::Arcade,
                Kind::Indie => Aisle::Indie,
                _ => Aisle::Games,
            };
            products.push(Product { name: title.name.to_string(), aisle, kind: title.kind, id: title.game, lead: at, set: None, addons: Vec::new() });
        }
        products.sort_by_cached_key(|product| (key(&product.name), product.lead));
        let facts = facts();
        let mut shop = Self { products, facts, ..Self::default() };
        // Of those sharing an id, the one most likely meant: from discs, then
        // a shorter name.
        for (at, product) in shop.products.iter().enumerate() {
            let Some(id) = product.id else { continue };
            let rank = |p: &Product| (p.set.is_none(), matches!(p.kind, Kind::Other | Kind::App), p.name.len());
            let best = shop.by_id.entry(id).or_insert(at as u32);
            if rank(product) < rank(&shop.products[*best as usize]) {
                *best = at as u32;
            }
        }
        shop.files = shop.products.iter().enumerate().map(|(at, product)| (product.lead, at as u32)).collect();
        shop.theirs = shop.products.iter().map(|product| launchbox::game(product.id, &product.name)).collect();
        shop.known = shop.products.iter().zip(&shop.theirs).map(|(product, theirs)| filled(product.id.and_then(|id| shop.facts.get(&id)), *theirs)).collect();
        shop.sort_addons(titles);
        shop.faces = (0..SERIES.len())
            .map(|series| shop.collection(Item::Series(series as u8)).into_iter().find(|&at| shop.facts(at).is_some_and(|facts| facts.background)))
            .collect();
        shop
    }

    /// The game whose wide picture stands for a series.
    pub fn face(&self, series: u8) -> Option<u32> {
        self.faces.get(series as usize).copied().flatten()
    }

    /// Puts each add-on with its game: by the title id in its name, or else by
    /// what its name begins with.
    fn sort_addons(&mut self, titles: &[Title]) {
        let mut names: HashMap<String, u32> = HashMap::new();
        for (at, product) in self.products.iter().enumerate() {
            let at = at as u32;
            let better = |held: &u32| self.ratings(at) > self.ratings(*held);
            let short = OWNERS.iter().find_map(|owner| product.name.strip_prefix(owner));
            for name in [Some(product.name.as_str()), short].into_iter().flatten() {
                let name = key(name);
                if names.get(&name).is_none_or(better) {
                    names.insert(name, at);
                }
            }
        }
        // "Minecraft" for "Minecraft - Xbox 360 Edition": the most rated of
        // those whose names begin so.
        let mut begins: HashMap<String, u32> = HashMap::new();
        for (at, product) in self.products.iter().enumerate() {
            let at = at as u32;
            let Some((start, rest)) = product.name.split_once(" - ") else { continue };
            // The name after the dash too: "Oblivion" is how The Elder Scrolls
            // IV's add-ons begin.
            for start in [start, rest] {
                let start = key(start);
                if start.len() >= 5 && begins.get(&start).is_none_or(|&held| self.ratings(at) > self.ratings(held)) {
                    begins.insert(start, at);
                }
            }
        }
        for (at, title) in titles.iter().enumerate() {
            if !matches!(title.kind, Kind::AddOn | Kind::Update) {
                continue;
            }
            let by_id = title.game.and_then(|id| self.by_id.get(&id).copied());
            let found = by_id.or_else(|| {
                let parts: Vec<&str> = plain(&title.file).split(" - ").collect();
                let whole = (1..=parts.len()).rev().find_map(|length| {
                    let name = key(&archive::article_first(&parts[..length].join(" - ")));
                    let name = ALIASES.iter().find(|(from, _)| *from == name).map_or(name, |(_, to)| (*to).to_string());
                    names.get(&name).copied()
                });
                whole.or_else(|| begins.get(&key(&archive::article_first(parts[0]))).copied())
            });
            match found {
                Some(product) => {
                    self.products[product as usize].addons.push(at as u32);
                    self.owners.insert(at as u32, product);
                }
                None => self.loose.push(at as u32),
            }
        }
    }

    pub fn facts(&self, product: u32) -> Option<&Facts> {
        self.known.get(product as usize)?.as_ref()
    }

    /// Microsoft's record alone.
    pub fn stored(&self, product: u32) -> Option<&Facts> {
        self.facts.get(&self.products.get(product as usize)?.id?)
    }

    /// What LaunchBox has of it.
    pub fn theirs(&self, product: u32) -> Option<&'static launchbox::Game> {
        self.theirs.get(product as usize).copied().flatten()
    }

    fn ratings(&self, product: u32) -> u32 {
        self.facts(product).map_or(0, |facts| facts.ratings)
    }

    /// The product best known by a title id.
    pub fn by_id(&self, id: u32) -> Option<u32> {
        self.by_id.get(&id).copied()
    }

    /// The game whose own file this is.
    pub fn by_file(&self, title: u32) -> Option<u32> {
        self.files.get(&title).copied()
    }

    /// The game an add-on's file belongs to.
    pub fn owner(&self, title: u32) -> Option<u32> {
        self.owners.get(&title).copied()
    }

    /// Whether a product is a game to recommend: not an app, a demo or the like.
    fn is_game(&self, product: u32) -> bool {
        matches!(self.products[product as usize].kind, Kind::Disc | Kind::Image | Kind::Arcade | Kind::Indie)
    }

    /// Each id's best product, for the rows, which show a game once.
    fn best(&self) -> impl Iterator<Item = u32> + '_ {
        self.by_id.values().copied().filter(|&at| self.is_game(at))
    }

    /// Puts `games` in `order`.
    pub fn sort(&self, games: &mut [u32], order: Order) {
        match order {
            Order::Popular => games.sort_by_key(|&at| (u32::MAX - self.ratings(at), at)),
            // A rating from a handful says little.
            Order::Rating => games.sort_by_key(|&at| {
                let facts = self.facts(at).copied().unwrap_or_default();
                (facts.ratings < 200, u16::MAX - facts.rating, u32::MAX - facts.ratings, at)
            }),
            Order::Newest => {
                games.sort_by(|&a, &b| {
                    let day = |at| self.facts(at).map_or("", |facts| facts.released);
                    day(b).cmp(day(a)).then(a.cmp(&b))
                });
            }
            // As the products are.
            Order::Name => games.sort_unstable(),
        }
    }

    fn top(&self, order: Order, wanted: impl Fn(u32, &Facts) -> bool) -> Vec<u32> {
        let mut games: Vec<u32> = self.best().filter(|&at| self.facts(at).is_some_and(|facts| wanted(at, facts))).collect();
        self.sort(&mut games, order);
        games.truncate(ROW);
        games
    }

    fn has_genre(&self, at: u32, genre: &str) -> bool {
        self.facts(at).is_some_and(|facts| facts.genres.split(',').any(|g| g == genre))
    }

    /// An aisle's games, or all of them, of a genre if one is given.
    pub fn browse(&self, aisle: Option<Aisle>, genre: Option<&str>, order: Order) -> Vec<u32> {
        let mut games: Vec<u32> = (0..self.products.len() as u32)
            .filter(|&at| aisle.is_none_or(|aisle| self.products[at as usize].aisle == aisle))
            .filter(|&at| genre.is_none_or(|genre| self.has_genre(at, genre)))
            .collect();
        self.sort(&mut games, order);
        games
    }

    /// The genres an aisle has enough of to offer.
    pub fn genres(&self, aisle: Aisle) -> Vec<usize> {
        let count = |genre: &str| (0..self.products.len() as u32).filter(|&at| self.products[at as usize].aisle == aisle && self.has_genre(at, genre)).count();
        (0..GENRES.len()).filter(|&i| count(GENRES[i].0) >= 6).collect()
    }

    fn in_series(&self, at: u32, series: usize) -> bool {
        let name = &self.products[at as usize].name;
        SERIES[series].1.iter().any(|start| name.starts_with(start))
    }

    fn published_by(&self, at: u32, publisher: usize) -> bool {
        let Some(facts) = self.facts(at) else { return false };
        let name = facts.publisher.to_lowercase() + " ";
        PUBLISHERS[publisher].1.iter().any(|mark| if mark.ends_with(' ') { name.starts_with(mark) } else { name.contains(mark) })
    }

    /// The games behind a series' or publisher's card, the most popular first.
    pub fn collection(&self, item: Item) -> Vec<u32> {
        let wanted = |at| match item {
            Item::Series(series) => self.in_series(at, series as usize),
            Item::Publisher(publisher) => self.published_by(at, publisher as usize),
            Item::Game(game) => at == game,
        };
        let mut games: Vec<u32> = (0..self.products.len() as u32).filter(|&at| wanted(at)).collect();
        self.sort(&mut games, Order::Popular);
        games
    }

    /// The games with add-ons: those of `mine` first, then the most popular.
    pub fn with_addons(&self, mine: &HashSet<u32>) -> Vec<u32> {
        let mut games: Vec<u32> = (0..self.products.len() as u32).filter(|&at| !self.products[at as usize].addons.is_empty()).collect();
        self.sort(&mut games, Order::Popular);
        games.sort_by_key(|&at| !self.products[at as usize].id.is_some_and(|id| mine.contains(&id)));
        games
    }

    /// Games like this one: of its series, then its maker, then its kind.
    pub fn similar(&self, product: u32, most: usize) -> Vec<u32> {
        let Some(of) = self.products.get(product as usize) else { return Vec::new() };
        let facts = self.facts(product).copied().unwrap_or_default();
        let series = (0..SERIES.len()).find(|&series| self.in_series(product, series));
        let genre = facts.genres.split(',').next().filter(|genre| !genre.is_empty());
        let score = |at: u32| {
            let other = self.facts(at)?;
            let mut score = 0;
            if series.is_some_and(|series| self.in_series(at, series)) {
                score += 8;
            }
            if !facts.developer.is_empty() && other.developer == facts.developer {
                score += 4;
            }
            if genre.is_some_and(|genre| self.has_genre(at, genre)) {
                score += 2;
            }
            if self.products[at as usize].aisle == of.aisle {
                score += 1;
            }
            (score >= 3).then_some(score)
        };
        let mut games: Vec<(u32, u32)> = self.best().filter(|&at| at != product && self.products[at as usize].id != of.id).filter_map(|at| Some((score(at)?, at))).collect();
        games.sort_by_key(|&(score, at)| (u32::MAX - score, u32::MAX - self.ratings(at), at));
        games.into_iter().take(most).map(|(_, at)| at).collect()
    }

    /// The large row at the top: a different theme each day.
    fn featured(&self, day: u32) -> Option<Shelf> {
        const THEMES: [(&str, Option<&str>); 8] = [
            ("Featured", None),
            ("Shooters", Some("Shooter")),
            ("Racing", Some("Racing & Flying")),
            ("Role-playing adventures", Some("Role Playing")),
            ("Fighting games", Some("Fighting")),
            ("Action and adventure", Some("Action & Adventure")),
            ("Platformers", Some("Platformer")),
            ("Sports", Some("Sports & Recreation")),
        ];
        let (title, genre) = THEMES[day as usize % THEMES.len()];
        let mut pool: Vec<u32> = self.best().filter(|&at| self.facts(at).is_some_and(|facts| facts.background && facts.rating >= 375)).filter(|&at| genre.is_none_or(|genre| self.has_genre(at, genre))).collect();
        self.sort(&mut pool, Order::Popular);
        pool.truncate(30);
        // Five of the thirty, others each day.
        let mut seed = day.wrapping_mul(2654435761).wrapping_add(1);
        for i in 0..pool.len().min(5) {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let pick = i + seed as usize % (pool.len() - i);
            pool.swap(i, pick);
        }
        pool.truncate(5);
        (!pool.is_empty()).then(|| Shelf { title: title.to_string(), style: Style::Hero, items: pool.into_iter().map(Item::Game).collect() })
    }

    /// The front page: `day` counts days, and `mine` are the title ids of the
    /// games on the console.
    pub fn front(&self, day: u32, mine: &HashSet<u32>) -> Vec<Shelf> {
        let mut shelves = Vec::new();
        // Nothing, until the list has been read.
        if self.products.is_empty() {
            return shelves;
        }
        shelves.extend(self.featured(day));
        let tiles = |title: &str, games: Vec<u32>| (!games.is_empty()).then(|| Shelf { title: title.to_string(), style: Style::Tiles, items: games.into_iter().map(Item::Game).collect() });
        let disc = |at: u32| self.products[at as usize].aisle == Aisle::Games;
        let big = |at: u32| self.products[at as usize].aisle != Aisle::Indie;
        let genre = |genre: &'static str| self.top(Order::Popular, move |at, _| big(at) && self.has_genre(at, genre));

        let mut yours: Vec<u32> = mine.iter().filter_map(|&id| self.by_id(id)).filter(|&at| !self.products[at as usize].addons.is_empty()).collect();
        self.sort(&mut yours, Order::Popular);
        shelves.extend(tiles("Add-ons for your games", yours));
        shelves.extend(tiles("Popular", self.top(Order::Popular, |at, _| disc(at))));
        let series = (0..SERIES.len()).map(|series| Item::Series(series as u8)).collect();
        shelves.push(Shelf { title: "Collections".to_string(), style: Style::Cards, items: series });
        shelves.extend(tiles("Top rated", self.top(Order::Rating, |at, facts| big(at) && facts.ratings >= 5000)));
        shelves.extend(tiles("Arcade favourites", self.top(Order::Popular, |at, _| self.products[at as usize].aisle == Aisle::Arcade)));
        shelves.extend(tiles("Shooters", genre("Shooter")));
        shelves.extend(tiles("Hidden gems", self.top(Order::Rating, |at, facts| big(at) && facts.rating >= 400 && (300..6000).contains(&facts.ratings))));
        let publishers = (0..PUBLISHERS.len()).map(|publisher| Item::Publisher(publisher as u8)).collect();
        shelves.push(Shelf { title: "Publishers".to_string(), style: Style::Cards, items: publishers });
        shelves.extend(tiles("Racing", genre("Racing & Flying")));
        shelves.extend(tiles("Action and adventure", genre("Action & Adventure")));
        shelves.extend(tiles("Indie games people loved", self.top(Order::Popular, |at, facts| self.products[at as usize].aisle == Aisle::Indie && facts.rating >= 300)));
        shelves.extend(tiles("Role-playing", genre("Role Playing")));
        shelves.extend(tiles("Sports", genre("Sports & Recreation")));
        shelves.extend(tiles("Fighting games", genre("Fighting")));
        shelves.extend(tiles("Platformers", genre("Platformer")));
        shelves.extend(tiles("For the family", genre("Family")));
        shelves.extend(tiles("Music and dancing", genre("Music")));
        shelves.extend(tiles("Kinect", genre("Kinect")));
        shelves.extend(tiles("New on the 360", self.top(Order::Newest, |at, facts| big(at) && facts.ratings >= 300)));
        shelves
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{archive, discsets};

    fn shop() -> (Vec<Title>, Shop) {
        let titles = archive::catalogue();
        let sets = discsets::group(&titles);
        let shop = Shop::new(&titles, &sets);
        (titles, shop)
    }

    #[test]
    fn the_whole_list_makes_a_shop() {
        let (titles, shop) = shop();
        let named = |name: &str| (0..shop.products.len() as u32).find(|&at| shop.products[at as usize].name == name).unwrap_or_else(|| panic!("no {name}"));
        let halo = named("Halo 3");
        assert_eq!(shop.products[halo as usize].id, Some(0x4D53_07E6));
        assert!(shop.facts(halo).is_some_and(|facts| facts.ratings > 100_000 && facts.genres == "Shooter"));
        assert!(!shop.products[halo as usize].addons.is_empty());
        // Most add-ons find their game.
        let addons = titles.iter().filter(|t| matches!(t.kind, Kind::AddOn | Kind::Update)).count();
        assert!(shop.loose.len() < addons * 3 / 10, "{} of {addons} loose", shop.loose.len());
        for name in ["Minecraft - Xbox 360 Edition", "Rock Band 3"] {
            assert!(shop.products[named(name) as usize].addons.len() > 20, "{name}");
        }
        // Every add-on is with one game, or none.
        let owned: usize = shop.products.iter().map(|p| p.addons.len()).sum();
        assert_eq!(owned + shop.loose.len(), addons);
    }

    #[test]
    fn the_front_page_shows_a_game_once_in_a_row() {
        let (_, shop) = shop();
        let mine = HashSet::from([0x4D53_07E6]);
        let shelves = shop.front(3, &mine);
        assert_eq!(shelves[0].style, Style::Hero);
        assert_eq!(shelves[0].items.len(), 5);
        assert_eq!(shelves[1].title, "Add-ons for your games");
        for shelf in &shelves {
            let ids: Vec<_> = shelf.items.iter().filter_map(|item| match item {
                Item::Game(at) => shop.products[*at as usize].id,
                _ => None,
            }).collect();
            assert_eq!(ids.len(), ids.iter().collect::<HashSet<_>>().len(), "{}", shelf.title);
        }
        // Another day, other games.
        assert_ne!(shop.front(4, &mine)[0].items, shelves[0].items);
    }

    #[test]
    fn collections_and_likenesses() {
        let (_, shop) = shop();
        let halo = shop.collection(Item::Series(0));
        assert!(halo.len() >= 5 && halo.iter().all(|&at| shop.products[at as usize].name.starts_with("Halo")));
        let first = halo[0];
        let like = shop.similar(first, 7);
        assert_eq!(like.len(), 7);
        assert!(!like.contains(&first));
        for publisher in 0..PUBLISHERS.len() {
            assert!(shop.collection(Item::Publisher(publisher as u8)).len() >= 6, "{}", PUBLISHERS[publisher].0);
        }
    }
}
