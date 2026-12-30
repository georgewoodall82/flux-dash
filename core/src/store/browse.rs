//! Finding a way round the store: its pages along the top, the rows of the
//! front page, grids of tiles, a game's own page and lists of add-ons or of
//! what a search found.

use std::collections::HashSet;

use super::{Ask, Listing, ROWS, Store};
use crate::anim::Smooth;
use crate::archive::{self, Kind, Title};
use crate::input::Button;
use crate::shop::{self, Aisle, Order, Shelf, Style};
use crate::shopart::Piece;
use crate::trainers;

/// Tiles across a grid, and rows of them in view.
pub const COLUMNS: usize = 7;
pub const GRID_ROWS: usize = 3;
/// How much of a row of the front page is in view: tiles, and wide cards.
pub const TILES: usize = 7;
pub const CARDS: usize = 4;
/// Games shown as being like the one on its page.
const SIMILAR: usize = 7;

/// A part of the store, along its top.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Home,
    Games,
    Arcade,
    Indie,
    Addons,
    Trainers,
    Homebrew,
}

impl Page {
    pub const ALL: [Self; 7] = [Self::Home, Self::Games, Self::Arcade, Self::Indie, Self::Addons, Self::Trainers, Self::Homebrew];

    pub fn name(self) -> &'static str {
        match self {
            Self::Home => "Home",
            Self::Games => "Games",
            Self::Arcade => "Arcade",
            Self::Indie => "Indie",
            Self::Addons => "Add-ons",
            Self::Trainers => "Trainers",
            Self::Homebrew => "Homebrew",
        }
    }

    pub fn at(self) -> usize {
        Self::ALL.iter().position(|&page| page == self).unwrap_or(0)
    }

    fn aisle(self) -> Option<Aisle> {
        match self {
            Self::Games => Some(Aisle::Games),
            Self::Arcade => Some(Aisle::Arcade),
            Self::Indie => Some(Aisle::Indie),
            _ => None,
        }
    }
}

/// One tile of a grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    /// Among the shop's products.
    Game(u32),
    /// Among the homebrew store's titles.
    Package(u32),
    /// The add-ons no game was found for.
    Loose,
    /// An add-on or title update a search found, among the Archive's titles.
    Addon(u32),
    /// The trainers of the title with this id.
    Trainers(u32),
}

/// What a grid is of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GridOf {
    Aisle(Aisle),
    Collection(shop::Item),
    Addons,
    /// The games there are trainers for.
    Trainers,
    Homebrew,
    /// What the words that head it name.
    Search,
}

/// A chip over a grid, which keeps it to a part.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chip {
    All,
    /// Those of the games on the console, and how many.
    Mine(usize),
    Genre(usize),
    /// Homebrew with a newer version than is installed.
    Updates(usize),
    Category(String),
    /// What a search found, of one kind: and how many.
    Games(usize),
    Addons(usize),
    Homebrew(usize),
}

impl Chip {
    pub fn name(&self) -> String {
        match self {
            Self::All => "All".to_string(),
            Self::Mine(count) => format!("Your games ({count})"),
            Self::Genre(genre) => shop::GENRES[*genre].1.to_string(),
            Self::Updates(count) => format!("Updates ({count})"),
            Self::Category(name) => name.clone(),
            Self::Games(count) => format!("Games ({count})"),
            Self::Addons(count) => format!("Add-ons ({count})"),
            Self::Homebrew(count) => format!("Homebrew ({count})"),
        }
    }
}

pub struct Grid {
    pub of: GridOf,
    pub title: String,
    pub tiles: Vec<Tile>,
    pub at: usize,
    /// The first row in view, and where the view is on its way there.
    pub top: usize,
    pub scroll: Smooth,
    pub chips: Vec<Chip>,
    pub chip: usize,
    /// The cursor is among the chips.
    pub on_chips: bool,
    pub order: Order,
}

pub struct Front {
    pub shelves: Vec<Shelf>,
    pub row: usize,
    /// Where each row's cursor is, the first in view, and on its way there.
    pub cols: Vec<usize>,
    pub firsts: Vec<usize>,
    pub slides: Vec<Smooth>,
    /// The row at the top, on its way there.
    pub scroll: Smooth,
}

/// What of a game's page the cursor is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Area {
    Buttons,
    Shots,
    Similar,
}

/// A button of a game's page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Act {
    /// Play what is on the console under its title id.
    Play(u32),
    Get,
    Addons(usize),
}

