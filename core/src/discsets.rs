//! Which disc images are of one game.
//!
//! The Archive has a file a disc, named as Redump names them:
//! `Name - Edition (Region) (Languages) (Disc N) (What it is).zip`. A game is
//! shown once however many files it has. Under it are its versions, by region,
//! language and edition, and each version has the discs that make it up: a disc
//! it shares with another, such as the second disc only one region lists, or the
//! first disc of a Game of the Year edition that only names its second, is
//! taken from the closest release that has it.
//!
//! Everything is read from the names, since that is all there is before a
//! download. What is on a disc is looked at again when it is installed.
//!
//! There are thousands, and the console gives each allocation a page or more,
//! so the sets, versions and discs are each in one list.

use std::borrow::Cow;
use std::cmp::Ordering;

use crate::archive::{Kind, Title, is_languages};

/// What a disc is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// The game is played from it, all of it or a part.
    Game,
    /// Only there to be copied to the drive.
    Install,
    /// Adds to the game: add-ons, map packs, voices, textures.
    Content,
    /// The other players' half.
    Multiplayer,
    /// Films and the like: nothing of the game.
    Bonus,
}

/// A disc of a version.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Disc {
    /// The file, as a position in the list the sets were made from.
    pub title: u32,
    pub role: Role,
    /// Its number, or 0 where it has none.
    pub number: u8,
    /// Sold by itself, not part of this release: offered, not chosen.
    pub extra: bool,
    /// The game does not run without it.
    pub needed: bool,
}

impl Disc {
    /// Whether to take it unless told otherwise.
    pub fn chosen(&self) -> bool {
        !self.extra && self.role != Role::Bonus
    }
}

/// One release of a game.
#[derive(Clone, Copy, Debug)]
pub struct Version {
    /// A file of it, whose name says its region and languages.
    pub title: u32,
    /// Its edition, empty for the ordinary one.
    pub edition: &'static str,
    start: u32,
    count: u16,
}

/// A game and all its releases.
#[derive(Clone, Debug)]
pub struct Set {
    pub name: Cow<'static, str>,
    /// The file that stands for it in the list.
    pub lead: u32,
    start: u32,
    count: u16,
}

const NONE: u32 = u32::MAX;

#[derive(Debug, Default)]
pub struct Sets {
    sets: Vec<Set>,
    versions: Vec<Version>,
    discs: Vec<Disc>,
    /// The set of each file in the list.
    of: Vec<u32>,
}

impl Sets {
    /// The set the file at `title` belongs to, and its number.
    pub fn of(&self, title: usize) -> Option<(usize, &Set)> {
        let at = *self.of.get(title)?;
        Some((at as usize, self.sets.get(at as usize)?))
    }

    pub fn get(&self, set: usize) -> Option<&Set> {
        self.sets.get(set)
    }

    pub fn len(&self) -> usize {
        self.sets.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sets.is_empty()
    }

    /// The set's versions, the best first.
    pub fn versions(&self, set: &Set) -> &[Version] {
        &self.versions[set.start as usize..][..usize::from(set.count)]
    }

    pub fn discs(&self, version: &Version) -> &[Disc] {
        &self.discs[version.start as usize..][..usize::from(version.count)]
    }
}

