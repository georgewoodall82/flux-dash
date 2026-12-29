//! Games still being downloaded, as the library shows them: listed like the
//! rest from the moment they are asked for, with how far they have got.
//!
//! What is under way and in line is the store's to know. This makes one entry
//! of the discs of a game, and the words that every theme says of it.

use crate::archive::{Kind, Title};
use crate::library::{Category, Game};
use crate::platform::Volume;
use crate::store::{Phase, Standing, Store};
use crate::theme::{clock, size_text};

/// Where a game's download is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// In line, behind this many others.
    Waiting(usize),
    /// In line until someone signs in to the Archive.
    SignIn,
    Starting,
    Downloading,
    /// It has all come, and is being put in its place.
    Installing,
    /// It failed, and is kept to be tried again.
    Stopped,
}

/// How the download of a game goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Coming {
    pub stage: Stage,
    /// How much of all its discs has come, from 0 to 1.
    pub fraction: f32,
    /// How much of what is under way has been unpacked or converted: at the
    /// most `fraction`.
    pub beside: f32,
    /// How far putting it in its place has got.
    pub installed: f32,
    /// Bytes had and in all, and how many come a second.
    pub done: u64,
    pub total: u64,
    pub speed: f32,
    /// The disc being got, or next to be, of a game on several.
    pub disc: Option<u8>,
    /// Why it stopped.
    pub why: Option<String>,
    /// The files it takes, by their names in the store.
    pub files: Vec<String>,
}

impl Coming {
    /// "Downloading", or what else is happening to it.
    pub fn verb(&self) -> &'static str {
        match self.stage {
            Stage::Waiting(_) => "Waiting",
            Stage::SignIn => "Sign in to download",
            Stage::Starting => "Starting",
            Stage::Downloading => "Downloading",
            Stage::Installing => "Installing",
            Stage::Stopped => "Stopped",
        }
    }

    /// Whether it is under way now.
    pub fn moving(&self) -> bool {
        matches!(self.stage, Stage::Starting | Stage::Downloading | Stage::Installing)
    }

    /// How far its bar is: along the download, then along the installing.
    pub fn bar(&self) -> f32 {
        if self.stage == Stage::Installing { self.installed } else { self.fraction }
    }

    /// How much of its cover shows as it will be.
    pub fn shown(&self) -> f32 {
        if self.stage == Stage::Installing { 1.0 } else { self.fraction }
    }

    pub fn percent(&self) -> String {
        format!("{}%", (self.bar() * 100.0) as u32)
    }

    /// The whole of it in a word or two: "Downloading 45%", "Waiting".
    pub fn short(&self) -> String {
        match self.stage {
            Stage::Downloading | Stage::Installing => format!("{} {}", self.verb(), self.percent()),
            Stage::Stopped if self.fraction > 0.0 => format!("{} at {}", self.verb(), self.percent()),
            _ => self.verb().to_string(),
        }
    }

    /// Seconds left, if it has gone long enough to tell.
    pub fn left(&self) -> Option<u32> {
        (self.stage == Stage::Downloading && self.speed > 1024.0).then(|| (self.total.saturating_sub(self.done) as f32 / self.speed) as u32)
    }

    /// What more there is to say, the most wanted first.
    pub fn parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        match self.stage {
            Stage::Downloading => {
                if self.speed > 1.0 {
                    parts.push(format!("{}/s", size_text(self.speed as u64)));
                }
                if let Some(left) = self.left() {
                    parts.push(format!("{} left", clock(left)));
                }
            }
            Stage::Waiting(0) => parts.push("Next to download".to_string()),
            Stage::Waiting(1) => parts.push("After 1 other".to_string()),
            Stage::Waiting(ahead) => parts.push(format!("After {ahead} others")),
            Stage::Stopped => parts.extend(self.why.clone()),
            Stage::SignIn | Stage::Starting | Stage::Installing => {}
        }
        if let Some(disc) = self.disc {
            parts.push(format!("Disc {disc}"));
        }
        if self.stage != Stage::Installing && self.total > 0 {
            parts.push(if self.done > 0 { format!("{} of {}", size_text(self.done), size_text(self.total)) } else { size_text(self.total) });
        }
        parts
    }

    /// [`parts`](Self::parts) in one line.
    pub fn line(&self) -> String {
        self.parts().join("  ·  ")
    }
}