pub struct Game {
    pub product: u32,
    pub area: Area,
    pub at: usize,
    pub similar: Vec<u32>,
    /// From the top of the page to its foot.
    pub scroll: Smooth,
}

/// What a list of lines is of; which lines, and where in them, is in
/// [`Store::shown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lines {
    /// A game's add-ons.
    Addons(u32),
    Loose,
}

pub enum View {
    /// The front page, or a tab that is still being opened.
    Front(Front),
    Grid(Grid),
    Game(Game),
    /// A game's screenshot filling the screen.
    Shot { product: u32, at: u8 },
    List(Lines),
}

/// How a game stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Have {
    No,
    Installed,
    /// Discs here, of those it is made of.
    Part(usize, usize),
    Waiting,
    Downloading(f32),
}

impl Front {
    pub(super) fn new(shelves: Vec<Shelf>) -> Self {
        let count = shelves.len();
        Self { shelves, row: 0, cols: vec![0; count], firsts: vec![0; count], slides: vec![Smooth::new(0.0, 16.0); count], scroll: Smooth::new(0.0, 14.0) }
    }

    pub fn item(&self) -> Option<shop::Item> {
        self.shelves.get(self.row)?.items.get(*self.cols.get(self.row)?).copied()
    }

    /// Keeps the cursor of the row it is on in view.
    fn keep(&mut self) {
        let Some(shelf) = self.shelves.get(self.row) else { return };
        let across = match shelf.style {
            Style::Hero => return,
            Style::Tiles => TILES,
            Style::Cards => CARDS,
        };
        let (row, col) = (self.row, self.cols[self.row]);
        let first = &mut self.firsts[row];
        if col < *first {
            *first = col;
        } else if col >= *first + across {
            *first = col + 1 - across;
        }
        self.slides[row].target = *first as f32;
    }

    fn press(&mut self, button: Button) -> bool {
        let Some(shelf) = self.shelves.get(self.row) else { return false };
        let (count, hero) = (shelf.items.len().max(1), shelf.style == Style::Hero);
        let col = self.cols[self.row];
        // The large one, then two over two beside it.
        let moved = match button {
            Button::Left if hero => Some(match col {
                0 => count - 1,
                1 | 3 => 0,
                _ => col - 1,
            }),
            Button::Right if hero => Some((col + 1) % count),
            Button::Up if hero && col >= 3 => Some(col - 2),
            Button::Down if hero && (col == 1 || col == 2) && col + 2 < count => Some(col + 2),
            Button::Left => Some((col + count - 1) % count),
            Button::Right => Some((col + 1) % count),
            _ => None,
        };
        if let Some(to) = moved {
            self.cols[self.row] = to;
            self.keep();
            return true;
        }
        let last = self.shelves.len() - 1;
        let to = match button {
            Button::Up => self.row.saturating_sub(1),
            Button::Down => (self.row + 1).min(last),
            Button::Lt => self.row.saturating_sub(3),
            Button::Rt => (self.row + 3).min(last),
            _ => return false,
        };
        let moved = to != self.row;
        self.row = to;
        self.scroll.target = to as f32;
        moved
    }
}

impl Grid {
    pub fn tile(&self) -> Option<Tile> {
        self.tiles.get(self.at).copied()
    }

    fn keep(&mut self) {
        let row = self.at / COLUMNS;
        if row < self.top {
            self.top = row;
        } else if row >= self.top + GRID_ROWS {
            self.top = row + 1 - GRID_ROWS;
        }
        self.top = self.top.min(self.tiles.len().div_ceil(COLUMNS).saturating_sub(GRID_ROWS));
        self.scroll.target = self.top as f32;
    }

    fn go(&mut self, to: usize) -> bool {
        let to = to.min(self.tiles.len().saturating_sub(1));
        let moved = to != self.at;
        self.at = to;
        self.keep();
        moved
    }
}

impl Store {
    pub fn view(&self) -> &View {
        // There is always the page's own at the bottom.
        self.views.last().expect("a view")
    }

    /// The title at `at`: of the Archive's list, or past its end the homebrew
    /// store's.
    pub fn title_at(&self, at: usize) -> Option<&Title> {
        match at.checked_sub(self.titles.len()) {
            None => self.titles.get(at),
            Some(at) => self.brew.get(at),
        }
    }

    /// The title chosen in a list.
    pub fn chosen(&self) -> Option<&Title> {
        match self.view() {
            View::List(_) => self.title_at(*self.shown.get(self.at)?),
            _ => None,
        }
    }