/// The editions that are the same game: how a name ends, what to call it, and
/// how much of the game it has: 2 is more than the ordinary one, 0 is the
/// ordinary one in a box with extras.
const EDITIONS: &[(&str, &str, u8)] = &[
    ("Game of the Year Edition", "Game of the Year", 2),
    ("Edition Jeu de L'Annee", "Game of the Year", 2),
    ("Gioco dell'Anno", "Game of the Year", 2),
    ("Jubilaeumsausgabe", "Game of the Year", 2),
    ("Zombie of the Year Edition", "Zombie of the Year", 2),
    ("Legendary Edition", "Legendary", 2),
    ("Reaper of Souls - Ultimate Evil Edition", "Ultimate Evil", 2),
    ("Ultimate Edition", "Ultimate", 2),
    ("Ultimate Collection", "Ultimate", 2),
    ("Ultimate Sith Edition", "Ultimate Sith", 2),
    ("Ultimate Rapture Edition", "Ultimate Rapture", 0),
    ("The Ultimate Box", "Ultimate Box", 2),
    ("The Complete Edition", "Complete", 2),
    ("Complete Edition", "Complete", 2),
    ("Komplete Edition", "Komplete", 2),
    ("The Full Package", "Full Package", 2),
    ("National Treasure Edition", "National Treasure", 2),
    ("Enhanced Edition", "Enhanced", 2),
    ("Scholar of the First Sin", "Scholar of the First Sin", 2),
    ("Prepare to Die Edition", "Prepare to Die", 2),
    ("Dark Arisen", "Dark Arisen", 2),
    ("Director's Cut", "Director's Cut", 2),
    ("Gold Edition", "Gold", 2),
    ("Scholarship Edition", "Scholarship", 2),
    ("BFG Edition", "BFG", 2),
    ("Essentials Edition", "Essentials", 0),
    ("Essentials", "Essentials", 0),
    ("Limited Edition", "Limited", 0),
    ("Collector's Edition", "Collector's", 0),
    ("Special Edition", "Special", 0),
    ("Legacy Edition", "Legacy", 0),
    ("Premium Package", "Premium", 0),
];

/// The editions whose other disc is the add-ons, where its name says nothing.
const ADD_ON_EDITIONS: &[&str] = &["Game of the Year", "Legendary", "Ultimate"];

/// Names in other languages, and the name the game is under.
const TRANSLATED: &[(&str, &str)] = &[
    ("Terra-Media - Sombras de Mordor", "Middle-Earth - Shadow of Mordor"),
    ("Ved'mak 2 - Ubijcy korolej - Rasshirennoe izdanie", "Witcher 2, The - Assassins of Kings - Enhanced Edition"),
];

/// Discs sold as add-ons, which only their names say: how the name goes on
/// after the game's, and whether it is films rather than more game.
const ADD_ONS: &[(&str, bool)] = &[
    (" - Add-On Installation Disc", false),
    (" Add-On Installation Disc", false),
    (" - Add-On Content Pack", false),
    (" - Add-On Doppelpack", false),
    (" - Double Game Add-On Pack", false),
    (" - Bonus Content Disc", false),
    (" - Additional Content Selection", false),
    (" DLC", false),
];

/// Discs that name the game and then what they add: the game, the rest.
const EXPANSIONS: &[(&str, &str, bool)] = &[
    ("Dragon Age - Origins", "Awakening", false),
    ("Street Fighter IV", "The Ties That Bind", true),
];

const REGIONS: &[&str] = &["World", "USA", "Europe", "Japan", "Asia", "Korea", "Australia", "UK", "Germany", "France", "Italy", "Spain", "Brazil", "Canada", "Russia", "Poland", "Austria", "Switzerland", "Mexico", "Netherlands", "Sweden", "Taiwan", "China", "Hong Kong", "New Zealand", "Scandinavia", "Belgium", "Portugal", "Greece", "South Africa", "India"];

/// What a disc image's name says.
#[derive(Clone, Copy, Debug)]
pub struct Named<'a> {
    /// The name before its tags.
    pub base: &'a str,
    /// The game it is of.
    pub game: &'a str,
    pub edition: &'static str,
    rank: u8,
    /// What an add-on sold by itself is called.
    pub add_on: Option<&'a str>,
    pub regions: &'a str,
    pub languages: &'a str,
    /// Any other tag that tells releases apart.
    pub variant: &'a str,
    /// Beta, demo and the like.
    pub unfinished: &'a str,
    pub number: u8,
    rev: u8,
    pub role: Role,
    /// The tag that says what the disc is, as written.
    pub label: &'a str,
}

/// Whether `tag` holds `word`, without regard for case.
fn holds(tag: &str, word: &str) -> bool {
    tag.as_bytes().windows(word.len()).any(|part| part.eq_ignore_ascii_case(word.as_bytes()))
}

