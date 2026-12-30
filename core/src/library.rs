//! Finds games and programs on the drives.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::coming::Coming;
use crate::drive;
use crate::formats::{self, content_type};
use crate::platform::{LaunchKind, Volume};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Xbox360,
    Arcade,
    Originals,
    Homebrew,
    Emulators,
}

impl Category {
    pub const ALL: [Self; 5] = [Self::Xbox360, Self::Arcade, Self::Originals, Self::Homebrew, Self::Emulators];

    pub fn name(self) -> &'static str {
        match self {
            Self::Xbox360 => "Xbox 360 Games",
            Self::Arcade => "Arcade",
            Self::Originals => "Xbox Originals",
            Self::Homebrew => "Homebrew",
            Self::Emulators => "Emulators",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Game {
    pub name: String,
    pub path: PathBuf,
    pub kind: LaunchKind,
    pub category: Category,
    pub title_id: Option<u32>,
    /// A picture file to use as the cover.
    pub cover: Option<PathBuf>,
    /// The picture inside a package.
    pub thumbnail: Option<Vec<u8>>,
    pub volume: String,
    /// Of a game on several discs, each installed by itself: all of those
    /// here, in order, the first of them being `path`. Empty for any other.
    pub discs: Vec<Disc>,
    /// How its download goes, for one still coming or of which more is.
    pub coming: Option<Coming>,
}

/// One of the discs of a game that came on several.
#[derive(Clone, Debug, PartialEq)]
pub struct Disc {
    pub number: u8,
    pub path: PathBuf,
    /// What is on it, where that was said: "Multiplayer".
    pub label: String,
}

impl Disc {
    /// "Disc 2  ·  Multiplayer".
    pub fn name(&self) -> String {
        if self.label.is_empty() { format!("Disc {}", self.number) } else { format!("Disc {}  ·  {}", self.number, self.label) }
    }
}

/// The number of a disc's folder, named as DashLaunch looks for them.
fn disc_folder(name: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    lower.strip_prefix("disk").or_else(|| lower.strip_prefix("disc"))?.trim_start().parse().ok().filter(|&n| n > 0)
}

/// A package's title without the disc it names at its end, and what it says is
/// on that disc.
fn without_disc(title: &str) -> (&str, &str) {
    let said = title.strip_suffix(')').and_then(|rest| rest.rsplit_once(" (")).and_then(|(name, tag)| {
        let tag = tag.strip_prefix("Disc ").or_else(|| tag.strip_prefix("Disk "))?;
        let (number, label) = tag.split_once(", ").unwrap_or((tag, ""));
        number.parse::<u8>().ok()?;
        Some((name, label))
    });
    said.unwrap_or((title, ""))
}

/// Where a game that is only on the disc in the drive says it is.
pub const DISC_VOLUME: &str = "Disc drive";

/// What the path of a game not here yet starts with. No drive's does.
const AWAITED: &str = "download:";

impl Game {
    /// One that is only a download so far. `what` tells it from all others.
    pub fn awaited(what: &str, name: String, category: Category, title_id: Option<u32>, volume: String, coming: Coming) -> Game {
        Game { name, path: PathBuf::from(format!("{AWAITED}{what}")), kind: LaunchKind::Package, category, title_id, cover: None, thumbnail: None, volume, discs: Vec::new(), coming: Some(coming) }
    }

    /// Whether there is nothing of it to play yet.
    pub fn is_awaited(&self) -> bool {
        self.path.to_str().is_some_and(|path| path.starts_with(AWAITED))
    }

    /// "4 discs", of a game played from several.
    pub fn disc_count(&self) -> Option<String> {
        (self.discs.len() > 1).then(|| format!("{} discs", self.discs.len()))
    }

    /// What names the game in the settings file.
    pub fn key(&self) -> String {
        // Every disc's program has the same path.
        if self.volume == DISC_VOLUME {
            return format!("disc:{:08X}", self.title_id.unwrap_or(0));
        }
        self.path.to_string_lossy().into_owned()
    }
}

/// How far below a folder the user chose games are looked for: enough to
/// reach the packages from a `Content` folder.
const SEARCH_DEPTH: u32 = 5;

/// Default folders, relative to each drive, and the category of what is in
/// them. `None` sorts by what each game is.
const FOLDERS: &[(&str, Option<Category>)] = &[
    ("Games", None),
    ("Xbox360", None),
    ("Arcade", Some(Category::Arcade)),
    ("XBLA", Some(Category::Arcade)),
    ("Originals", Some(Category::Originals)),
    ("Xbox1", Some(Category::Originals)),
    ("Homebrew", Some(Category::Homebrew)),
    ("Apps", Some(Category::Homebrew)),
    ("Applications", Some(Category::Homebrew)),
    ("Emulators", Some(Category::Emulators)),
    ("Emu", Some(Category::Emulators)),
];

/// How far below a scanned folder an executable is looked for.
const DEPTH: u32 = 2;
/// Stops a scan of a damaged or enormous drive.
const GAME_LIMIT: usize = 4000;

pub(crate) fn read_start(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(limit as u64).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// The entries of `dir` as (name, path, is a folder), sorted by name.
pub fn list(dir: &Path) -> std::io::Result<Vec<(String, PathBuf, bool)>> {
    let mut entries: Vec<_> = fs::read_dir(dir)?
        .filter_map(Result::ok)
        .map(|entry| {
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            (entry.file_name().to_string_lossy().into_owned(), entry.path(), is_dir)
        })
        .collect();
    entries.sort_by_cached_key(|(name, _, _)| name.to_lowercase());
    Ok(entries)
}

/// The entry of `entries` called `name`, ignoring case as FATX does.
fn find<'a>(entries: &'a [(String, PathBuf, bool)], name: &str) -> Option<&'a (String, PathBuf, bool)> {
    entries.iter().find(|(n, _, _)| n.eq_ignore_ascii_case(name))
}

fn is_picture(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".png") || lower.ends_with(".jpg") || lower.ends_with(".jpeg")
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn is_package(path: &Path) -> bool {
    read_start(path, 4).is_some_and(|magic| matches!(&magic[..], b"CON " | b"LIVE" | b"PIRS"))
}

/// What deleting `game` would remove, or `None` where it cannot be told apart
/// from things that are not the game: a drive, a folder that holds games, a
/// folder chosen for searching, or the dashboard's own.
pub fn removable(game: &Game, volumes: &[Volume], chosen: &[String], home: &Path) -> Option<Vec<PathBuf>> {
    if game.volume == DISC_VOLUME {
        return None;
    }
    let inside = |path: &Path| volumes.iter().any(|v| path != v.root && path.starts_with(&v.root));
    if game.kind == LaunchKind::Package {
        let discs = game.discs.iter().map(|disc| &disc.path);
        let mut removed = Vec::new();
        for path in std::iter::once(&game.path).chain(discs.filter(|&path| *path != game.path)) {
            let name = path.file_name()?.to_string_lossy();
            inside(path).then_some(())?;
            removed.extend([path.clone(), path.with_file_name(format!("{name}.data"))]);
        }
        return Some(removed);
    }
    let mut folder = game.path.parent()?;
    // A disc's folder is one of several in the game's.
    if game.kind == LaunchKind::Xex && folder.file_name().is_some_and(|name| disc_folder(&name.to_string_lossy()).is_some()) {
        folder = folder.parent()?;
    }
    let top = folder.parent().is_some_and(|above| volumes.iter().any(|v| v.root == above));
    let usual = folder.file_name().is_some_and(|name| FOLDERS.iter().any(|(f, _)| name.eq_ignore_ascii_case(f)) || name.eq_ignore_ascii_case("Content"));
    let kept = (top && usual) || chosen.iter().any(|c| Path::new(c).starts_with(folder)) || home.starts_with(folder);
    (inside(folder) && !kept).then(|| vec![folder.to_path_buf()])
}

/// The list of what discs added to the content of `game`'s title, which goes
/// when the game does: `None` while another copy of the title is on the drive.
pub fn disc_content(game: &Game, games: &[Game], volumes: &[Volume]) -> Option<PathBuf> {
    let title = game.title_id.filter(|&id| id != 0 && game.volume != DISC_VOLUME)?;
    if games.iter().any(|other| other.volume == game.volume && other.title_id == game.title_id && other.path != game.path) {
        return None;
    }
    let volume = volumes.iter().find(|v| v.name == game.volume)?;
    Some(volume.root.join("Content").join("0000000000000000").join(format!("{title:08X}")).join(crate::iso::ADDED))
}

/// The files a list of them names, which are beside it or below, and the list.
pub fn listed(list: &Path) -> Vec<PathBuf> {
    let Some(folder) = list.parent() else { return Vec::new() };
    let Ok(text) = fs::read_to_string(list) else { return Vec::new() };
    let below = |line: &str| {
        let parts: Vec<&str> = line.split('/').collect();
        parts.iter().all(|part| !part.is_empty() && *part != ".." && *part != "." && !part.contains(['\\', ':'])).then(|| parts.iter().fold(folder.to_path_buf(), |at, part| at.join(part)))
    };
    text.lines().filter_map(below).chain([list.to_path_buf()]).collect()
}

/// Where covers picked by hand are kept, under `Covers`.
pub const CHOSEN: &str = "Chosen";

/// The name a game's picked cover is saved under: its title id and which copy
/// of the title this is, as two games may share an id.
pub fn chosen_stem(game: &Game) -> String {
    let hash = game.key().bytes().fold(0x811c_9dc5_u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    format!("{:08X}-{hash:08x}", game.title_id.unwrap_or(0))
}

/// The cover `game` would be given by a scan now.
pub fn cover_of(home: &Path, game: &Game) -> Option<PathBuf> {
    let scanner = Scanner::new(home);
    let own = || {
        let folder = game.path.parent().filter(|_| game.kind != LaunchKind::Package && game.volume != DISC_VOLUME)?;
        // Beside the discs' folders, or in the first of them.
        let above = folder.parent().filter(|_| !game.discs.is_empty());
        above.and_then(|above| own_cover(&list(above).ok()?)).or_else(|| own_cover(&list(folder).ok()?))
    };
    scanner.chosen_cover(game).or_else(own).or_else(|| scanner.shared_cover(&game.name, game.title_id))
}

/// The program of a homebrew folder called `name` with no `default.xex`: its
/// only one, or else the one named as the folder is.
fn program_of(name: &str, entries: &[(String, PathBuf, bool)]) -> Option<PathBuf> {
    let plain = |text: &str| text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let mut programs = entries.iter().filter(|(file, _, is_dir)| !is_dir && file.to_ascii_lowercase().ends_with(".xex"));
    let first = programs.next()?;
    let Some(second) = programs.next() else { return Some(first.1.clone()) };
    let wanted = plain(name);
    [first, second].into_iter().chain(programs).find(|(file, ..)| plain(stem(file)) == wanted).map(|entry| entry.1.clone())
}

/// A cover in a game's own folder, which holds `entries`.
fn own_cover(entries: &[(String, PathBuf, bool)]) -> Option<PathBuf> {
    ["cover.jpg", "cover.png", "folder.jpg", "folder.png"].iter().find_map(|file| find(entries, file)).map(|e| e.1.clone())
}

pub struct Scanner {
    /// Pictures in the dashboard's `Covers` folder.
    covers: Vec<(String, PathBuf, bool)>,
    /// Those picked by hand.
    chosen: Vec<(String, PathBuf, bool)>,
    games: Vec<Game>,
}

impl Scanner {
    pub fn new(home: &Path) -> Self {
        let folder = home.join("Covers");
        let mut covers = list(&folder).unwrap_or_default();
        // And those downloaded but not written yet.
        covers.extend(drive::waiting_in(&folder).into_iter().filter_map(|path| Some((path.file_name()?.to_str()?.to_string(), path, false))));
        let chosen = list(&home.join("Covers").join(CHOSEN)).unwrap_or_default();
        Self { covers, chosen, games: Vec::new() }
    }

    /// The picture picked for `game`, if one was.
    fn chosen_cover(&self, game: &Game) -> Option<PathBuf> {
        let wanted = chosen_stem(game);
        self.chosen.iter().find(|(file, _, is_dir)| !is_dir && is_picture(file) && stem(file).eq_ignore_ascii_case(&wanted)).map(|(_, path, _)| path.clone())
    }

    fn add(&mut self, mut game: Game) {
        if let Some(path) = self.chosen_cover(&game) {
            game.cover = Some(path);
        }
        self.games.push(game);
    }

    /// A picture in `Covers` named after the title id or the game.
    fn shared_cover(&self, name: &str, title_id: Option<u32>) -> Option<PathBuf> {
        let id = title_id.filter(|&id| id != 0).map(|id| format!("{id:08X}"));
        self.covers
            .iter()
            .filter(|(file, _, is_dir)| !is_dir && is_picture(file))
            .find(|(file, _, _)| {
                let stem = stem(file);
                stem.eq_ignore_ascii_case(name) || id.as_deref().is_some_and(|id| stem.eq_ignore_ascii_case(id))
            })
            .map(|(_, path, _)| path.clone())
    }

    /// Takes `dir` as a game if it holds an executable, and looks below it if
    /// not. With `packages`, files that are packages are games too.
    fn folder(&mut self, volume: &Volume, name: &str, dir: &Path, category: Option<Category>, depth: u32, packages: bool) {
        if self.games.len() >= GAME_LIMIT {
            return;
        }
        let Ok(entries) = list(dir) else {
            return;
        };
        if find(&entries, "default.xex").is_none() && self.disc_folders(volume, name, &entries, category) {
            return;
        }
        let executable = find(&entries, "default.xex")
            .map(|e| (e.1.clone(), LaunchKind::Xex))
            .or_else(|| find(&entries, "default.xbe").map(|e| (e.1.clone(), LaunchKind::Xbe)));
        let Some((path, kind)) = executable else {
            let before = self.games.len();
            for (child, path, is_dir) in &entries {
                if *is_dir {
                    // `<package>.data` holds a package's contents, never a game,
                    // and a `Trainers` folder holds programs that are not.
                    if depth > 0 && !child.to_ascii_lowercase().ends_with(".data") && !child.eq_ignore_ascii_case("trainers") {
                        self.folder(volume, child, path, category, depth - 1, packages);
                    }
                } else if packages && !child.contains('.') && is_package(path) {
                    self.package(volume, path, category);
                }
            }
            // Homebrew is not always called `default.xex`.
            if self.games.len() == before
                && let Some(category) = category.filter(|c| matches!(c, Category::Homebrew | Category::Emulators))
                && let Some(path) = program_of(name, &entries)
            {
                let header = read_start(&path, formats::HEADER_BYTES).unwrap_or_default();
                let cover = own_cover(&entries).or_else(|| self.shared_cover(name, None));
                self.add(Game { name: name.to_string(), path, kind: LaunchKind::Xex, category, title_id: formats::xex_title_id(&header), cover, thumbnail: None, volume: volume.name.clone(), discs: Vec::new(), coming: None });
            }
            return;
        };

        let header = read_start(&path, formats::HEADER_BYTES).unwrap_or_default();
        let (title_id, title, category) = match kind {
            LaunchKind::Xbe => {
                let header = formats::xbe_header(&header);
                let title = header.as_ref().map(|h| h.title.clone()).filter(|t| !t.is_empty());
                (header.map(|h| h.title_id), title, category.unwrap_or(Category::Originals))
            }
            _ => (formats::xex_title_id(&header), None, category.unwrap_or(Category::Xbox360)),
        };
        let name = title.unwrap_or_else(|| name.to_string());
        let cover = own_cover(&entries).or_else(|| self.shared_cover(&name, title_id));
        self.add(Game { name, path, kind, category, title_id, cover, thumbnail: None, volume: volume.name.clone(), discs: Vec::new(), coming: None });
    }

    /// Takes a folder of `disk1`, `disk2` and so on as one game, and says
    /// whether it was one.
    fn disc_folders(&mut self, volume: &Volume, name: &str, entries: &[(String, PathBuf, bool)], category: Option<Category>) -> bool {
        let mut discs: Vec<Disc> = entries
            .iter()
            .filter(|(_, _, is_dir)| *is_dir)
            .filter_map(|(child, path, _)| {
                let number = disc_folder(child)?;
                let program = find(&list(path).ok()?, "default.xex")?.1.clone();
                Some(Disc { number, path: program, label: String::new() })
            })
            .collect();
        discs.sort_by_key(|disc| disc.number);
        let Some(first) = discs.first().map(|disc| disc.path.clone()) else { return false };
        let header = read_start(&first, formats::HEADER_BYTES).unwrap_or_default();
        let title_id = formats::xex_title_id(&header);
        let cover = own_cover(entries).or_else(|| first.parent().and_then(|folder| own_cover(&list(folder).ok()?))).or_else(|| self.shared_cover(name, title_id));
        if discs.len() < 2 {
            discs.clear();
        }
        self.add(Game { name: name.to_string(), path: first, kind: LaunchKind::Xex, category: category.unwrap_or(Category::Xbox360), title_id, cover, thumbnail: None, volume: volume.name.clone(), discs, coming: None });
        true
    }

    fn package(&mut self, volume: &Volume, path: &Path, category: Option<Category>) {
        if self.games.len() >= GAME_LIMIT {
            return;
        }
        let Some(header) = read_start(path, formats::PACKAGE_BYTES).as_deref().and_then(formats::package_header) else {
            return;
        };
        let indie = header.content_type == content_type::MARKETPLACE && header.title_id == formats::INDIE_TITLE;
        let found = match header.content_type {
            content_type::GAMES_ON_DEMAND | content_type::INSTALLED_GAME => Category::Xbox360,
            content_type::ARCADE | content_type::INDIE => Category::Arcade,
            content_type::XBOX_ORIGINAL => Category::Originals,
            content_type::MARKETPLACE if indie => Category::Arcade,
            _ => return,
        };
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = if header.title.is_empty() { file } else { header.title };
        // Indie games all share one title id in their headers, which would give
        // them all one cover and one set of details. Each has its own inside.
        let title_id = if indie {
            std::fs::File::open(path).ok().and_then(|mut package| formats::indie_title_id(&mut package))
        } else {
            Some(header.title_id)
        };
        let cover = self.shared_cover(&name, title_id);
        // A game of several discs says so: they are put together at the end.
        let discs = match header.disc {
            number if number > 0 && header.discs > 1 && matches!(header.content_type, content_type::GAMES_ON_DEMAND | content_type::INSTALLED_GAME) => {
                vec![Disc { number, path: path.to_path_buf(), label: without_disc(&name).1.to_string() }]
            }
            _ => Vec::new(),
        };
        self.add(Game {
            discs,
            name,
            path: path.to_path_buf(),
            kind: LaunchKind::Package,
            category: category.unwrap_or(found),
            title_id,
            cover,
            thumbnail: header.thumbnail,
            volume: volume.name.clone(),
            coming: None,
        });
    }

    /// `Content\0000000000000000\<title id>\<content type>\<package>`.
    fn content(&mut self, volume: &Volume) {
        let root = volume.root.join("Content").join("0000000000000000");
        for (title_name, title, is_dir) in list(&root).unwrap_or_default() {
            let indie = u32::from_str_radix(&title_name, 16).is_ok_and(|id| id == formats::INDIE_TITLE);
            if !is_dir {
                continue;
            }
            for (kind, folder, is_dir) in list(&title).unwrap_or_default() {
                let wanted = u32::from_str_radix(&kind, 16).is_ok_and(|kind| {
                    matches!(
                        kind,
                        content_type::GAMES_ON_DEMAND
                            | content_type::INSTALLED_GAME
                            | content_type::ARCADE
                            | content_type::INDIE
                            | content_type::XBOX_ORIGINAL
                    ) || (indie && kind == content_type::MARKETPLACE)
                });
                if !is_dir || !wanted {
                    continue;
                }
                for (_, package, is_dir) in list(&folder).unwrap_or_default() {
                    if !is_dir {
                        self.package(volume, &package, None);
                    }
                }
            }
        }
    }

    /// Searches a drive: the folders of `chosen` that are on it, then the
    /// usual ones.
    pub fn volume(&mut self, volume: &Volume, chosen: &[String]) {
        let Ok(top) = list(&volume.root) else {
            return;
        };
        // Chosen folders go first: what they say of a game is what is kept.
        for dir in chosen.iter().map(Path::new).filter(|dir| dir.starts_with(&volume.root)) {
            let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // One named like a usual folder is sorted the same way.
            let category = FOLDERS.iter().find(|(f, _)| f.eq_ignore_ascii_case(&name)).and_then(|f| f.1);
            self.folder(volume, &name, dir, category, SEARCH_DEPTH, true);
        }
        for &(folder, category) in FOLDERS {
            // Skip the folders that are not there without touching the drive.
            if find(&top, folder).is_none() {
                continue;
            }
            for (name, path, is_dir) in list(&volume.root.join(folder)).unwrap_or_default() {
                if is_dir {
                    self.folder(volume, &name, &path, category, DEPTH, false);
                } else {
                    // Loose packages placed in a games folder.
                    self.package(volume, &path, category);
                }
            }
        }
        if find(&top, "Content").is_some() {
            self.content(volume);
        }
    }

    /// The games found, sorted by name, each once.
    pub fn finish(mut self) -> Vec<Game> {
        // The console's drives do not tell capitals apart.
        self.games.sort_by_cached_key(|g| (g.name.to_lowercase(), g.key().to_lowercase()));
        self.games.dedup_by(|a, b| a.key().eq_ignore_ascii_case(&b.key()));
        join_discs(&mut self.games);
        self.games.sort_by_cached_key(|g| (g.name.to_lowercase(), g.key().to_lowercase()));
        self.games
    }
}

/// What there is where a download was put.
pub struct Found {
    pub games: Vec<Game>,
    /// The file or folder looked in: any other game from it has gone.
    pub from: PathBuf,
}

/// Looks at what a download left at `path`, on `volume`, as a scan of the
/// whole drive would.
pub fn look_at(home: &Path, volume: &Volume, path: &Path) -> Found {
    let mut scanner = Scanner::new(home);
    let inside = path.strip_prefix(&volume.root).unwrap_or(path);
    let top = inside.components().next().map(|part| part.as_os_str().to_string_lossy().into_owned()).unwrap_or_default();
    let category = FOLDERS.iter().find(|(folder, _)| folder.eq_ignore_ascii_case(&top)).and_then(|(_, category)| *category);
    let mut from = path.to_path_buf();
    if path.is_dir() || path.extension().is_some_and(|kind| kind.eq_ignore_ascii_case("xex") || kind.eq_ignore_ascii_case("xbe")) {
        if !path.is_dir() {
            from.pop();
            // One disc of several, in folders side by side.
            if from.file_name().is_some_and(|name| disc_folder(&name.to_string_lossy()).is_some()) {
                from.pop();
            }
        }
        let name = from.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // A whole drive is no game.
        if from != volume.root {
            scanner.folder(volume, &name, &from, category, DEPTH, false);
        }
    } else {
        // The other discs of the game are beside it.
        let discs = path.parent().filter(|folder| {
            let kind = folder.file_name().and_then(|name| u32::from_str_radix(name.to_str()?, 16).ok());
            matches!(kind, Some(content_type::GAMES_ON_DEMAND | content_type::INSTALLED_GAME))
        });
        match discs {
            Some(folder) => {
                from = folder.to_path_buf();
                for (_, package, is_dir) in list(folder).unwrap_or_default() {
                    if !is_dir {
                        scanner.package(volume, &package, None);
                    }
                }
            }
            None => scanner.package(volume, path, category),
        }
    }
    Found { games: scanner.finish(), from }
}

/// Puts what was `found` among `games`, in place of what was there before.
pub fn merge(games: &mut Vec<Game>, found: Found) {
    games.retain(|game| !game.path.starts_with(&found.from) && !found.games.iter().any(|new| new.key().eq_ignore_ascii_case(&game.key())));
    games.extend(found.games);
    games.sort_by_cached_key(|g| (g.name.to_lowercase(), g.key().to_lowercase()));
}

/// Makes one game of the packages that are discs of the same one. Only those
/// on the same drive: a game cannot be handed a disc from another.
fn join_discs(games: &mut Vec<Game>) {
    let mut at = 0;
    while at < games.len() {
        if games[at].kind == LaunchKind::Package && !games[at].discs.is_empty() {
            let mut other = at + 1;
            while other < games.len() {
                let (first, next) = (&games[at], &games[other]);
                let same = next.kind == LaunchKind::Package
                    && next.volume == first.volume
                    && next.title_id == first.title_id
                    && next.discs.len() == 1
                    && first.discs.iter().all(|disc| disc.number != next.discs[0].number);
                if !same {
                    other += 1;
                    continue;
                }
                let mut next = games.remove(other);
                let game = &mut games[at];
                game.discs.append(&mut next.discs);
                game.discs.sort_by_key(|disc| disc.number);
                // The first disc's cover and picture stand for them all.
                if game.discs[0].path == next.path {
                    game.cover = next.cover.or(game.cover.take());
                    game.thumbnail = next.thumbnail.or(game.thumbnail.take());
                }
            }
            let game = &mut games[at];
            if game.discs.len() > 1 {
                game.path = game.discs[0].path.clone();
                game.name = without_disc(&game.name).0.to_string();
            } else {
                // Only one of them is here, which its name may say.
                game.discs.clear();
            }
        }
        at += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::formats::tests::{package, xbe, xex};

    fn write(root: &Path, path: &str, bytes: &[u8]) {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_picked_cover_is_for_one_copy_of_a_title() {
        let root = std::env::temp_dir().join(format!("flux-picked-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "Games/First/default.xex", &xex(7));
        write(&root, "Games/First/cover.jpg", b"own");
        write(&root, "Games/Second/default.xex", &xex(7));
        write(&root, "Covers/00000007.jpg", b"shared");
        let volume = Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 };
        let scan = || {
            let mut scanner = Scanner::new(&root);
            scanner.volume(&volume, &[]);
            scanner.finish()
        };
        let games = scan();
        let first = games[0].cover.clone();
        assert_eq!(first, Some(root.join("Games/First/cover.jpg")));
        // Picked over the one in its own folder, and the other copy keeps its.
        let picked = root.join("Covers").join(CHOSEN).join(format!("{}.jpg", chosen_stem(&games[0])));
        write(&root, picked.strip_prefix(&root).unwrap().to_str().unwrap(), b"picked");
        let after = scan();
        assert_eq!(after[0].cover, Some(picked.clone()));
        assert_eq!(after[1].cover, Some(root.join("Covers/00000007.jpg")));
        assert_eq!(cover_of(&root, &after[0]), Some(picked.clone()));
        fs::remove_file(&picked).unwrap();
        assert_eq!(cover_of(&root, &after[0]), first);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sorts_games_into_their_categories() {
        let root = std::env::temp_dir().join(format!("flux-library-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "Games/Alpha/default.xex", &xex(1));
        write(&root, "Games/Old/default.xbe", &xbe("Beta Original", 2));
        write(&root, "Games/Alpha/cover.jpg", b"jpg");
        write(&root, "Homebrew/Tools/Gamma/Default.xex", &xex(0));
        write(&root, "Content/0000000000000000/00000009/000D0000/ABCDEF", &package("Delta", content_type::ARCADE, 9));
        write(&root, "Content/0000000000000000/00000009/00000002/DLC", &package("Extra", 2, 9));
        write(&root, "Content/0000000000000000/584E07D2/00000002/601E4C", &crate::formats::tests::indie("Zed Indie", 0x5855_0ea6));
        write(&root, "Content/0000000000000000/0000000A/00004000/FEDCBA", &package("Epsilon", content_type::INSTALLED_GAME, 10));
        write(&root, "Emulators/readme.txt", b"nothing here");

        let volume = Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 };
        let mut scanner = Scanner::new(&root);
        // A usual folder that is also a chosen one lists its games once.
        scanner.volume(&volume, &[root.join("Games").to_string_lossy().into_owned()]);
        let games = scanner.finish();
        let found: Vec<_> = games.iter().map(|g| (g.name.as_str(), g.category)).collect();
        assert_eq!(
            found,
            [
                ("Alpha", Category::Xbox360),
                ("Beta Original", Category::Originals),
                ("Delta", Category::Arcade),
                ("Epsilon", Category::Xbox360),
                ("Gamma", Category::Homebrew),
                ("Zed Indie", Category::Arcade),
            ]
        );
        assert_eq!(games[5].title_id, Some(0x5855_0ea6));
        assert!(games[0].cover.is_some());
        fs::remove_dir_all(root).unwrap();
    }

    /// A package that is disc `number` of `discs`.
    fn disc_package(title: &str, title_id: u32, number: u8, discs: u8) -> Vec<u8> {
        let mut bytes = package(title, content_type::GAMES_ON_DEMAND, title_id);
        bytes[0x366..0x368].copy_from_slice(&[number, discs]);
        bytes
    }

    #[test]
    fn the_discs_of_a_game_are_one_game() {
        let root = std::env::temp_dir().join(format!("flux-discs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let god = "Content/0000000000000000/00000007/00007000";
        write(&root, &format!("{god}/AA"), &disc_package("Odyssey (Disc 2)", 7, 2, 4));
        write(&root, &format!("{god}/BB"), &disc_package("Odyssey (Disc 1)", 7, 1, 4));
        write(&root, &format!("{god}/CC"), &disc_package("Odyssey (Disc 3, Multiplayer)", 7, 3, 4));
        // Another release of the second disc stays a game of its own.
        write(&root, &format!("{god}/DD"), &disc_package("Odyssey (Disc 2)", 7, 2, 4));
        // One disc alone keeps its name.
        write(&root, "Content/0000000000000000/00000008/00007000/EE", &disc_package("Lonely (Disc 2)", 8, 2, 2));
        write(&root, "Games/Saga/disk1/default.xex", &xex(9));
        write(&root, "Games/Saga/disk2/default.xex", &xex(9));
        write(&root, "Games/Saga/cover.jpg", b"jpg");

        let volume = Volume { name: "Hard drive".into(), root: root.clone(), total: 0, free: 0 };
        let mut scanner = Scanner::new(&root);
        scanner.volume(&volume, &[]);
        let games = scanner.finish();
        let found: Vec<_> = games.iter().map(|g| (g.name.as_str(), g.discs.iter().map(Disc::name).collect::<Vec<_>>())).collect();
        assert_eq!(
            found,
            [
                ("Lonely (Disc 2)", vec![]),
                ("Odyssey", vec!["Disc 1".to_string(), "Disc 2".to_string(), "Disc 3  ·  Multiplayer".to_string()]),
                ("Odyssey (Disc 2)", vec![]),
                ("Saga", vec!["Disc 1".to_string(), "Disc 2".to_string()]),
            ]
        );
        let odyssey = &games[1];
        assert_eq!(odyssey.path, odyssey.discs[0].path);
        // Deleting a game takes every disc of it, and nothing else.
        let volumes = [volume];
        let removed = removable(odyssey, &volumes, &[], &root.join("Flux")).unwrap();
        assert_eq!(removed.len(), 6);
        assert_eq!(removable(&games[3], &volumes, &[], &root.join("Flux")), Some(vec![root.join("Games/Saga")]));
        assert_eq!(games[3].cover, Some(root.join("Games/Saga/cover.jpg")));
        // And what an install disc of the title added, unless another copy of
        // it is staying.
        assert_eq!(disc_content(odyssey, &games, &volumes), None);
        let list = disc_content(&games[3], &games, &volumes).unwrap();
        assert!(list.ends_with("00000009/flux-disc-content.txt"));
        write(&root, "Content/0000000000000000/00000009/flux-disc-content.txt", b"00000002/EXTRA\n../../../x\n");
        assert_eq!(listed(&list), [root.join("Content/0000000000000000/00000009/00000002/EXTRA"), list.clone()]);
        assert_eq!(cover_of(&root, &games[3]), games[3].cover);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn takes_homebrew_by_another_name_than_default() {
        let root = std::env::temp_dir().join(format!("flux-library-named-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for path in ["Apps/XeXMenu/XeXMenu.xex", "Apps/XeXMenu/readme.txt", "Emulators/RetroArch-360/RetroArch360.xex", "Emulators/RetroArch-360/other.xex", "Homebrew/Two/a.xex", "Homebrew/Two/b.xex", "Games/Loose/thing.xex", "Homebrew/Nested/Inside/run.xex", "Homebrew/flux/flux.xex", "Homebrew/flux/Trainers/4343081C/Trainer.xex"] {
            write(&root, path, b"XEX2");
        }
        let volume = Volume { name: "Hard drive".into(), root: root.clone(), total: 0, free: 0 };
        let mut scanner = Scanner::new(&root);
        scanner.volume(&volume, &[]);
        let names: Vec<_> = scanner.finish().into_iter().map(|g| g.name).collect();
        assert_eq!(names, ["flux", "Inside", "RetroArch-360", "XeXMenu"]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn searches_chosen_folders_for_folders_and_packages() {
        let root = std::env::temp_dir().join(format!("flux-chosen-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "My Stuff/360/Alpha/default.xex", &xex(1));
        let god = "Old Drive/Content/0000000000000000/00000007/00007000/1A2B3C";
        write(&root, god, &package("Beta", content_type::GAMES_ON_DEMAND, 7));
        write(&root, &format!("{god}.data/Data0000"), &package("Never", content_type::GAMES_ON_DEMAND, 7));
        write(&root, "Old Drive/notes.txt", b"nothing here");
        write(&root, "Homebrew Too/Emu/Gamma/default.xex", &xex(0));
        write(&root, "Elsewhere/Delta/default.xex", &xex(2));

        let volume = Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 };
        let chosen = ["My Stuff", "Old Drive/Content", "Homebrew Too/Emu"].map(|f| root.join(f).to_string_lossy().into_owned());
        let mut scanner = Scanner::new(&root);
        scanner.volume(&volume, &chosen);
        let found: Vec<_> = scanner.finish().into_iter().map(|g| (g.name, g.category, g.kind)).collect();
        assert_eq!(
            found,
            [
                ("Alpha".to_string(), Category::Xbox360, LaunchKind::Xex),
                ("Beta".to_string(), Category::Xbox360, LaunchKind::Package),
                ("Gamma".to_string(), Category::Emulators, LaunchKind::Xex),
            ]
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn deleting_takes_a_games_own_folder_and_nothing_that_holds_more() {
        let volumes = [Volume { name: "Drive".into(), root: "/d".into(), total: 0, free: 0 }];
        let chosen = ["/d/Mine".to_string()];
        let game = |path: &str, kind| Game { name: "G".into(), path: path.into(), kind, category: Category::Xbox360, title_id: None, cover: None, thumbnail: None, volume: "Drive".into(), discs: Vec::new(), coming: None };
        let removes = |path: &str| removable(&game(path, LaunchKind::Xex), &volumes, &chosen, Path::new("/d/Apps/flux"));
        assert_eq!(removes("/d/Games/Halo/default.xex"), Some(vec![PathBuf::from("/d/Games/Halo")]));
        assert_eq!(removes("/d/Halo/default.xex"), Some(vec![PathBuf::from("/d/Halo")]));
        for held_back in ["/d/default.xex", "/d/Games/default.xex", "/d/Mine/default.xex", "/d/Apps/flux/default.xex", "/d/Apps/default.xex", "/e/Games/Halo/default.xex"] {
            assert_eq!(removes(held_back), None, "{held_back}");
        }
        let package = game("/d/Content/0/A/00007000/ABCD", LaunchKind::Package);
        assert_eq!(removable(&package, &volumes, &chosen, Path::new("/h")), Some(vec!["/d/Content/0/A/00007000/ABCD".into(), "/d/Content/0/A/00007000/ABCD.data".into()]));
    }

    #[test]
    fn a_download_is_looked_at_alone_and_put_among_the_games() {
        let root = std::env::temp_dir().join(format!("flux-landing-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "Games/Alpha/default.xex", &xex(1));
        write(&root, "Games/Zeta/default.xex", &xex(3));
        let volume = Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 };
        let scan = || {
            let mut scanner = Scanner::new(&root);
            scanner.volume(&volume, &[]);
            scanner.finish()
        };
        let mut games = scan();
        write(&root, "Games/Middle/default.xex", &xex(2));
        let folder = root.join("Games/Middle");
        // However its place is given, it is the one game a scan would find.
        for path in [folder.clone(), folder.join("default.xex")] {
            let found = look_at(&root, &volume, &path);
            assert_eq!((found.games.len(), found.games[0].title_id, &found.from), (1, Some(2), &folder));
            merge(&mut games, found);
            let keys = |games: &[Game]| games.iter().map(Game::key).collect::<Vec<_>>();
            assert_eq!(keys(&games), keys(&scan()));
        }
        // A drive is not taken for a game, nor what is not there.
        assert!(look_at(&root, &volume, &root).games.is_empty());
        assert!(look_at(&root, &volume, &root.join("Games/None")).games.is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