    /// The game from discs that the title at `at` is one of.
    pub fn set_of(&self, at: usize) -> Option<usize> {
        if at >= self.titles.len() {
            return None;
        }
        self.sets.of(at).map(|(set, _)| set)
    }

    /// What the line for the title at `at` is called.
    pub fn row_name(&self, at: usize) -> &str {
        match self.set_of(at).and_then(|set| self.sets.get(set)) {
            Some(set) => &set.name,
            None => self.title_at(at).map_or("", |title| &title.name),
        }
    }

    /// How a game stands.
    pub fn having(&self, product: u32) -> Have {
        let Some(product) = self.shop.products.get(product as usize) else { return Have::No };
        let lead = product.lead as usize;
        let going = |file: &str| self.active.as_ref().filter(|active| active.title.file == file).map(|active| Have::Downloading(active.fraction()));
        if let Some(set) = product.set.map(|set| set as usize) {
            if self.set_queued(set) {
                let of_set = |active: &&super::Active| self.titles.iter().position(|t| t.file == active.title.file).and_then(|at| self.set_of(at)) == Some(set);
                return self.active.as_ref().filter(of_set).map_or(Have::Waiting, |active| Have::Downloading(active.fraction()));
            }
            return match self.had(set) {
                Some((here, wanted)) if here >= wanted => Have::Installed,
                Some((here, wanted)) => Have::Part(here, wanted),
                None => Have::No,
            };
        }
        let Some(title) = self.titles.get(lead) else { return Have::No };
        if let Some(going) = going(&title.file) {
            going
        } else if self.is_queued(title) {
            Have::Waiting
        } else if self.is_installed(title) {
            Have::Installed
        } else {
            Have::No
        }
    }

    /// The buttons of a game's page.
    pub fn acts(&self, product: u32) -> Vec<Act> {
        let Some(found) = self.shop.products.get(product as usize) else { return Vec::new() };
        let mut acts = Vec::new();
        let playable = found.id.filter(|id| self.mine.contains(id));
        acts.extend(playable.map(Act::Play));
        // What the console has already by another way may still be had again
        // from here, but not what was had from here.
        if !matches!(self.having(product), Have::Installed) || playable.is_none() {
            acts.push(Act::Get);
        }
        if !found.addons.is_empty() {
            acts.push(Act::Addons(found.addons.len()));
        }
        acts
    }

    /// Whether a game with this title id is on the console.
    pub fn owns(&self, id: u32) -> bool {
        self.mine.contains(&id)
    }

    /// What the game with this title id is called, for its trainers.
    pub fn trained_name(&self, id: u32) -> &str {
        let listed = self.shop.by_id(id).map(|product| self.shop.products[product as usize].name.as_str());
        listed.filter(|name| trainers::suits(id, name)).or_else(|| trainers::of(id).first().map(|trainer| trainer.name.as_str())).unwrap_or("")
    }

    /// The title ids there are trainers for, by their games' names.
    fn trained(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = trainers::pack().iter().map(|trainer| trainer.title_id).collect();
        ids.dedup();
        ids.sort_by_cached_key(|&id| self.trained_name(id).to_lowercase());
        ids
    }

    /// How many add-ons there are for a title id.
    pub fn addons_of(&self, id: u32) -> usize {
        self.shop.by_id(id).map_or(0, |product| self.shop.products[product as usize].addons.len())
    }

    fn grid(&self, of: GridOf, title: String) -> Grid {
        let mut grid = Grid { of, title, tiles: Vec::new(), at: 0, top: 0, scroll: Smooth::new(0.0, 14.0), chips: Vec::new(), chip: 0, on_chips: false, order: Order::Popular };
        self.fill(&mut grid);
        grid
    }

