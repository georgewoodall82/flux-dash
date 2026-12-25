//! Finds games and programs on the drives.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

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
}

impl Game {
    /// What names the game in the settings file.
    pub fn key(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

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

fn read_start(path: &Path, limit: usize) -> Option<Vec<u8>> {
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

pub struct Scanner {
    /// Pictures in the dashboard's `Covers` folder.
    covers: Vec<(String, PathBuf, bool)>,
    games: Vec<Game>,
}

impl Scanner {
    pub fn new(home: &Path) -> Self {
        let covers = list(&home.join("Covers")).unwrap_or_default();
        Self { covers, games: Vec::new() }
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

    fn folder(&mut self, volume: &Volume, name: &str, dir: &Path, category: Option<Category>, depth: u32) {
        if self.games.len() >= GAME_LIMIT {
            return;
        }
        let Ok(entries) = list(dir) else {
            return;
        };
        let executable = find(&entries, "default.xex")
            .map(|e| (e.1.clone(), LaunchKind::Xex))
            .or_else(|| find(&entries, "default.xbe").map(|e| (e.1.clone(), LaunchKind::Xbe)));
        let Some((path, kind)) = executable else {
            if depth > 0 {
                for (child, path, is_dir) in &entries {
                    if *is_dir {
                        self.folder(volume, child, path, category, depth - 1);
                    }
                }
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
        let cover = ["cover.jpg", "cover.png", "folder.jpg", "folder.png"]
            .iter()
            .find_map(|file| find(&entries, file))
            .map(|e| e.1.clone())
            .or_else(|| self.shared_cover(&name, title_id));
        self.games.push(Game { name, path, kind, category, title_id, cover, thumbnail: None, volume: volume.name.clone() });
    }

    fn package(&mut self, volume: &Volume, path: &Path, category: Option<Category>) {
        if self.games.len() >= GAME_LIMIT {
            return;
        }
        let Some(header) = read_start(path, formats::PACKAGE_BYTES).as_deref().and_then(formats::package_header) else {
            return;
        };
        let found = match header.content_type {
            content_type::GAMES_ON_DEMAND => Category::Xbox360,
            content_type::ARCADE | content_type::INDIE => Category::Arcade,
            content_type::XBOX_ORIGINAL => Category::Originals,
            _ => return,
        };
        let file = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = if header.title.is_empty() { file } else { header.title };
        let title_id = Some(header.title_id);
        let cover = self.shared_cover(&name, title_id);
        self.games.push(Game {
            name,
            path: path.to_path_buf(),
            kind: LaunchKind::Package,
            category: category.unwrap_or(found),
            title_id,
            cover,
            thumbnail: header.thumbnail,
            volume: volume.name.clone(),
        });
    }

    /// `Content\0000000000000000\<title id>\<content type>\<package>`.
    fn content(&mut self, volume: &Volume) {
        let root = volume.root.join("Content").join("0000000000000000");
        for (_, title, is_dir) in list(&root).unwrap_or_default() {
            if !is_dir {
                continue;
            }
            for (kind, folder, is_dir) in list(&title).unwrap_or_default() {
                let wanted = u32::from_str_radix(&kind, 16).is_ok_and(|kind| {
                    matches!(
                        kind,
                        content_type::GAMES_ON_DEMAND | content_type::ARCADE | content_type::INDIE | content_type::XBOX_ORIGINAL
                    )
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

    pub fn volume(&mut self, volume: &Volume, extra: &[String]) {
        let Ok(top) = list(&volume.root) else {
            return;
        };
        let extra = extra.iter().map(|folder| (folder.as_str(), None));
        for (folder, category) in FOLDERS.iter().copied().chain(extra) {
            let mut dir = volume.root.clone();
            let parts: Vec<&str> = folder.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
            // Skip the folders that are not there without touching the drive.
            let Some(&first) = parts.first() else { continue };
            if find(&top, first).is_none() {
                continue;
            }
            dir.extend(&parts);
            for (name, path, is_dir) in list(&dir).unwrap_or_default() {
                if is_dir {
                    self.folder(volume, &name, &path, category, DEPTH);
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
        self.games.sort_by_cached_key(|g| (g.name.to_lowercase(), g.path.clone()));
        self.games.dedup_by(|a, b| a.path == b.path);
        self.games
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
    fn sorts_games_into_their_categories() {
        let root = std::env::temp_dir().join(format!("flux-library-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        write(&root, "Games/Alpha/default.xex", &xex(1));
        write(&root, "Games/Old/default.xbe", &xbe("Beta Original", 2));
        write(&root, "Games/Alpha/cover.jpg", b"jpg");
        write(&root, "Homebrew/Tools/Gamma/Default.xex", &xex(0));
        write(&root, "Content/0000000000000000/00000009/000D0000/ABCDEF", &package("Delta", content_type::ARCADE, 9));
        write(&root, "Content/0000000000000000/00000009/00000002/DLC", &package("Extra", 2, 9));
        write(&root, "Emulators/readme.txt", b"nothing here");

        let volume = Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 };
        let mut scanner = Scanner::new(&root);
        scanner.volume(&volume, &["Games".into()]);
        let games = scanner.finish();
        let found: Vec<_> = games.iter().map(|g| (g.name.as_str(), g.category)).collect();
        assert_eq!(
            found,
            [
                ("Alpha", Category::Xbox360),
                ("Beta Original", Category::Originals),
                ("Delta", Category::Arcade),
                ("Gamma", Category::Homebrew),
            ]
        );
        assert!(games[0].cover.is_some());
        fs::remove_dir_all(root).unwrap();
    }
}