/// A game the store is getting.
pub struct Entry {
    /// What tells it from all others: its name and drive, or its file.
    pub what: String,
    pub name: String,
    pub category: Category,
    pub title_id: Option<u32>,
    /// The name of its drive.
    pub volume: String,
    /// All of it is for discs that add to a game, which is not to be listed
    /// for them alone.
    pub adds: bool,
    pub coming: Coming,
}

impl Entry {
    pub fn game(self) -> Game {
        Game::awaited(&self.what, self.name, self.category, self.title_id, self.volume, self.coming)
    }
}

/// Where a title would be in the library, or `None` if it is not a game.
pub fn category(title: &Title) -> Option<Category> {
    match title.kind {
        Kind::Arcade | Kind::Indie => Some(Category::Arcade),
        Kind::Disc | Kind::Image | Kind::Other => Some(Category::Xbox360),
        Kind::Homebrew => Some(Category::Homebrew),
        Kind::App if title.brew.is_some() => Some(Category::Homebrew),
        Kind::Emulator => Some(Category::Emulators),
        Kind::App | Kind::AddOn | Kind::Update | Kind::Dashboard | Kind::Live | Kind::Extra => None,
    }
}

/// The games the store is getting for the drives in `volumes`: what is under
/// way, what waits, then what stopped.
pub fn entries(store: &Store, volumes: &[Volume]) -> Vec<Entry> {
    let mut found: Vec<Entry> = Vec::new();
    let mut ahead = 0;
    for wanted in store.downloads() {
        let title = wanted.title;
        let before = ahead;
        ahead += usize::from(wanted.standing != Standing::Held);
        let Some(category) = category(title) else { continue };
        // One already here is being brought up to date.
        if title.brew.as_ref().is_some_and(|package| store.brew_installed.iter().any(|old| old.key == package.key)) {
            continue;
        }
        let Some(volume) = volumes.iter().find(|volume| volume.root == wanted.root) else { continue };
        let install = wanted.install;
        let (what, name) = match install {
            Some(install) => (format!("{}|{}", volume.name, install.name), install.name.clone()),
            None => (format!("{}|{}", volume.name, title.file), title.plain_name()),
        };
        let active = store.active.as_ref().filter(|_| wanted.standing == Standing::Active);
        let stage = match (wanted.standing, active.map(|active| active.phase)) {
            (Standing::Held, _) => Stage::Stopped,
            (_, Some(Phase::Starting)) => Stage::Starting,
            (_, Some(Phase::Downloading)) => Stage::Downloading,
            (_, Some(Phase::Unpacking | Phase::Converting | Phase::Extracting)) => Stage::Installing,
            (_, None) if store.account.is_none() && title.brew.is_none() => Stage::SignIn,
            (_, None) => Stage::Waiting(before),
        };
        // What came before it was all put to use has come whole.
        let had = active.map_or(0.0, |active| if stage == Stage::Installing { 1.0 } else { active.fraction() });
        // A list may not say how big a thing is.
        let total = if title.size > 0 { title.size } else { active.map_or(0, |active| active.total) };
        let coming = Coming {
            stage,
            fraction: had,
            beside: active.and_then(|active| active.beside_fraction()).unwrap_or(had),
            installed: active.filter(|_| stage == Stage::Installing).map_or(0.0, |active| active.fraction()),
            done: (total as f64 * f64::from(had)) as u64,
            total,
            speed: active.map_or(0.0, |active| active.speed),
            disc: install.and_then(|install| install.disk),
            why: store.why(&title.file).map(str::to_string),
            files: vec![title.file.to_string()],
        };
        let adds = install.is_some_and(|install| install.adds);
        let Some(entry) = found.iter_mut().find(|entry| entry.what == what) else {
            found.push(Entry { what, name, category, title_id: title.game, volume: volume.name.clone(), adds, coming });
            continue;
        };
        // Another disc of it: what is said is of the one under way, or first.
        entry.adds &= adds;
        entry.title_id = entry.title_id.or(title.game);
        let all = &mut entry.coming;
        all.done += coming.done;
        all.total += coming.total;
        all.files.extend(coming.files);
        let (whole, first) = (all.total.max(1) as f32, (all.total - coming.total) as f32);
        all.beside = (all.beside * first + coming.beside * coming.total as f32) / whole;
        all.fraction = (all.fraction * first + coming.fraction * coming.total as f32) / whole;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn title(name: &str, kind: Kind, size: u64, game: Option<u32>) -> Title {
        Title { file: format!("{name}.zip").into(), name: name.to_string().into(), kind, item: "a".into(), size, game, brew: None }
    }

    fn drive() -> Vec<Volume> {
        vec![Volume { name: "Hard drive".into(), root: PathBuf::from("hdd"), total: 0, free: 0 }]
    }

    fn signed_in() -> Store {
        let mut store = Store::new(None, Vec::new());
        store.account = Some(crate::archive::Account { email: String::new(), name: "someone".into(), credentials: crate::http::Credentials { domain: String::new(), cookie: String::new() } });
        store
    }

    #[test]
    fn says_how_each_download_goes() {
        let (mut store, hdd) = (signed_in(), Path::new("hdd"));
        store.pretend(title("Portal 2", Kind::Disc, 1000 << 20, Some(7)), hdd, Phase::Downloading, 0.25, (10 << 20) as f32);
        // An add-on has its place in line, but none in the library.
        store.pretend_waiting(title("Maps", Kind::AddOn, 10, None), hdd, None);
        store.pretend_waiting(title("Limbo", Kind::Arcade, 10 << 20, None), hdd, None);
        store.pretend_waiting(title("Braid", Kind::Arcade, 10 << 20, None), hdd, Some("The drive is full"));
        // Nor has one for a drive that is not plugged in.
        store.pretend_waiting(title("Doom", Kind::Arcade, 10, None), Path::new("usb"), None);
        let found = entries(&store, &drive());
        let said: Vec<_> = found.iter().map(|entry| (entry.name.as_str(), entry.category, entry.coming.stage)).collect();
        assert_eq!(said, [("Portal 2", Category::Xbox360, Stage::Downloading), ("Limbo", Category::Arcade, Stage::Waiting(2)), ("Braid", Category::Arcade, Stage::Stopped)]);
        let first = &found[0].coming;
        assert_eq!((first.short().as_str(), first.left()), ("Downloading 25%", Some(75)));
        assert!(first.line().contains("1:15 left"), "{}", first.line());
        assert_eq!(found[1].coming.line(), "After 2 others  ·  10.0 MB");
        assert_eq!(found[2].coming.line(), "The drive is full  ·  10.0 MB");
        let game = entries(&store, &drive()).remove(0).game();
        assert!(game.is_awaited());
        assert_eq!(game.title_id, Some(7));
        // Once all is here its bar starts again, but its cover stays whole.
        store.pretend(title("Portal 2", Kind::Disc, 1000 << 20, Some(7)), hdd, Phase::Converting, 0.5, 0.0);
        let coming = entries(&store, &drive()).remove(0).coming;
        assert_eq!((coming.short().as_str(), coming.shown(), coming.left()), ("Installing 50%", 1.0, None));
        // No one is signed in after a while: that is what it waits for.
        store.active = None;
        store.account = None;
        assert_eq!(entries(&store, &drive())[0].coming.stage, Stage::SignIn);
    }

    #[test]
    fn the_discs_of_a_game_are_one() {
        let (mut store, hdd) = (signed_in(), Path::new("hdd"));
        let install = |disk| Some(crate::archive::Install { name: "Epic".into(), disk: Some(disk), ..Default::default() });
        store.pretend(title("Epic (Disc 1)", Kind::Disc, 300, None), hdd, Phase::Downloading, 1.0, 0.0);
        store.active.as_mut().unwrap().install = install(1);
        store.pretend_waiting(title("Epic (Disc 2)", Kind::Disc, 100, Some(9)), hdd, None);
        store.pretend_install(install(2));
        let found = entries(&store, &drive());
        assert_eq!(found.len(), 1);
        let coming = &found[0].coming;
        assert_eq!((found[0].name.as_str(), found[0].title_id, coming.total, coming.disc), ("Epic", Some(9), 400, Some(1)));
        assert!((coming.fraction - 0.75).abs() < 0.001, "{}", coming.fraction);
        assert_eq!(coming.files, ["Epic (Disc 1).zip", "Epic (Disc 2).zip"]);
    }
}