/// What a tag says a disc is for, if it says.
fn role_of(tag: &str) -> Option<Role> {
    let any = |words: &[&str]| words.iter().any(|word| holds(tag, word));
    Some(if any(&["bonus disc", "bonus dvd", "bonus content", "tutorial"]) {
        Role::Bonus
    } else if any(&["content install", "add-on", "dlc", "additional content", "inhaltspacks", "tsuika", "voice over", "title update", "data disc", "nightmare & multiplayer", "nightmare and multiplayer"]) {
        Role::Content
    } else if any(&["install"]) {
        Role::Install
    } else if any(&["single", "campaign", "campanha"]) {
        Role::Game
    } else if any(&["multiplay"]) {
        Role::Multiplayer
    } else if any(&["play", "game", "disco do jogo", "disque de jeu", "spieldisc", "disco di gioco", "igrovoj", "disco de juego", "dysk z gra", "igra"]) && !any(&["game bundle"]) {
        Role::Game
    } else {
        return None;
    })
}

/// Reads a disc image's file name.
pub fn read(file: &str) -> Named<'_> {
    let mut base = file.strip_suffix(".zip").unwrap_or(file).trim();
    // Taken from the end, so put in order after.
    let mut tags = [""; 12];
    let mut count = 0;
    while base.ends_with(')') && count < tags.len() {
        let Some(open) = base.rfind(" (") else { break };
        tags[count] = &base[open + 2..base.len() - 1];
        count += 1;
        base = base[..open].trim_end();
    }
    tags[..count].reverse();

    let mut named = Named { base, game: base, edition: "", rank: 1, add_on: None, regions: "", languages: "", variant: "", unfinished: "", number: 0, rev: 0, role: Role::Game, label: "" };
    let mut role = None;
    let mut of_tag = None;
    for &tag in &tags[..count] {
        let number = ["Disc ", "Disco ", "Disque ", "Game Disc ", "Volume "].iter().find_map(|word| tag.strip_prefix(word)).and_then(|rest| rest.split([' ', '-']).next()?.parse::<u8>().ok());
        if let Some(number) = number {
            // "Disc 1" and "Volume 1" both name the first.
            named.number = number;
            if tag.starts_with("Volume ") && tag.contains(" - ") {
                named.label = tag;
            }
        } else if tag.split(", ").all(|region| REGIONS.contains(&region)) && named.regions.is_empty() {
            named.regions = tag;
        } else if is_languages(tag) {
            named.languages = tag;
        } else if let Some(rev) = tag.strip_prefix("Rev ") {
            named.rev = rev.parse().unwrap_or(1);
        } else if ["Beta", "Demo", "Proto", "Sample", "Kiosk"].iter().any(|word| tag.starts_with(word)) {
            named.unfinished = tag;
        } else if tag.len() >= 10 && tag.as_bytes()[4] == b'-' && tag.as_bytes()[..4].iter().all(u8::is_ascii_digit) {
            // A date, which only an unfinished one has.
            named.variant = tag;
        } else if let Some(game) = tag.strip_suffix(" - Bonus Content") {
            // A box of two games, whose extra discs say whose they are.
            of_tag = Some(game);
            role = Some(Role::Content);
            named.label = "Bonus content";
        } else if let Some(found) = role_of(tag) {
            role = Some(found);
            named.label = tag;
        } else if !tag.contains("Game Bundle") {
            named.variant = tag;
        }
    }

    // The name: the Japanese or other title after a tilde, then another
    // language's, then what an add-on or an edition tacks on.
    let mut game = base.split(" ~ ").next().unwrap_or(base);
    if let Some(&(_, english)) = TRANSLATED.iter().find(|(other, _)| *other == game) {
        game = english;
    }
    let mut films = false;
    if let Some((before, after)) = game.split_once(" - Game Add-On Pack - ") {
        (game, named.add_on) = (before, Some(after));
    } else if let Some(&(of, more, bonus)) = EXPANSIONS.iter().find(|(of, more, _)| game.strip_prefix(of).and_then(|rest| rest.strip_prefix(" - ")) == Some(more)) {
        (game, named.add_on, films) = (of, Some(more), bonus);
    } else if let Some(&(ending, bonus)) = ADD_ONS.iter().find(|(ending, _)| game.ends_with(ending)) {
        game = &game[..game.len() - ending.len()];
        (named.add_on, films) = (Some(ending.trim_start_matches([' ', '-'])), bonus);
    }
    if let Some(&(ending, edition, rank)) = EDITIONS.iter().find(|(ending, ..)| game.strip_suffix(ending).is_some_and(|rest| rest.ends_with(" - "))) {
        game = &game[..game.len() - ending.len() - 3];
        (named.edition, named.rank) = (edition, rank);
    }
    named.game = of_tag.unwrap_or(game);
    named.role = role.unwrap_or(Role::Game);
    if named.add_on.is_some() {
        named.role = if films { Role::Bonus } else { Role::Content };
    }
    if role.is_none() && named.add_on.is_none() {
        if named.number >= 2 && ADD_ON_EDITIONS.contains(&named.edition) {
            named.role = Role::Content;
        } else if named.game == "Halo 4" && named.number == 2 {
            named.role = Role::Content;
        } else if named.game == "Metal Gear Solid V - The Phantom Pain" && named.number == 1 {
            named.role = Role::Install;
        }
    }
    named
}