    /// Works out a grid's chips and tiles, keeping the tile chosen if it can.
    fn fill(&self, grid: &mut Grid) {
        let chosen = grid.tile();
        let chip = grid.chips.get(grid.chip).cloned();
        let found = if grid.of == GridOf::Search { self.search_for(&grid.title) } else { Vec::new() };
        grid.chips = match &grid.of {
            GridOf::Aisle(aisle) => std::iter::once(Chip::All).chain(self.shop.genres(*aisle).into_iter().map(Chip::Genre)).collect(),
            GridOf::Trainers => {
                // The games on the console come first, where any has one.
                let mine = self.mine.iter().filter(|&&id| !trainers::of(id).is_empty()).count();
                if mine > 0 { vec![Chip::Mine(mine), Chip::All] } else { Vec::new() }
            }
            GridOf::Homebrew => {
                let mut chips = vec![Chip::All];
                let updates = self.brew.iter().filter(|title| self.has_update(title)).count();
                if updates > 0 {
                    chips.push(Chip::Updates(updates));
                }
                for package in self.brew.iter().filter_map(|title| title.brew.as_ref()) {
                    let category = Chip::Category(package.category.clone());
                    if !chips.contains(&category) {
                        chips.push(category);
                    }
                }
                chips
            }
            GridOf::Search => {
                let count = |of: fn(&Tile) -> bool| found.iter().filter(|tile| of(tile)).count();
                let kinds: Vec<Chip> = [
                    Chip::Games(count(|tile| matches!(tile, Tile::Game(_)))),
                    Chip::Homebrew(count(|tile| matches!(tile, Tile::Package(_)))),
                    Chip::Addons(count(|tile| matches!(tile, Tile::Addon(_)))),
                ]
                .into_iter()
                .filter(|chip| !matches!(chip, Chip::Games(0) | Chip::Homebrew(0) | Chip::Addons(0)))
                .collect();
                // Of one kind, there is nothing to narrow.
                if kinds.len() < 2 { Vec::new() } else { std::iter::once(Chip::All).chain(kinds).collect() }
            }
            _ => Vec::new(),
        };
        grid.chip = chip.and_then(|chip| grid.chips.iter().position(|c| {
            // One with a count is the same whatever the count.
            *c == chip || matches!((c, &chip), (Chip::Updates(_), Chip::Updates(_)) | (Chip::Mine(_), Chip::Mine(_)) | (Chip::Games(_), Chip::Games(_)) | (Chip::Addons(_), Chip::Addons(_)) | (Chip::Homebrew(_), Chip::Homebrew(_)))
        })).unwrap_or(0);
        let chip = grid.chips.get(grid.chip).unwrap_or(&Chip::All);
        grid.tiles = match &grid.of {
            GridOf::Aisle(aisle) => {
                let genre = match chip {
                    Chip::Genre(genre) => Some(shop::GENRES[*genre].0),
                    _ => None,
                };
                self.shop.browse(Some(*aisle), genre, grid.order).into_iter().map(Tile::Game).collect()
            }
            GridOf::Collection(item) => {
                let mut games = self.shop.collection(*item);
                self.shop.sort(&mut games, grid.order);
                games.into_iter().map(Tile::Game).collect()
            }
            GridOf::Addons => {
                let loose = (!self.shop.loose.is_empty()).then_some(Tile::Loose);
                self.shop.with_addons(&self.mine).into_iter().map(Tile::Game).chain(loose).collect()
            }
            GridOf::Trainers => {
                let mine = matches!(chip, Chip::Mine(_));
                self.trained().into_iter().filter(|id| !mine || self.mine.contains(id)).map(Tile::Trainers).collect()
            }
            GridOf::Homebrew => (0..self.brew.len() as u32)
                .filter(|&at| {
                    let title = &self.brew[at as usize];
                    match chip {
                        Chip::All => true,
                        Chip::Updates(_) => self.has_update(title),
                        Chip::Category(name) => title.brew.as_ref().is_some_and(|package| package.category == *name),
                        _ => false,
                    }
                })
                .map(Tile::Package)
                .collect(),
            GridOf::Search => found
                .into_iter()
                .filter(|tile| match chip {
                    Chip::Games(_) => matches!(tile, Tile::Game(_)),
                    Chip::Addons(_) => matches!(tile, Tile::Addon(_)),
                    Chip::Homebrew(_) => matches!(tile, Tile::Package(_)),
                    _ => true,
                })
                .collect(),
        };
        let at = chosen.and_then(|chosen| grid.tiles.iter().position(|&tile| tile == chosen)).unwrap_or(0);
        grid.at = at;
        grid.keep();
    }

    /// What a page shows first.
    fn root(&self, page: Page) -> View {
        match page {
            Page::Home => View::Front(Front::new(self.shop.front(self.day, &self.mine))),
            Page::Addons => View::Grid(self.grid(GridOf::Addons, "Add-ons".to_string())),
            Page::Trainers => View::Grid(self.grid(GridOf::Trainers, "Trainers".to_string())),
            Page::Homebrew => View::Grid(self.grid(GridOf::Homebrew, "Homebrew".to_string())),
            _ => {
                let aisle = page.aisle().unwrap_or(Aisle::Games);
                View::Grid(self.grid(GridOf::Aisle(aisle), page.name().to_string()))
            }
        }
    }

    /// Shows a page as it is at first.
    pub fn turn_to(&mut self, page: Page) {
        self.page = page;
        self.query.clear();
        self.views = vec![self.root(page)];
    }

    /// Works out again what every view shows, as the lists or the games on the
    /// console have changed, keeping the cursor where it was.
    pub fn refresh(&mut self) {
        let mut views = std::mem::take(&mut self.views);
        for view in &mut views {
            match view {
                View::Front(front) => {
                    let (row, cols) = (front.row, std::mem::take(&mut front.cols));
                    let (firsts, title) = (std::mem::take(&mut front.firsts), front.shelves.get(row).map(|shelf| shelf.title.clone()));
                    let scrolled = front.scroll;
                    let old: Vec<String> = front.shelves.iter().map(|shelf| shelf.title.clone()).collect();
                    *front = Front::new(self.shop.front(self.day, &self.mine));
                    // Each row keeps its place, whichever rows came or went.
                    for (at, shelf) in front.shelves.iter().enumerate() {
                        if let Some(was) = old.iter().position(|title| *title == shelf.title) {
                            front.cols[at] = cols[was].min(shelf.items.len().saturating_sub(1));
                            front.firsts[at] = firsts[was];
                            front.slides[at].set(firsts[was] as f32);
                        }
                    }
                    front.row = title.and_then(|title| front.shelves.iter().position(|shelf| shelf.title == title)).unwrap_or(row.min(front.shelves.len().saturating_sub(1)));
                    front.scroll = scrolled;
                    front.scroll.target = front.row as f32;
                }
                View::Grid(grid) => self.fill(grid),
                View::Game(game) => {
                    let count = self.acts(game.product).len();
                    if game.area == Area::Buttons {
                        game.at = game.at.min(count.saturating_sub(1));
                    }
                }
                View::Shot { .. } => {}
                View::List(lines) => self.line_up(*lines),
            }
        }
        if views.is_empty() {
            views.push(self.root(self.page));
        }
        self.views = views;
    }

    /// Picks the lines of a list, keeping the cursor in view.
    fn line_up(&mut self, lines: Lines) {
        let chosen = self.shown.get(self.at).copied();
        self.shown = match lines {
            Lines::Addons(product) => self.shop.products.get(product as usize).map_or_else(Vec::new, |product| product.addons.iter().map(|&at| at as usize).collect()),
            Lines::Loose => self.shop.loose.iter().map(|&at| at as usize).collect(),
        };
        self.at = chosen.and_then(|chosen| self.shown.iter().position(|&at| at == chosen)).unwrap_or(self.at).min(self.shown.len().saturating_sub(1));
        self.scroll_list();
    }

    /// Everything `query` names: games, the most popular first, then
    /// homebrew, then add-ons.
    fn search_for(&self, query: &str) -> Vec<Tile> {
        if query.is_empty() {
            return Vec::new();
        }
        // A game from discs is one tile, whichever of its names is searched
        // for.
        let mut games: Vec<u32> = (0..self.shop.products.len() as u32)
            .filter(|&at| {
                let product = &self.shop.products[at as usize];
                archive::matches(&product.name, query) || self.titles.get(product.lead as usize).is_some_and(|title| title.matches(query))
            })
            .collect();
        self.shop.sort(&mut games, Order::Popular);
        let brew = self.brew.iter().enumerate().filter(|(_, title)| title.matches(query)).map(|(at, _)| Tile::Package(at as u32));
        let added = self.titles.iter().enumerate().filter(|(_, title)| matches!(title.kind, Kind::AddOn | Kind::Update) && title.matches(query)).map(|(at, _)| Tile::Addon(at as u32));
        games.into_iter().map(Tile::Game).chain(brew).chain(added).collect()
    }

    fn scroll_list(&mut self) {
        if self.at < self.first {
            self.first = self.at;
        } else if self.at >= self.first + ROWS {
            self.first = self.at + 1 - ROWS;
        }
        self.first = self.first.min(self.shown.len().saturating_sub(ROWS));
    }

    fn open_list(&mut self, lines: Lines) {
        (self.at, self.first) = (0, 0);
        self.shown.clear();
        self.line_up(lines);
        self.views.push(View::List(lines));
    }