impl Named<'_> {
    /// Where among a version's discs it goes: one of each, but for those the
    /// game is played from, which go by number.
    fn slot(&self) -> (Role, u8) {
        let number = match self.role {
            Role::Game => self.number.max(1),
            // A tutorial is not the bonus disc it may come with.
            Role::Bonus => u8::from(self.label == "Tutorial"),
            _ => 0,
        };
        (self.role, number)
    }

    /// Sold by itself, so of no release in particular.
    fn loose(&self) -> bool {
        self.add_on.is_some() && self.edition.is_empty()
    }

    fn regions(&self) -> impl Iterator<Item = &str> {
        self.regions.split(", ")
    }

    fn in_region(&self, region: &str) -> bool {
        self.regions().any(|r| r == region)
    }

    /// Only for the consoles of the east, whose releases are often their own.
    fn eastern(&self) -> bool {
        self.regions().all(|r| matches!(r, "Japan" | "Asia" | "Korea" | "China" | "Taiwan" | "Hong Kong"))
    }

    pub fn english(&self) -> bool {
        if self.languages.is_empty() {
            ["World", "USA", "Europe", "UK", "Australia", "Canada"].iter().any(|r| self.in_region(r))
        } else {
            self.languages.split(',').any(|l| l == "En")
        }
    }

    /// Whether this disc can go with a release like `other`.
    fn goes_with(&self, other: &Self) -> bool {
        self.in_region("World") || self.regions().any(|r| other.in_region(r)) || (!self.eastern() && !other.eastern())
    }

    /// How well this disc suits a release like `other`, of those that go with
    /// it.
    fn suits(&self, other: &Self) -> u32 {
        let shared = self.languages.split(',').filter(|l| !l.is_empty() && other.languages.split(',').any(|o| o == *l)).count().min(3) as u32;
        let same = |yes: bool, worth: u32| if yes { worth } else { 0 };
        same(self.regions == other.regions, 64)
            + same(self.regions().any(|r| other.in_region(r)), 32)
            + same(self.in_region("World"), 16)
            + same(self.languages == other.languages, 8)
            + shared
            + same(self.english() == other.english(), 4)
            + same(self.variant == other.variant, 2)
            + u32::from(9 - self.region_rank()) * 2
    }

    /// Smaller is more likely to be wanted.
    fn region_rank(&self) -> u8 {
        if self.in_region("World") {
            0
        } else if self.in_region("USA") && self.in_region("Europe") {
            1
        } else if self.regions == "Europe" {
            2
        } else if self.in_region("UK") {
            3
        } else if self.in_region("USA") || self.in_region("Europe") {
            4
        } else if self.in_region("Australia") || self.in_region("Canada") {
            5
        } else if self.in_region("Japan") {
            9
        } else {
            7
        }
    }
}

/// Two names as letters and figures alone, without regard for case.
fn compare(a: &str, b: &str) -> Ordering {
    let plain = |text| str::chars(text).filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase);
    plain(a).cmp(plain(b))
}

/// A file of the game being put together.
#[derive(Clone, Copy)]
struct File<'a> {
    at: u32,
    named: Named<'a>,
}