    /// Shows what the words typed name, over what was showing. A new search
    /// takes the place of the last, and of what was opened from it.
    pub fn search(&mut self, query: &str) {
        self.query = query.trim().to_string();
        if let Some(at) = self.views.iter().position(|view| matches!(view, View::Grid(grid) if grid.of == GridOf::Search)) {
            self.views.truncate(at);
        }
        if !self.query.is_empty() {
            let grid = self.grid(GridOf::Search, self.query.clone());
            self.views.push(View::Grid(grid));
        }
    }

    /// Opens a game's page.
    pub fn open_game(&mut self, product: u32) {
        let Some(found) = self.shop.products.get(product as usize) else { return };
        if let Some(id) = found.id {
            self.stock.words(id);
        }
        let similar = self.shop.similar(product, SIMILAR);
        self.views.push(View::Game(Game { product, area: Area::Buttons, at: 0, similar, scroll: Smooth::new(0.0, 12.0) }));
    }

    /// Opens the add-ons of the game with this title id, or once the list has
    /// been read.
    pub fn show_addons(&mut self, id: u32) {
        match self.shop.by_id(id) {
            Some(product) => {
                (self.wanted_addons, self.page) = (None, Page::Addons);
                self.views = vec![self.root(Page::Addons)];
                self.open_list(Lines::Addons(product));
            }
            None if self.listing != Listing::Ready => self.wanted_addons = Some(id),
            None => self.wanted_addons = None,
        }
    }

    /// Where a picture of a game is to be had: Microsoft's, and LaunchBox's
    /// where Microsoft has none.
    pub fn picture_of(&self, product: u32, piece: Piece) -> Option<(u32, Piece)> {
        let found = self.shop.products.get(product as usize)?;
        let theirs = self.shop.theirs(product).and_then(|game| match piece {
            Piece::Front => game.front,
            Piece::Back => game.back,
            Piece::Shot(n) => game.shots().get(usize::from(n).checked_sub(1)?).copied(),
            _ => None,
        });
        let theirs = theirs.map(|number| (number, Piece::Launchbox));
        let Some(id) = found.id else { return theirs };
        // What Microsoft's record says there is none of is not asked for.
        let none = match piece {
            Piece::Back => self.shop.stored(product).is_some_and(|facts| !facts.background),
            Piece::Shot(_) => self.shop.stored(product).is_none_or(|facts| facts.shots == 0),
            _ => false,
        };
        match theirs {
            Some(theirs) if none || self.stock.without(id, piece) => Some(theirs),
            _ => Some((id, piece)),
        }
    }

    /// Screenshots a game has.
    pub fn shots(&self, product: u32) -> u8 {
        let count = self.shop.facts(product).map_or(0, |facts| facts.shots).min(4);
        (1..=count).filter(|&n| self.picture_of(product, Piece::Shot(n)).is_some_and(|(id, piece)| !self.stock.without(id, piece))).count() as u8
    }

    /// Moves what is gliding. True while it moves.
    pub fn step(&mut self, dt: f32) -> bool {
        match self.views.last_mut() {
            Some(View::Front(front)) => front.slides.iter_mut().fold(front.scroll.step(dt), |moving, slide| slide.step(dt) | moving),
            Some(View::Grid(grid)) => grid.scroll.step(dt),
            Some(View::Game(game)) => game.scroll.step(dt),
            _ => false,
        }
    }

    /// Goes back from the view on top, or else out of the store.
    fn back(&mut self) -> Ask {
        if self.views.len() > 1 {
            if matches!(self.views.pop(), Some(View::Grid(grid)) if grid.of == GridOf::Search) {
                self.query.clear();
            }
            if let View::List(lines) = *self.view() {
                self.line_up(lines);
            }
            return Ask::Moved;
        }
        if self.tabbed {
            return Ask::Close;
        }
        if self.page == Page::Home {
            return Ask::Close;
        }
        self.turn_to(Page::Home);
        Ask::Moved
    }