/// A version being put together.
struct Made<'a> {
    of: File<'a>,
    discs: Vec<Disc>,
    complete: bool,
}

fn disc(file: &File, extra: bool) -> Disc {
    Disc { title: file.at, role: file.named.role, number: file.named.number, extra, needed: false }
}

/// The versions of one game, the best first. `files` are those not replaced by
/// a later revision.
fn versions<'a>(files: &[File<'a>]) -> Vec<Made<'a>> {
    let played = files.iter().any(|f| f.named.role == Role::Game && !f.named.loose());
    let release = |f: &File<'a>| (f.named.edition, f.named.regions, f.named.languages, f.named.variant, f.named.unfinished);
    let mut made: Vec<Made<'a>> = Vec::new();
    // A release is told by the disc it is played from, or by an edition's
    // disc. The rest only add to one.
    let starts = |f: &&File<'a>| !played || f.named.role == Role::Game && !f.named.loose() || !f.named.edition.is_empty();
    for file in files.iter().filter(starts) {
        if made.iter().any(|m| release(&m.of) == release(file)) {
            continue;
        }
        let own: Vec<&File> = files.iter().filter(|f| release(f) == release(file) && (!f.named.loose() || !played)).collect();
        let mut discs: Vec<Disc> = own.iter().map(|f| disc(f, false)).collect();
        let mut slots: Vec<(Role, u8)> = own.iter().map(|f| f.named.slot()).collect();

        // What this release lacks and another has.
        let wanted = &file.named;
        let usable = |f: &&File<'a>| !f.named.loose() && f.named.unfinished.is_empty() && f.named.variant != "Alt" && f.named.goes_with(wanted);
        // A release of one unnumbered disc is not given a second to play.
        let numbered = own.iter().any(|f| f.named.role == Role::Game && f.named.number > 0);
        // An edition that names only what it adds is played from the ordinary
        // game's disc.
        let plays = slots.iter().any(|slot| slot.0 == Role::Game);
        let ordinary = |f: &File| !plays && f.named.edition.is_empty() && f.named.role == Role::Game;
        let mut best: Vec<(&File<'a>, u32)> = Vec::new();
        for other in files.iter().filter(usable).filter(|f| wanted.unfinished.is_empty() && (f.named.edition == wanted.edition || ordinary(f))) {
            let slot = other.named.slot();
            if slots.contains(&slot) || (slot.0 == Role::Game && plays && (!numbered || slot.1 < 2)) {
                continue;
            }
            let worth = other.named.suits(wanted) * 8 + u32::from(other.named.edition == wanted.edition) * 4 + u32::from(other.named.rev.min(3));
            match best.iter_mut().find(|(b, _)| b.named.slot() == slot) {
                Some(held) if held.1 >= worth => {}
                Some(held) => *held = (other, worth),
                None => best.push((other, worth)),
            }
        }
        for (other, _) in best {
            slots.push(other.named.slot());
            discs.push(disc(other, false));
        }
        let complete = !played || slots.iter().any(|slot| slot.0 == Role::Game);

        // Add-ons sold by themselves, the closest of each, for the ordinary
        // release to have if asked.
        if wanted.edition.is_empty() && played {
            let mut best: Vec<(&File<'a>, u32)> = Vec::new();
            for other in files.iter().filter(|f| f.named.loose() && f.named.goes_with(wanted)) {
                let worth = other.named.suits(wanted);
                match best.iter_mut().find(|(b, _)| b.named.add_on == other.named.add_on) {
                    Some(held) if held.1 >= worth => {}
                    Some(held) => *held = (other, worth),
                    None => best.push((other, worth)),
                }
            }
            discs.extend(best.iter().map(|(f, _)| disc(f, true)));
        }

        // Played from first, in order, then what adds, then what is extra.
        discs.sort_by_key(|d| (d.extra, d.role == Role::Bonus, d.number, d.role, d.title));
        let play = discs.iter().any(|d| d.role == Role::Game);
        for d in &mut discs {
            d.needed = play && d.role == Role::Install;
        }
        made.push(Made { of: *file, discs, complete });
    }

    made.sort_by_key(|m| {
        let named = &m.of.named;
        let languages = named.languages.split(',').count();
        (!named.unfinished.is_empty(), !m.complete, !named.english(), 2 - named.rank, named.region_rank(), !named.variant.is_empty(), usize::MAX - languages, m.of.at)
    });
    // Two names for the same discs are one choice.
    let mut kept: Vec<Made<'a>> = Vec::with_capacity(made.len());
    for version in made {
        let titles = |m: &Made| {
            let mut titles: Vec<u32> = m.discs.iter().map(|d| d.title).collect();
            titles.sort_unstable();
            titles
        };
        if !kept.iter().any(|k| titles(k) == titles(&version)) {
            kept.push(version);
        }
    }
    kept
}

/// Gives a numbered disc whose name does not say what it is what another
/// release calls the disc of that number.
fn label(files: &mut [File]) {
    let said: Vec<(&str, u8, Role)> = files.iter().filter(|f| !f.named.label.is_empty() && f.named.number > 0).map(|f| (f.named.edition, f.named.number, f.named.role)).collect();
    for file in files.iter_mut().filter(|f| f.named.label.is_empty() && f.named.number > 0 && f.named.add_on.is_none()) {
        if let Some(&(.., role)) = said.iter().find(|(edition, number, _)| (*edition, *number) == (file.named.edition, file.named.number)) {
            file.named.role = role;
        }
    }
}

/// The name of a game whose files these are.
fn name_of(files: &[File]) -> (Cow<'static, str>, u32) {
    let ordinary = files.iter().find(|f| f.named.edition.is_empty() && f.named.add_on.is_none());
    let one_edition = files.iter().all(|f| f.named.edition == files[0].named.edition);
    // Where its own name has to be given, one in another language will not do.
    let own = files.iter().find(|f| !TRANSLATED.iter().any(|(other, _)| f.named.base.starts_with(other))).unwrap_or(&files[0]);
    let name = match ordinary {
        Some(file) => file.named.game,
        // Only one edition of it: that is its name.
        None if one_edition && !own.named.edition.is_empty() && own.named.add_on.is_none() => own.named.base,
        None if files.iter().all(|f| f.named.loose()) => own.named.base,
        None => own.named.game,
    };
    let name = article_first(name.split(" ~ ").next().unwrap_or(name));
    // It stands in the list where a file of that name does.
    let lead = files.iter().find(|f| article_first(f.named.base).starts_with(&name)).unwrap_or(&files[0]).at;
    (Cow::Owned(name), lead)
}

/// A name with its article put first again, wherever Redump moved it from:
/// `Crew, The` and `Elder Scrolls IV, The - Oblivion`.
fn article_first(base: &str) -> String {
    let (head, rest) = base.split_once(" - ").map_or((base, ""), |(head, rest)| (head, rest));
    let joined = |head: String| if rest.is_empty() { head } else { format!("{head} - {rest}") };
    for article in ["The", "A", "An"] {
        if let Some(head) = head.strip_suffix(article).and_then(|head| head.strip_suffix(", ")) {
            return joined(format!("{article} {head}"));
        }
    }
    base.to_string()
}

/// Puts the disc images of `titles` together.
pub fn group(titles: &[Title]) -> Sets {
    let mut files: Vec<File> = titles.iter().enumerate().filter(|(_, t)| t.kind == Kind::Image && t.brew.is_none()).map(|(at, t)| File { at: at as u32, named: read(&t.file) }).collect();
    // By game, then as they were listed.
    files.sort_by(|a, b| compare(a.named.game, b.named.game).then(a.at.cmp(&b.at)));
    let mut sets = Sets { sets: Vec::new(), versions: Vec::new(), discs: Vec::with_capacity(files.len() * 2), of: vec![NONE; titles.len()] };
    for game in files.chunk_by(|a, b| compare(a.named.game, b.named.game) == Ordering::Equal) {
        // A later revision takes the place of an earlier.
        let replaced = |f: &File| {
            game.iter().any(|g| {
                let (a, b) = (&f.named, &g.named);
                b.rev > a.rev && (a.edition, a.add_on, a.regions, a.languages, a.variant, a.unfinished, a.number, a.label) == (b.edition, b.add_on, b.regions, b.languages, b.variant, b.unfinished, b.number, b.label)
            })
        };
        let mut current: Vec<File> = game.iter().copied().filter(|f| !replaced(f)).collect();
        label(&mut current);
        let made = versions(&current);
        let (name, lead) = name_of(game);
        let set = sets.sets.len() as u32;
        for file in game {
            sets.of[file.at as usize] = set;
        }
        sets.sets.push(Set { name, lead, start: sets.versions.len() as u32, count: made.len() as u16 });
        for version in made {
            sets.versions.push(Version { title: version.of.at, edition: version.of.named.edition, start: sets.discs.len() as u32, count: version.discs.len() as u16 });
            sets.discs.extend(version.discs);
        }
    }
    sets.sets.shrink_to_fit();
    sets.versions.shrink_to_fit();
    sets.discs.shrink_to_fit();
    sets
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::catalogue;

    #[test]
    fn reads_names() {
        let n = read("Grand Theft Auto V (World) (En,Fr) (Disc 1) (Install).zip");
        assert_eq!((n.game, n.regions, n.languages, n.number, n.role), ("Grand Theft Auto V", "World", "En,Fr", 1, Role::Install));
        let n = read("Fallout 3 - Game Add-On Pack - The Pitt and Operation - Anchorage (USA, Europe).zip");
        assert_eq!((n.game, n.add_on, n.role), ("Fallout 3", Some("The Pitt and Operation - Anchorage"), Role::Content));
        let n = read("Elder Scrolls IV, The - Oblivion - Game of the Year Edition (USA) (Disc 2) (Rev 1).zip");
        assert_eq!((n.game, n.edition, n.role, n.rev), ("Elder Scrolls IV, The - Oblivion", "Game of the Year", Role::Content, 1));
        assert_eq!(read("Halo 3 - ODST (World) (En) (Disc 2) (Multiplayer).zip").role, Role::Multiplayer);
        assert_eq!(read("Max Payne 3 (Germany) (En,De) (Disc 1) (Single Player Disc 1 und Multiplayer).zip").role, Role::Game);
        assert_eq!(read("BioShock - Ultimate Rapture Edition (USA) (BioShock 2 - Bonus Content).zip").game, "BioShock 2");
    }

    fn all() -> (Vec<Title>, Sets) {
        let titles = catalogue();
        let sets = group(&titles);
        (titles, sets)
    }

    fn set<'a>(sets: &'a Sets, name: &str) -> &'a Set {
        sets.sets.iter().find(|s| s.name == name).unwrap_or_else(|| panic!("no set called {name}"))
    }

    /// Each version's discs, as the number of each and what it is for.
    fn shapes(sets: &Sets, name: &str) -> Vec<Vec<(u8, Role)>> {
        // The unfinished are not whole.
        sets.versions(set(sets, name)).iter().filter(|v| sets.discs(v).iter().any(|d| d.number > 1 || d.role != Role::Game)).map(|v| sets.discs(v).iter().filter(|d| d.chosen()).map(|d| (d.number, d.role)).collect()).collect()
    }

    #[test]
    fn every_disc_image_can_be_had() {
        let (titles, sets) = all();
        let mut had = vec![false; titles.len()];
        for set in &sets.sets {
            for version in sets.versions(set) {
                for disc in sets.discs(version) {
                    had[disc.title as usize] = true;
                }
            }
        }
        // All but what a later revision replaced, and other regions' copies
        // of an add-on or an extra that is offered.
        let offered = |file: &str| {
            let a = read(file);
            matches!(a.role, Role::Content | Role::Bonus) && titles.iter().zip(&had).any(|(t, &had)| had && t.kind == Kind::Image && {
                let b = read(&t.file);
                (a.game, a.role, a.add_on) == (b.game, b.role, b.add_on)
            })
        };
        let missing: Vec<&str> = titles.iter().zip(&had).filter(|(t, had)| t.kind == Kind::Image && !**had).map(|(t, _)| &*t.file).filter(|file| !replaced_in(&titles, file) && !offered(file)).collect();
        assert!(missing.is_empty(), "{} missing: {:#?}", missing.len(), &missing[..missing.len().min(40)]);
    }

    fn replaced_in(titles: &[Title], file: &str) -> bool {
        let a = read(file);
        titles.iter().any(|t| {
            let b = read(&t.file);
            b.rev > a.rev && (a.base, a.regions, a.languages, a.variant, a.number, a.label) == (b.base, b.regions, b.languages, b.variant, b.number, b.label)
        })
    }

    #[test]
    fn no_version_has_two_discs_for_one_thing() {
        let (titles, sets) = all();
        for set in &sets.sets {
            for version in sets.versions(set) {
                let mut slots: Vec<(Role, u8)> = sets.discs(version).iter().filter(|d| !d.extra).map(|d| Named { role: d.role, ..read(&titles[d.title as usize].file) }.slot()).collect();
                let count = slots.len();
                slots.sort();
                slots.dedup();
                assert_eq!(slots.len(), count, "{}: {:?}", set.name, sets.discs(version).iter().map(|d| &titles[d.title as usize].file).collect::<Vec<_>>());
            }
        }
    }

    #[test]
    fn games_of_several_discs_come_whole() {
        use Role::*;
        let (_, sets) = all();
        for version in shapes(&sets, "Grand Theft Auto V") {
            assert_eq!(version, [(1, Install), (2, Game)]);
        }
        for version in shapes(&sets, "Halo 4") {
            assert_eq!(version, [(1, Game), (2, Content)]);
        }
        for version in shapes(&sets, "Lost Odyssey") {
            assert_eq!(version, [(1, Game), (2, Game), (3, Game), (4, Game)]);
        }
        for version in shapes(&sets, "Blue Dragon") {
            assert_eq!(version, [(1, Game), (2, Game), (3, Game)]);
        }
        assert_eq!(shapes(&sets, "Assassin's Creed III")[0], [(1, Game), (2, Multiplayer)]);
        assert_eq!(shapes(&sets, "L.A. Noire")[0].len(), 4);
        assert_eq!(shapes(&sets, "Wolfenstein - The New Order")[0].len(), 4);
        assert_eq!(shapes(&sets, "Call of Duty - Advanced Warfare")[0], [(0, Game), (0, Install)]);
    }

    #[test]
    fn editions_take_the_game_from_the_ordinary_release() {
        use Role::*;
        let (titles, sets) = all();
        for name in ["Fallout 3", "Dishonored", "Fallout - New Vegas", "Elder Scrolls V, The - Skyrim", "Dragon Age - Origins"] {
            let name = &article_first(name);
            let best = &sets.versions(set(&sets, name))[0];
            assert!(!best.edition.is_empty(), "{name}");
            let discs: Vec<_> = sets.discs(best).iter().filter(|d| d.chosen()).map(|d| (d.role, read(&titles[d.title as usize].file).edition.is_empty())).collect();
            assert_eq!(discs.first().map(|d| d.0), Some(Game), "{name}: {discs:?}");
            assert!(discs.iter().any(|d| d.0 == Content), "{name}: {discs:?}");
        }
    }

    /// `cargo test -p flux-core dump -- --ignored --nocapture` prints every
    /// game of more than one disc, to be read through.
    #[test]
    #[ignore]
    fn dump() {
        let (titles, sets) = all();
        for set in &sets.sets {
            let versions = sets.versions(set);
            if !versions.iter().any(|v| sets.discs(v).len() > 1) {
                continue;
            }
            println!("== {} ({} versions)", set.name, versions.len());
            for v in versions {
                let named = read(&titles[v.title as usize].file);
                print!("  [{}|{}|{}|{}{}]", v.edition, named.regions, named.languages, named.variant, named.unfinished);
                for d in sets.discs(v) {
                    let n = read(&titles[d.title as usize].file);
                    print!(" {}{:?}{}{}", d.number, d.role, if d.extra { "+" } else { "" }, if n.regions == named.regions && n.edition == v.edition { "".to_string() } else { format!("<{}{}>", n.edition, n.regions) });
                }
                println!();
            }
        }
    }
}