    /// What a button does on a page of the store.
    pub(super) fn browse(&mut self, button: Button) -> Ask {
        match button {
            Button::Lb | Button::Rb => {
                let count = Page::ALL.len();
                let by = if button == Button::Lb { count - 1 } else { 1 };
                return Ask::Turn(Page::ALL[(self.page.at() + by) % count]);
            }
            Button::Y => return Ask::Search,
            Button::Start => return Ask::Account,
            Button::Back if self.stoppable() => return Ask::StopAll,
            Button::B => return self.back(),
            _ => {}
        }
        let Some(view) = self.views.last_mut() else { return Ask::Nothing };
        match view {
            View::Front(front) => {
                if button == Button::A {
                    return match front.item() {
                        Some(shop::Item::Game(product)) => {
                            self.open_game(product);
                            Ask::Moved
                        }
                        Some(item) => {
                            let title = match item {
                                shop::Item::Series(series) => shop::SERIES[series as usize].0,
                                shop::Item::Publisher(publisher) => shop::PUBLISHERS[publisher as usize].0,
                                shop::Item::Game(_) => "",
                            };
                            let grid = self.grid(GridOf::Collection(item), title.to_string());
                            self.views.push(View::Grid(grid));
                            Ask::Moved
                        }
                        None => Ask::Nothing,
                    };
                }
                if front.press(button) { Ask::Moved } else { Ask::Nothing }
            }
            View::Grid(grid) => {
                if grid.on_chips {
                    let count = grid.chips.len();
                    match button {
                        Button::Left | Button::Right => {
                            let by = if button == Button::Left { count - 1 } else { 1 };
                            grid.chip = (grid.chip + by) % count;
                        }
                        Button::Down | Button::A => {
                            grid.on_chips = false;
                            return Ask::Moved;
                        }
                        _ => return Ask::Nothing,
                    }
                    let mut taken = self.take_grid();
                    taken.at = 0;
                    taken.tiles.clear();
                    self.fill(&mut taken);
                    self.views.push(View::Grid(taken));
                    return Ask::Moved;
                }
                let count = grid.tiles.len();
                let moved = match button {
                    Button::A => {
                        return match grid.tile() {
                            Some(Tile::Game(product)) => {
                                // Under Add-ons it is the add-ons that are
                                // wanted.
                                if grid.of == GridOf::Addons {
                                    self.open_list(Lines::Addons(product));
                                } else {
                                    self.open_game(product);
                                }
                                Ask::Moved
                            }
                            Some(Tile::Package(at)) => Ask::Download(self.titles.len() + at as usize),
                            // An add-on has no page: what is asked of it is
                            // asked at once.
                            Some(Tile::Addon(at)) => Ask::Download(at as usize),
                            Some(Tile::Trainers(id)) => Ask::Trainers(id),
                            Some(Tile::Loose) => {
                                self.open_list(Lines::Loose);
                                Ask::Moved
                            }
                            None => Ask::Nothing,
                        };
                    }
                    Button::X if matches!(grid.of, GridOf::Aisle(_) | GridOf::Collection(_)) => {
                        let mut taken = self.take_grid();
                        taken.order = taken.order.next();
                        taken.tiles.clear();
                        taken.at = 0;
                        self.fill(&mut taken);
                        self.views.push(View::Grid(taken));
                        return Ask::Moved;
                    }
                    Button::Left if count > 0 => grid.go(grid.at.saturating_sub(1)),
                    Button::Right if count > 0 => grid.go(grid.at + 1),
                    Button::Up if grid.at >= COLUMNS => grid.go(grid.at - COLUMNS),
                    Button::Up if !grid.chips.is_empty() => {
                        grid.on_chips = true;
                        true
                    }
                    // A short last row is reached from above it.
                    Button::Down if count > 0 && grid.at / COLUMNS < (count - 1) / COLUMNS => grid.go(grid.at + COLUMNS),
                    Button::Lt | Button::Rt if count > 0 => {
                        let step = self.jump(button, COLUMNS * GRID_ROWS);
                        let Some(View::Grid(grid)) = self.views.last_mut() else { return Ask::Nothing };
                        grid.go(if button == Button::Lt { grid.at.saturating_sub(step) } else { grid.at + step })
                    }
                    _ => false,
                };
                if moved { Ask::Moved } else { Ask::Nothing }
            }
            View::Game(_) => self.press_game(button),
            View::Shot { product, at } => {
                let product = *product;
                let now = *at;
                let count = self.shots(product).max(1);
                let next = match button {
                    Button::Left => (now + count - 2) % count + 1,
                    Button::Right => now % count + 1,
                    Button::A => return self.back(),
                    _ => return Ask::Nothing,
                };
                if let Some(View::Shot { at, .. }) = self.views.last_mut() {
                    *at = next;
                }
                Ask::Moved
            }
            View::List(_) => {
                let count = self.shown.len();
                match button {
                    Button::Up | Button::Down if count > 0 => {
                        self.at = if button == Button::Up { (self.at + count - 1) % count } else { (self.at + 1) % count };
                        self.scroll_list();
                        Ask::Moved
                    }
                    Button::Lt | Button::Rt if count > 0 => {
                        let step = self.jump(button, ROWS);
                        self.at = if button == Button::Lt { self.at.saturating_sub(step) } else { (self.at + step).min(count - 1) };
                        self.scroll_list();
                        Ask::Moved
                    }
                    Button::A => self.shown.get(self.at).map_or(Ask::Nothing, |&at| Ask::Download(at)),
                    Button::X => Ask::NextDrive,
                    _ => Ask::Nothing,
                }
            }
        }
    }

    /// Takes the grid on top off, to be worked on and put back.
    fn take_grid(&mut self) -> Grid {
        match self.views.pop() {
            Some(View::Grid(grid)) => grid,
            _ => unreachable!("a grid is on top"),
        }
    }

    fn press_game(&mut self, button: Button) -> Ask {
        let Some(View::Game(game)) = self.views.last() else { return Ask::Nothing };
        let (product, area, at) = (game.product, game.area, game.at);
        let similar = game.similar.len();
        let acts = self.acts(product);
        let shots = self.shots(product) as usize;
        let under_buttons = || if shots > 0 { Area::Shots } else { Area::Similar };
        let to = match (area, button) {
            (Area::Buttons, Button::A) => {
                return match acts.get(at) {
                    Some(Act::Play(id)) => Ask::Play(*id),
                    Some(Act::Get) => Ask::Download(self.shop.products[product as usize].lead as usize),
                    Some(Act::Addons(_)) => {
                        self.open_list(Lines::Addons(product));
                        Ask::Moved
                    }
                    None => Ask::Nothing,
                };
            }
            (Area::Buttons, Button::Left) => (area, at.saturating_sub(1)),
            (Area::Buttons, Button::Right) => (area, (at + 1).min(acts.len().saturating_sub(1))),
            (Area::Buttons, Button::Down) if shots > 0 || similar > 0 => (under_buttons(), 0),
            (Area::Shots, Button::A) => {
                self.views.push(View::Shot { product, at: at as u8 + 1 });
                return Ask::Moved;
            }
            (Area::Shots, Button::Left) => (area, at.saturating_sub(1)),
            (Area::Shots, Button::Right) => (area, (at + 1).min(shots - 1)),
            (Area::Shots, Button::Up) => (Area::Buttons, 0),
            (Area::Shots, Button::Down) if similar > 0 => (Area::Similar, 0),
            (Area::Similar, Button::A) => {
                let Some(&next) = game.similar.get(at) else { return Ask::Nothing };
                self.open_game(next);
                return Ask::Moved;
            }
            (Area::Similar, Button::Left) => (area, at.saturating_sub(1)),
            (Area::Similar, Button::Right) => (area, (at + 1).min(similar.saturating_sub(1))),
            (Area::Similar, Button::Up) if shots > 0 => (Area::Shots, 0),
            (Area::Similar, Button::Up) => (Area::Buttons, 0),
            _ => return Ask::Nothing,
        };
        if to == (area, at) {
            return Ask::Nothing;
        }
        if let Some(View::Game(game)) = self.views.last_mut() {
            (game.area, game.at) = to;
            game.scroll.target = if game.area == Area::Similar { 1.0 } else { 0.0 };
        }
        Ask::Moved
    }

    /// Where in the store the cursor is, for telling one place from another.
    pub fn whereabouts(&self) -> usize {
        let at = match self.views.last() {
            Some(View::Front(front)) => front.row * 1000 + front.cols.get(front.row).copied().unwrap_or(0),
            Some(View::Grid(grid)) if grid.on_chips => 500_000 + grid.chip,
            Some(View::Grid(grid)) => grid.at,
            Some(View::Game(game)) => game.area as usize * 100 + game.at,
            Some(View::Shot { at, .. }) => usize::from(*at),
            Some(View::List(_)) => self.at,
            None => 0,
        };
        // Going into something sounds as going into anything.
        at + 1_000_000 * (self.page.at() + 10 * self.views.len())
    }

    /// Notes the title ids of the games on the console, and the day, which the
    /// front page goes by.
    pub fn stock_up(&mut self, mine: HashSet<u32>, day: u32) {
        if mine != self.mine || day != self.day {
            (self.mine, self.day) = (mine, day);
            self.refresh();
        }
    }
}
