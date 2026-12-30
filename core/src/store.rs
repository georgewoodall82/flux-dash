//! The Marketplace: the Internet Archive's games and add-ons and ConsoleMods'
//! homebrew as one store (finding a way round it is in [`browse`]), signing in,
//! and the downloads waiting and under way. What needs the console, the settings or other screens
//! is asked of the app by what a button returns.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use crate::archive::{self, Account, Install, Kind, Progress, Space, Title};
use crate::discsets::Sets;
use crate::pick::{self, Pick, Response};
use crate::details;
use crate::drive;
use crate::homebrew::{self, Catalogue, Installed};
use crate::queue::{self, Waiting};
use crate::input::Button;
use crate::platform::Volume;
use crate::shop::Shop;
use crate::shopart::Stock;

mod browse;
pub use browse::*;

/// Titles in view at once.
pub const ROWS: usize = 7;

/// Where the list is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    /// Not asked for yet.
    Idle,
    /// Being read.
    Loading,
    Failed,
    Ready,
}

/// A line of the sign-in form.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Email,
    Password,
}

/// The sign-in form.
pub struct Form {
    pub email: String,
    pub password: String,
    /// The line chosen: email, password, then the button.
    pub at: usize,
    pub error: Option<String>,
    /// The archive is being asked.
    pub busy: bool,
}

/// What is asked before a title is downloaded.
pub struct Offer {
    pub title: Title,
    /// Bytes of an earlier attempt on the drive picked.
    pub have: u64,
    /// The folder a package goes to is on that drive already.
    pub there: bool,
}

impl Offer {
    /// Whether it can only go to a USB drive.
    pub fn usb(&self) -> bool {
        self.title.brew.as_ref().is_some_and(|package| package.usb)
    }
}

/// How a download fits the drive picked, in bytes.
#[derive(Clone, Copy, Debug)]
pub struct Room {
    pub space: Space,
    pub total: u64,
    pub free: u64,
    /// What the downloads ahead of it are still to take.
    pub reserved: u64,
    pub have: u64,
}

impl Room {
    /// What must still be free for it.
    pub fn needed(&self) -> u64 {
        self.space.peak.saturating_sub(self.have)
    }

    /// How much is missing. A drive that does not say its size is taken to
    /// have the room.
    pub fn short(&self) -> u64 {
        if self.total == 0 { 0 } else { self.needed().saturating_sub(self.free.saturating_sub(self.reserved)) }
    }

    /// Whether to start it. What an earlier attempt left is not all counted,
    /// so one that was begun is let carry on.
    pub fn allows(&self) -> bool {
        self.short() == 0 || self.have > 0
    }
}

/// Where a download is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Downloading,
    Unpacking,
    Converting,
    Extracting,
}

/// Whether a download is under way, in line, or kept to be tried again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Active,
    Waiting,
    Held,
}

/// One of the downloads there are to make.
#[derive(Clone, Copy)]
pub struct Wanted<'a> {
    pub title: &'a Title,
    /// The drive's folder it goes to.
    pub root: &'a Path,
    pub install: Option<&'a Install>,
    pub standing: Standing,
}

/// The unpacking or converting of a disc that is still downloading.
#[derive(Clone, Copy)]
pub struct Beside {
    /// Its files are unpacked to where they go; otherwise it is converted.
    pub unpacking: bool,
    /// How far into the download it has got.
    pub done: u64,
    pub total: u64,
}

/// The download under way.
pub struct Active {
    pub title: Title,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub beside: Option<Beside>,
    /// The drive it is going to.
    pub drive: String,
    extract: bool,
    /// The drive's folder.
    root: PathBuf,
    /// What a disc is installed as.
    pub install: Option<Install>,
    /// Bytes a second, over the last few seconds.
    pub speed: f32,
    meter: Meter,
    started: Instant,
    progress: Receiver<Progress>,
    stop: Arc<AtomicBool>,
    /// Keeps a made-up download's channel open.
    _kept: Option<mpsc::Sender<Progress>>,
}

/// Tells how fast a download goes from how far it was at each word of it. Those
/// come unevenly, so it is measured from one to another and not by the clock.
#[derive(Default)]
struct Meter {
    heard: VecDeque<(Instant, u64)>,
    /// When it was last read.
    read: Option<Instant>,
}

impl Meter {
    /// What it is measured over, and how often there is a new reading.
    const SPAN: Duration = Duration::from_secs(5);
    const EVERY: Duration = Duration::from_secs(1);
    /// Without word for this long, nothing is coming.
    const QUIET: Duration = Duration::from_secs(2);

    fn note(&mut self, now: Instant, done: u64) {
        // What a download carried on from was not fetched just now: the first
        // word of it is only where it starts.
        self.heard.push_back((now, done));
        while self.heard.get(1).is_some_and(|(when, _)| now - *when >= Self::SPAN) {
            self.heard.pop_front();
        }
    }

    /// Bytes a second, when there is a new reading.
    fn read(&mut self, now: Instant) -> Option<f32> {
        let (&(first, from), &(last, to)) = (self.heard.front()?, self.heard.back()?);
        let quiet = now - last > Self::QUIET;
        let end = if quiet { now } else { last };
        if end - first < Self::EVERY || self.read.is_some_and(|read| now - read < Self::EVERY) {
            return None;
        }
        self.read = Some(now);
        if now - last >= Self::SPAN {
            // It starts again from here once more comes.
            self.heard = VecDeque::from([(now, to)]);
            return Some(0.0);
        }
        Some(to.saturating_sub(from) as f32 / (end - first).as_secs_f32())
    }
}

impl Active {
    /// What to call it on the screen: a disc by its game and number.
    pub fn name(&self) -> String {
        match &self.install {
            Some(install) => match install.disk {
                Some(disk) => format!("{} · Disc {disk}", install.name),
                None => install.name.clone(),
            },
            None => self.title.name.to_string(),
        }
    }

    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f32 / self.total as f32).min(1.0) }
    }

    /// How much of the download the unpacking or converting beside it has
    /// been through.
    pub fn beside_fraction(&self) -> Option<f32> {
        self.beside.map(|beside| (beside.done as f32 / beside.total.max(1) as f32).min(self.fraction()))
    }

    /// Seconds left of the download, if it has gone long enough to tell.
    pub fn left(&self) -> Option<u32> {
        (self.phase == Phase::Downloading && self.speed > 1024.0).then(|| (self.total.saturating_sub(self.done) as f32 / self.speed) as u32)
    }
}

/// What a button asked the app for.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Nothing,
    /// The list or the form moved: no more is to be done.
    Moved,
    Close,
    /// The title at this place, to be offered.
    Download(usize),
    /// Another of the store's pages.
    Turn(Page),
    /// The trainers of this title are to be shown.
    Trainers(u32),
    /// The game on the console with this title id is to be started.
    Play(u32),
    /// What is offered was accepted.
    Confirm,
    /// Why that cannot be done.
    Refused(&'static str),
    NextDrive,
    /// What is asked about has changed: the drive is to be looked at again.
    Measure,
    Search,
    /// The keyboard, for a line of the form.
    Type(Field),
    SignIn,
    /// The account: to sign in, or out.
    Account,
    StopAll,
}

/// Something that happened that the app is to say or act on.
#[derive(Debug, PartialEq)]
pub enum Event {
    SignedIn(Account),
    /// A download ended after this many seconds: the title, and where it went
    /// or why it did not.
    Done(Title, Result<PathBuf, String>, u64),
    /// The list was read, in this many milliseconds.
    Listed(u128),
    /// The homebrew store was looked at: how much it holds, or why it could
    /// not be, in this many milliseconds.
    Checked(Result<usize, String>, u128),
    /// A download moved on: the screen is to show it.
    Progress,
    /// Something to say of the game just installed.
    Note(String, &'static str),
    /// What a game is about has been fetched.
    About(u32, details::Info),
}

pub struct Store {
    pub page: Page,
    /// The theme has the Marketplace as a tab of its own: that is where its
    /// pages are chosen, and where B on one goes back to.
    pub tabbed: bool,
    /// What is showing: the page's own at the bottom, and what has been
    /// opened from it.
    pub views: Vec<View>,
    /// The games of the Archive's list, as the store shows them.
    pub shop: Shop,
    /// Their pictures.
    pub stock: Stock,
    /// The title ids of the games on the console.
    mine: HashSet<u32>,
    /// Counts days, so that the front page changes with them.
    day: u32,
    /// The title id whose add-ons are to be shown once the list is read.
    wanted_addons: Option<u32>,
    /// The Archive's list.
    pub titles: Vec<Title>,
    /// The homebrew store's, as last fetched.
    pub brew: Vec<Title>,
    /// The homebrew installed from here.
    pub brew_installed: Vec<Installed>,
    /// The lines of the list showing, as places for
    /// [`title_at`](Self::title_at).
    pub shown: Vec<usize>,
    pub query: String,
    pub at: usize,
    pub first: usize,
    /// The trigger last pulled, when, and how many times running.
    jumped: Option<(Button, Instant, usize)>,
    pub listing: Listing,
    pub brew_listing: Listing,
    /// Why the store could not be fetched the last time.
    pub brew_trouble: Option<String>,
    fetched: Option<Receiver<Catalogue>>,
    fetching: Instant,
    pub account: Option<Account>,
    pub form: Option<Form>,
    pub offer: Option<Offer>,
    /// The discs of the Archive's list, put together.
    pub sets: Sets,
    /// What is being asked of a game from discs.
    pub pick: Option<Pick>,
    /// How fast the last download went, in bytes a second.
    pace: f32,
    /// The files installed from here.
    pub installed: Vec<String>,
    /// Downloads that did not finish, to be tried again the next time.
    held: Vec<Waiting>,
    /// Why those that failed did, by their files.
    whys: Vec<(String, String)>,
    /// Where the downloads still to be made are kept, and what was last
    /// written there.
    kept: Option<(PathBuf, String)>,
    pub active: Option<Active>,
    waiting: VecDeque<Waiting>,
    /// What went wrong with the last download, for the screen to say.
    pub trouble: Option<(String, String)>,
    listed: Option<Receiver<(Vec<Title>, Sets, Shop)>>,
    /// Which of those installed are still here, being looked for.
    checked: Option<Receiver<Vec<String>>>,
    asked: Instant,
    signing: Option<Receiver<Result<Account, String>>>,
}

impl Store {
    pub fn new(account: Option<Account>, installed: Vec<String>) -> Self {
        Self {
            page: Page::Home,
            tabbed: false,
            views: vec![View::Front(Front::new(Vec::new()))],
            shop: Shop::default(),
            stock: Stock::default(),
            mine: HashSet::new(),
            day: 0,
            wanted_addons: None,
            titles: Vec::new(),
            brew: Vec::new(),
            brew_installed: Vec::new(),
            shown: Vec::new(),
            brew_listing: Listing::Idle,
            brew_trouble: None,
            fetched: None,
            fetching: Instant::now(),
            query: String::new(),
            at: 0,
            first: 0,
            jumped: None,
            listing: Listing::Idle,
            account,
            form: None,
            offer: None,
            sets: Sets::default(),
            pick: None,
            pace: 0.0,
            installed,
            held: Vec::new(),
            whys: Vec::new(),
            kept: None,
            active: None,
            waiting: VecDeque::new(),
            trouble: None,
            listed: None,
            checked: None,
            asked: Instant::now(),
            signing: None,
        }
    }

    /// The version installed from here of a package, if it is.
    pub fn version_installed(&self, title: &Title) -> Option<&str> {
        let package = title.brew.as_ref()?;
        self.brew_installed.iter().find(|record| record.key == package.key).map(|record| record.version.as_str())
    }

    pub fn has_update(&self, title: &Title) -> bool {
        self.version_installed(title).is_some_and(|version| title.brew.as_ref().is_some_and(|package| package.version != version))
    }

    pub fn is_installed(&self, title: &Title) -> bool {
        if title.brew.is_some() {
            return self.version_installed(title).is_some();
        }
        self.installed.iter().any(|file| *file == title.file)
    }

    /// Of a game from discs: how many releases it has, and the discs of the
    /// one that would be offered.
    pub fn shape(&self, set: usize) -> (usize, usize) {
        let Some(set) = self.sets.get(set) else { return (0, 0) };
        let versions = self.sets.versions(set);
        (versions.len(), versions.first().map_or(0, |version| self.sets.discs(version).iter().filter(|disc| disc.chosen()).count()))
    }

    /// How much of a game from discs is here: the discs installed, of those
    /// the release they are of is made of.
    pub fn had(&self, set: usize) -> Option<(usize, usize)> {
        let found = self.sets.get(set)?;
        self.sets
            .versions(found)
            .iter()
            .filter_map(|version| {
                let wanted = self.sets.discs(version).iter().filter(|disc| disc.chosen());
                let here = wanted.clone().filter(|disc| self.installed_at(disc.title as usize)).count();
                (here > 0).then(|| (here, wanted.count()))
            })
            // The most complete.
            .min_by_key(|&(here, wanted)| wanted - here)
    }

    fn installed_at(&self, at: usize) -> bool {
        self.titles.get(at).is_some_and(|title| self.is_installed(title))
    }

    fn queued_at(&self, at: usize) -> bool {
        self.titles.get(at).is_some_and(|title| self.is_queued(title))
    }

    /// Whether any of a game from discs is on its way.
    pub fn set_queued(&self, set: usize) -> bool {
        let coming = |title: &Title| self.titles.iter().position(|t| t.file == title.file).and_then(|at| self.sets.of(at)).is_some_and(|(of, _)| of == set);
        self.active.as_ref().is_some_and(|active| coming(&active.title)) || self.waiting.iter().any(|w| coming(&w.title))
    }

    /// Asks which release and discs of a game to get, offering first one of
    /// `region`.
    pub fn open_pick(&mut self, set: usize, region: &str) {
        let Some(found) = self.sets.get(set) else { return };
        let versions = self.sets.versions(found).len();
        let version = pick::best(&self.sets, &self.titles, set, region, |at| self.installed_at(at) || self.queued_at(at));
        self.pick = Some(Pick { set, version, items: Vec::new(), at: 0, extract: false, choosing: None, versions });
        self.list_discs(version);
        if let Some(pick) = &mut self.pick {
            pick.to_download();
        }
    }

    /// Lists the discs of the release `version` in what is being asked.
    pub fn list_discs(&mut self, version: usize) {
        let Some(set) = self.pick.as_ref().and_then(|pick| self.sets.get(pick.set)) else { return };
        let Some(of) = self.sets.versions(set).get(version) else { return };
        let items = pick::items(&self.sets, of, |at| self.installed_at(at), |at| self.queued_at(at));
        if let Some(pick) = &mut self.pick {
            // The cursor stays on the line it was on, which may move.
            let line = (!pick.items.is_empty()).then(|| pick.line());
            (pick.version, pick.items) = (version, items);
            let lines = pick.lines();
            pick.at = line.and_then(|line| lines.iter().position(|&l| l == line)).unwrap_or(lines.len() - 1);
        }
    }

    /// Whether the title is under way or waiting.
    pub fn is_queued(&self, title: &Title) -> bool {
        self.active.as_ref().is_some_and(|active| active.title.file == title.file) || self.waiting.iter().any(|w| w.title.file == title.file)
    }

    /// How many are waiting behind the one under way.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// Whether anything is going on that the screen shows moving.
    pub fn busy(&self) -> bool {
        self.active.is_some() || self.checked.is_some() || self.fetched.is_some() || self.listing == Listing::Loading || self.stock.busy() || self.form.as_ref().is_some_and(|form| form.busy)
    }

    /// Called as the screen opens: the list is read the first time, and what
    /// was installed is looked for, since `games`, the game list's names, or
    /// the files may have changed.
    pub fn open(&mut self, home: PathBuf, games: Vec<String>, worker: fn()) {
        self.offer = None;
        self.pick = None;
        self.form = None;
        self.tabbed = false;
        self.checked = archive::installed_later(home, games, worker);
        self.read_list(worker);
        self.turn_to(Page::Home);
    }

    /// Has the Archive's list read, if it has not been.
    pub fn read_list(&mut self, worker: fn()) {
        if matches!(self.listing, Listing::Idle | Listing::Failed) {
            self.listed = archive::catalogue_later(worker);
            self.asked = Instant::now();
            self.listing = if self.listed.is_some() { Listing::Loading } else { Listing::Failed };
        }
    }

    /// Goes to a page. The homebrew store is fetched again each time, so
    /// that what is new and what has been updated shows.
    pub fn enter(&mut self, page: Page, home: PathBuf, places: [fn(); 3]) {
        self.turn_to(page);
        if page == Page::Homebrew {
            self.fetch_homebrew(home, places);
        }
    }

    /// Fetches the homebrew store, unless it is being fetched.
    pub fn fetch_homebrew(&mut self, home: PathBuf, places: [fn(); 3]) {
        if self.fetched.is_none() {
            self.fetched = homebrew::fetch_later(home, places);
            self.fetching = Instant::now();
            self.brew_trouble = None;
            if self.brew.is_empty() {
                self.brew_listing = if self.fetched.is_some() { Listing::Loading } else { Listing::Failed };
            }
        }
    }

    /// Whether the store is being fetched.
    pub fn checking(&self) -> bool {
        self.fetched.is_some()
    }

    /// Opens the sign-in form, with the email used last.
    pub fn show_form(&mut self) {
        let email = self.account.as_ref().map(|a| a.email.clone()).unwrap_or_default();
        self.form = Some(Form { email, password: String::new(), at: 0, error: None, busy: false });
    }

    /// How what is offered fits `volume`.
    pub fn room(&self, volume: &Volume) -> Option<Room> {
        let (space, have) = match (&self.pick, &self.offer) {
            (Some(pick), _) => {
                // One after another: what each leaves behind, and the most
                // that any takes beyond that while it is being installed.
                let mut space = Space { download: 0, installed: 0, peak: 0 };
                let (mut beyond, mut have) = (0, 0);
                for item in pick.chosen() {
                    let one = self.titles.get(item.disc.title as usize)?.space(pick.extract);
                    space.download += one.download;
                    space.installed += one.installed;
                    beyond = beyond.max(one.peak.saturating_sub(one.installed));
                    have += item.have;
                }
                space.peak = space.installed + beyond;
                (space, have)
            }
            (None, Some(offer)) => (offer.title.space(false), offer.have),
            (None, None) => return None,
        };
        let active = self.active.iter().filter(|a| a.drive == volume.name).map(|a| a.title.space(a.extract).installed.saturating_sub(a.done));
        let waiting = self.waiting.iter().filter(|w| w.drive == volume.name).map(|w| w.title.space(w.extract).installed);
        Some(Room { space, total: volume.total, free: volume.free, reserved: active.chain(waiting).sum(), have })
    }

    /// The speed to judge a download's length by, if any has been seen.
    pub fn pace(&self) -> Option<f32> {
        let now = self.active.as_ref().map_or(0.0, |active| active.speed);
        [now, self.pace].into_iter().find(|&speed| speed > 1024.0)
    }

    pub fn set_field(&mut self, field: Field, text: &str) {
        if let Some(form) = &mut self.form {
            match field {
                Field::Email => {
                    form.email = text.trim().to_string();
                    form.at = 1;
                }
                Field::Password => {
                    form.password = text.to_string();
                    form.at = 2;
                }
            }
            form.error = None;
        }
    }

    /// Starts signing in with what the form holds.
    pub fn submit(&mut self, worker: fn()) {
        let Some(form) = &mut self.form else { return };
        if form.busy {
            return;
        }
        if form.email.is_empty() || form.password.is_empty() {
            form.error = Some("Type your email and password first".to_string());
            form.at = if form.email.is_empty() { 0 } else { 1 };
            return;
        }
        match archive::sign_in_later(form.email.clone(), form.password.clone(), worker) {
            Some(answer) => {
                self.signing = Some(answer);
                form.busy = true;
                form.error = None;
            }
            None => form.error = Some("A thread could not be started".to_string()),
        }
    }

    /// Signs out, and forgets what was kept.
    pub fn sign_out(&mut self) {
        self.account = None;
    }

    /// Puts a title on the list of downloads, to go to `root`, a drive.
    pub fn enqueue(&mut self, title: Title, root: PathBuf, drive: String, extract: bool, install: Option<Install>) {
        self.trouble = None;
        self.held.retain(|held| held.title.file != title.file);
        self.whys.retain(|(file, _)| *file != title.file);
        self.waiting.push_back(Waiting { title, root, drive, extract, install });
        self.keep();
    }

    /// Takes up what was left unfinished when the dashboard last closed, and
    /// keeps the list in `home` from now on. Answers with how many there are;
    /// [`resume`](Self::resume) starts them.
    pub fn restore(&mut self, home: &std::path::Path) -> usize {
        let path = home.join(queue::FILE);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        self.waiting.extend(queue::read(&text));
        self.kept = Some((path, text));
        self.waiting.len()
    }

    /// Sets aside, for another time, what is for a drive not among `roots`,
    /// and starts the rest.
    pub fn resume(&mut self, roots: &[PathBuf], places: [fn(); 3]) {
        let (here, away): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.waiting).into_iter().partition(|waiting| roots.contains(&waiting.root));
        self.waiting = here;
        self.held.extend(away);
        self.start_next(places);
    }

    /// Writes down what is still to be made, if that has changed.
    fn keep(&mut self) {
        let Some((path, written)) = &mut self.kept else { return };
        // What is being stopped is not wanted again.
        let active = self.active.as_ref().filter(|active| !active.stop.load(Ordering::Relaxed)).map(|active| Waiting { title: active.title.clone(), root: active.root.clone(), drive: active.drive.clone(), extract: active.extract, install: active.install.clone() });
        let text = queue::write(active.iter().chain(&self.waiting).chain(&self.held));
        if text == *written {
            return;
        }
        written.clone_from(&text);
        let path = path.clone();
        // Away from the drawing: the drive may be busy.
        drive::later(move || {
            if let Err(error) = std::fs::write(&path, text) {
                drive::note(format!("the list of downloads could not be kept: {error}"));
            }
        });
    }

    /// Whether there is anything that stopping would do away with.
    pub fn stoppable(&self) -> bool {
        self.active.is_some() || !self.waiting.is_empty() || !self.held.is_empty()
    }

    /// Puts the discs chosen on the list of downloads, to go to `root`. Answers
    /// with the game's name and how many.
    pub fn enqueue_pick(&mut self, root: &std::path::Path, drive: &str) -> Option<(String, usize)> {
        let pick = self.pick.take()?;
        let name = self.sets.get(pick.set)?.name.to_string();
        let mut count = 0;
        // Should its own name not be known, that of another release may be.
        let set = self.sets.get(pick.set)?;
        let versions = self.sets.versions(set);
        let first = versions.get(pick.version).into_iter().chain(versions);
        let id = first.flat_map(|version| self.sets.discs(version)).find_map(|disc| self.titles.get(disc.title as usize)?.game);
        for item in pick.chosen() {
            let mut title = self.titles.get(item.disc.title as usize)?.clone();
            title.game = title.game.or(id);
            let install = pick::install(&name, &pick.items, item);
            self.enqueue(title, root.to_path_buf(), drive.to_string(), pick.extract, Some(install));
            count += 1;
        }
        Some((name, count))
    }

    /// All there are to make: the one under way, those in line, those held.
    pub fn downloads(&self) -> impl Iterator<Item = Wanted<'_>> {
        let active = self.active.iter().filter(|active| !active.stop.load(Ordering::Relaxed));
        let active = active.map(|active| Wanted { title: &active.title, root: &active.root, install: active.install.as_ref(), standing: Standing::Active });
        let waiting = self.waiting.iter().map(|waiting| waiting.wanted(Standing::Waiting));
        active.chain(waiting).chain(self.held.iter().map(|held| held.wanted(Standing::Held)))
    }

    /// Why the download of `file` failed, if it did.
    pub fn why(&self, file: &str) -> Option<&str> {
        self.whys.iter().find(|(of, _)| of == file).map(|(_, why)| why.as_str())
    }

    /// Stops the downloads of `files`, and deletes what they had got. False if
    /// none was still to come.
    pub fn stop_these(&mut self, files: &[String]) -> bool {
        let wanted = |waiting: &Waiting| files.iter().any(|file| *file == waiting.title.file);
        let (gone, left): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.waiting).into_iter().partition(wanted);
        self.waiting = left;
        let (also, left): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held).into_iter().partition(wanted);
        self.held = left;
        let mut any = !gone.is_empty() || !also.is_empty();
        for Waiting { title, root, .. } in gone.into_iter().chain(also) {
            drive::later(move || title.discard(&root));
        }
        if let Some(active) = self.active.as_ref().filter(|active| files.iter().any(|file| *file == active.title.file)) {
            active.stop.store(true, Ordering::Relaxed);
            any = true;
        }
        self.forgive(files);
        self.keep();
        any
    }

    /// Puts the downloads of `files` first in line, those that failed too.
    pub fn hurry(&mut self, files: &[String]) {
        let wanted = |waiting: &Waiting| files.iter().any(|file| *file == waiting.title.file);
        let (first, left): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut self.waiting).into_iter().partition(wanted);
        let (again, held): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held).into_iter().partition(wanted);
        self.held = held;
        self.waiting = again.into_iter().chain(first).chain(left).collect();
        self.forgive(files);
        self.keep();
    }

    /// Forgets that the downloads of `files` failed.
    fn forgive(&mut self, files: &[String]) {
        self.whys.retain(|(of, _)| !files.contains(of));
        self.trouble = None;
    }

    /// Notes the title id of the game called `name`, one disc of which is here
    /// to say, for those still to come.
    pub fn learn_of(&mut self, name: &str, id: u32) {
        let active = self.active.as_mut().map(|active| (&mut active.title, &active.install));
        let others = self.waiting.iter_mut().chain(&mut self.held).map(|other| (&mut other.title, &other.install));
        for (title, install) in active.into_iter().chain(others) {
            if install.as_ref().is_some_and(|install| install.name == name) {
                title.game = Some(id);
            }
        }
        self.keep();
    }

    /// Notes the title id a download turned out to have, for the other discs
    /// of its game too.
    fn learn(&mut self, id: u32) {
        let Some(active) = &mut self.active else { return };
        // An add-on says which game it is for, which is as well known.
        if active.title.game == Some(id) || matches!(active.title.kind, Kind::AddOn | Kind::Update) {
            return;
        }
        active.title.game = Some(id);
        match active.install.as_ref().map(|install| install.name.clone()) {
            Some(name) => self.learn_of(&name, id),
            None => self.keep(),
        }
    }

    /// Starts the next download if none is under way.
    pub fn start_next(&mut self, places: [fn(); 3]) {
        if self.active.is_some() {
            return;
        }
        while let Some(next) = self.waiting.pop_front() {
            let stop = Arc::new(AtomicBool::new(false));
            let started = match (&next.title.brew, &self.account) {
                (Some(package), _) => homebrew::start(package.clone(), next.root.clone(), places[0], stop.clone()),
                (None, Some(account)) => archive::start(next.title.clone(), next.root.clone(), next.extract, next.install.clone(), account.credentials.clone(), places, stop.clone()),
                // The Archive's wait to be signed in.
                (None, None) => {
                    self.waiting.push_front(next);
                    return;
                }
            };
            match started {
                Some(progress) => {
                    let total = next.title.size;
                    self.active = Some(Active { title: next.title, phase: Phase::Starting, done: 0, total, beside: None, drive: next.drive, extract: next.extract, root: next.root, install: next.install, speed: 0.0, meter: Meter::default(), started: Instant::now(), progress, stop, _kept: None });
                    break;
                }
                None => {
                    self.trouble = Some((next.title.name.to_string(), "A thread could not be started".to_string()));
                    self.held.push(next);
                }
            }
        }
        self.keep();
    }

    /// Shows a download that is not happening, `fraction` of the way, for
    /// pictures of the screen.
    pub fn pretend(&mut self, title: Title, root: &Path, phase: Phase, fraction: f32, speed: f32) {
        let (send, progress) = mpsc::channel();
        let total = title.size;
        self.active = Some(Active { title, phase, done: (total as f32 * fraction) as u64, total, beside: None, drive: "Hard drive".to_string(), extract: false, root: root.to_path_buf(), install: None, speed, meter: Meter::default(), started: Instant::now(), progress, stop: Arc::default(), _kept: Some(send) });
    }

    /// Has the one pretended end, with the game at `path`.
    pub fn pretend_done(&mut self, path: PathBuf) {
        if let Some(send) = self.active.as_ref().and_then(|active| active._kept.as_ref()) {
            let _ = send.send(Progress::Finished(Ok(path)));
        }
    }

    /// The same of one that waits, or that stopped for the reason given.
    pub fn pretend_waiting(&mut self, title: Title, root: &Path, stopped: Option<&str>) {
        let file = title.file.to_string();
        let waiting = Waiting { title, root: root.to_path_buf(), drive: "Hard drive".to_string(), extract: false, install: None };
        match stopped {
            Some(why) => {
                self.whys.push((file, why.to_string()));
                self.held.push(waiting);
            }
            None => self.waiting.push_back(waiting),
        }
    }

    /// Says what the last one pretended to wait is a disc of.
    #[cfg(test)]
    pub(crate) fn pretend_install(&mut self, install: Option<Install>) {
        if let Some(waiting) = self.waiting.back_mut() {
            waiting.install = install;
        }
    }

    /// Stops what is under way and forgets what waits.
    pub fn stop_all(&mut self) {
        // One begun before the dashboard closed has files on its drive too.
        for Waiting { title, root, .. } in self.waiting.drain(..).chain(self.held.drain(..)) {
            drive::later(move || title.discard(&root));
        }
        if let Some(active) = &self.active {
            active.stop.store(true, Ordering::Relaxed);
        }
        self.keep();
    }

    /// Takes in what the threads have said.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some(answer) = &self.listed {
            match answer.try_recv() {
                Ok((list, sets, shop)) => {
                    self.titles = list;
                    self.sets = sets;
                    self.shop = shop;
                    self.listing = Listing::Ready;
                    self.listed = None;
                    self.refresh();
                    if let Some(id) = self.wanted_addons {
                        self.show_addons(id);
                    }
                    events.push(Event::Listed(self.asked.elapsed().as_millis()));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.listed = None;
                    self.listing = Listing::Failed;
                }
            }
        }
        if let Some(answer) = &self.fetched {
            match answer.try_recv() {
                Ok(catalogue) => {
                    self.fetched = None;
                    events.push(self.take_catalogue(catalogue));
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.fetched = None;
                    if self.brew.is_empty() {
                        self.brew_listing = Listing::Failed;
                    }
                }
            }
        }
        if let Some(found) = self.checked.as_ref().and_then(|answer| answer.try_recv().ok()) {
            self.installed = found;
            self.checked = None;
            events.push(Event::Progress);
        }
        let (changed, words) = self.stock.poll();
        events.extend(words.into_iter().map(|(id, info)| Event::About(id, info)));
        if changed {
            events.push(Event::Progress);
        }
        if let Some(answer) = &self.signing {
            let result = match answer.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("Signing in stopped".to_string())),
            };
            if let Some(result) = result {
                self.signing = None;
                match result {
                    Ok(account) => {
                        self.account = Some(account.clone());
                        events.push(Event::SignedIn(account));
                    }
                    Err(why) => {
                        if let Some(form) = &mut self.form {
                            form.busy = false;
                            form.error = Some(why);
                            form.password.clear();
                            form.at = 1;
                        }
                    }
                }
            }
        }
        let (mut finished, mut learnt) = (None, None);
        if let Some(active) = &mut self.active {
            let mut moved = false;
            loop {
                match active.progress.try_recv() {
                    Ok(Progress::Downloading { done, total }) => {
                        active.phase = Phase::Downloading;
                        // A disc is done with before all of its zip has come:
                        // what was left out was not fetched at any speed.
                        if done < total || active.total != total {
                            active.meter.note(Instant::now(), done);
                        }
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Alongside { unpacking, done, total }) => {
                        active.beside = (total > 0).then_some(Beside { unpacking, done, total });
                        moved = true;
                    }
                    Ok(Progress::Unpacking { done, total }) => {
                        active.beside = None;
                        active.phase = Phase::Unpacking;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Converting { done, total }) => {
                        active.beside = None;
                        active.phase = Phase::Converting;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Extracting { done, total }) => {
                        active.beside = None;
                        active.phase = Phase::Extracting;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Title(id)) => {
                        learnt = Some(id);
                        moved = true;
                    }
                    Ok(Progress::Note(note)) => events.push(Event::Note(active.name(), note)),
                    Ok(Progress::Finished(result)) => finished = Some(result),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished.get_or_insert_with(|| Err("The download stopped without saying why".to_string()));
                        break;
                    }
                }
            }
            if active.phase == Phase::Downloading
                && let Some(speed) = active.meter.read(Instant::now())
            {
                active.speed = speed;
                moved = true;
            }
            if moved {
                events.push(Event::Progress);
            }
        }
        if let Some(id) = learnt {
            self.learn(id);
        }
        if let Some(result) = finished
            && let Some(active) = self.active.take()
        {
            if active.speed > 0.0 {
                self.pace = active.speed;
            }
            if let Err(why) = &result
                && why != archive::STOPPED
            {
                self.trouble = Some((active.title.name.to_string(), why.clone()));
                self.whys.retain(|(file, _)| *file != active.title.file);
                self.whys.push((active.title.file.to_string(), why.clone()));
                // The network may be back another time.
                self.held.push(Waiting { title: active.title.clone(), root: active.root, drive: active.drive, extract: active.extract, install: active.install });
            }
            self.keep();
            events.push(Event::Done(active.title, result, active.started.elapsed().as_secs()));
        }
        events
    }

    /// Takes in the store as fetched, keeping the tab and the title chosen
    /// where they were.
    pub fn take_catalogue(&mut self, catalogue: Catalogue) -> Event {
        self.brew_installed = catalogue.installed;
        let checked = match catalogue.titles {
            Ok(titles) => {
                let count = titles.len();
                self.brew = titles;
                self.brew_listing = Listing::Ready;
                Ok(count)
            }
            Err(why) => {
                // What was fetched before is still of use.
                if self.brew.is_empty() {
                    self.brew_listing = Listing::Failed;
                }
                self.brew_trouble = Some(why.clone());
                Err(why)
            }
        };
        self.refresh();
        Event::Checked(checked, self.fetching.elapsed().as_millis())
    }

    /// What a button does on the hub, a page or the form.
    pub fn press(&mut self, button: Button) -> Ask {
        if self.form.is_some() {
            return self.press_form(button);
        }
        if self.pick.is_some() {
            return self.press_pick(button);
        }
        if self.offer.is_some() {
            return self.press_offer(button);
        }
        self.browse(button)
    }

    /// How far a pull of a trigger goes: a screenful, and more the longer it
    /// is held, the lists being thousands long.
    fn jump(&mut self, button: Button, screen: usize) -> usize {
        let run = match self.jumped {
            // Held, it comes again sooner than this.
            Some((last, when, run)) if last == button && when.elapsed().as_secs_f32() < 0.45 => run + 1,
            _ => 0,
        };
        self.jumped = Some((button, Instant::now(), run));
        screen * (1 + run / 8).min(8)
    }

    fn press_pick(&mut self, button: Button) -> Ask {
        let Some(pick) = &mut self.pick else { return Ask::Nothing };
        match pick.press(button) {
            Response::Nothing => Ask::Nothing,
            Response::Moved => Ask::Moved,
            Response::Close => {
                self.pick = None;
                Ask::Moved
            }
            Response::Confirm => Ask::Confirm,
            Response::NextDrive => Ask::NextDrive,
            Response::Version(version) => {
                self.list_discs(version);
                // What is on the drive of the new discs is to be looked for.
                Ask::Measure
            }
            Response::Refused(why) => Ask::Refused(why),
        }
    }

    fn press_offer(&mut self, button: Button) -> Ask {
        if self.offer.is_none() {
            return Ask::Nothing;
        }
        match button {
            Button::A => Ask::Confirm,
            Button::X => Ask::NextDrive,
            Button::B => {
                self.offer = None;
                Ask::Moved
            }
            _ => Ask::Nothing,
        }
    }

    fn press_form(&mut self, button: Button) -> Ask {
        let Some(form) = &mut self.form else { return Ask::Nothing };
        // Nothing is to be done while the archive is being asked.
        if form.busy {
            return Ask::Nothing;
        }
        match button {
            Button::Up => {
                form.at = (form.at + 2) % 3;
                Ask::Moved
            }
            Button::Down => {
                form.at = (form.at + 1) % 3;
                Ask::Moved
            }
            Button::A => match form.at {
                0 => Ask::Type(Field::Email),
                1 => Ask::Type(Field::Password),
                _ => Ask::SignIn,
            },
            Button::Start => Ask::SignIn,
            Button::B => {
                self.form = None;
                Ask::Moved
            }
            _ => Ask::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::Kind;
    use crate::shop;

    fn title(file: &str, name: &str, kind: Kind) -> Title {
        Title { file: file.to_string().into(), name: name.to_string().into(), kind, item: "digital_part1".into(), size: 100, game: None, brew: None }
    }

    fn store() -> Store {
        let mut store = Store::new(None, vec!["b.zip".into()]);
        let mut titles: Vec<_> = (0..25).map(|i| title(&format!("g{i}.zip"), &format!("Game {i}"), if i % 5 == 0 { Kind::AddOn } else { Kind::Arcade })).collect();
        titles.push(title("b.zip", "Blob", Kind::Indie));
        list(&mut store, titles);
        store.turn_to(Page::Arcade);
        store
    }

    /// Gives the store `titles` as its list.
    fn list(store: &mut Store, titles: Vec<Title>) {
        store.titles = titles;
        store.sets = crate::discsets::group(&store.titles);
        store.shop = Shop::new(&store.titles, &store.sets);
        store.listing = Listing::Ready;
    }

    fn grid(store: &Store) -> &Grid {
        match store.view() {
            View::Grid(grid) => grid,
            _ => panic!("not on a grid"),
        }
    }

    /// A list of `count` add-ons no game was found for.
    fn loose(count: usize) -> Store {
        let mut store = store();
        list(&mut store, (0..count).map(|i| title(&format!("a{i}.zip"), &format!("Add-on {i}"), Kind::AddOn)).collect());
        store.turn_to(Page::Addons);
        store.press(Button::A);
        assert!(matches!(store.view(), View::List(Lines::Loose)) && store.shown.len() == count);
        store
    }

    fn page_of(store: &Store) -> &Game {
        match store.view() {
            View::Game(game) => game,
            _ => panic!("not on a game's page"),
        }
    }

    fn package(key: &str, category: &str, version: &str) -> Title {
        let package = homebrew::Package { key: key.into(), category: category.into(), version: version.into(), author: "Me".into(), about: String::new(), parts: vec![("https://x/a.7z".into(), "Apps/A".into())], usb: false };
        Title { file: format!("homebrew:{key}").into(), name: key.to_string().into(), kind: Kind::App, item: "".into(), size: 0, game: None, brew: Some(Arc::new(package)) }
    }

    #[test]
    fn the_bumpers_turn_the_pages_and_b_goes_home() {
        let mut store = store();
        assert_eq!(store.press(Button::Rb), Ask::Turn(Page::Indie));
        assert_eq!(store.press(Button::Lb), Ask::Turn(Page::Games));
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert_eq!(store.page, Page::Home);
        assert_eq!(store.press(Button::Lb), Ask::Turn(Page::Homebrew));
        assert_eq!(store.press(Button::B), Ask::Close);
        // Where the pages are chosen on a tab, B on one goes back to it.
        store.tabbed = true;
        store.turn_to(Page::Games);
        assert_eq!(store.press(Button::B), Ask::Close);
    }

    #[test]
    fn a_grid_is_moved_about_and_its_tiles_opened() {
        let mut store = store();
        assert_eq!(grid(&store).tiles.len(), 20);
        store.press(Button::Down);
        store.press(Button::Right);
        store.press(Button::Down);
        assert_eq!(grid(&store).at, 2 * COLUMNS + 1);
        // No further down than the last row.
        assert_eq!(store.press(Button::Down), Ask::Nothing);
        store.press(Button::Up);
        store.press(Button::Up);
        store.press(Button::Up);
        assert!(grid(&store).on_chips);
        store.press(Button::Down);
        assert_eq!((grid(&store).on_chips, grid(&store).at), (false, 1));
        assert_eq!(store.press(Button::A), Ask::Moved);
        let product = page_of(&store).product;
        let lead = store.shop.products[product as usize].lead as usize;
        assert_eq!(store.press(Button::A), Ask::Download(lead));
        // Back where the cursor was.
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert_eq!(grid(&store).at, 1);
    }

    #[test]
    fn homebrew_has_its_kinds_and_shows_updates() {
        let mut store = store();
        store.turn_to(Page::Homebrew);
        let titles = vec![package("apps/a", "Apps", "2.0"), package("apps/b", "Apps", "1.0"), package("emu/c", "Emulators", "1.0")];
        let installed = vec![Installed { key: "apps/a".into(), version: "1.0".into(), folder: "x".into() }, Installed { key: "apps/b".into(), version: "1.0".into(), folder: "y".into() }];
        store.take_catalogue(Catalogue { titles: Ok(titles.clone()), installed: installed.clone() });
        let names: Vec<_> = grid(&store).chips.iter().map(Chip::name).collect();
        assert_eq!(names, ["All", "Updates (1)", "Apps", "Emulators"]);
        assert_eq!(grid(&store).tiles.len(), 3);
        assert!(store.has_update(&titles[0]) && !store.has_update(&titles[1]) && store.is_installed(&titles[1]));
        store.press(Button::Up);
        store.press(Button::Right);
        store.press(Button::Down);
        assert_eq!(grid(&store).tiles, [Tile::Package(0)]);
        assert_eq!(store.press(Button::A), Ask::Download(store.titles.len()));
        // Fetched again, the choice stays; failing, the old list does.
        store.take_catalogue(Catalogue { titles: Ok(titles.clone()), installed: installed.clone() });
        assert_eq!(grid(&store).tiles, [Tile::Package(0)]);
        store.take_catalogue(Catalogue { titles: Err("no".into()), installed });
        assert_eq!((store.brew.len(), store.brew_trouble.as_deref()), (3, Some("no")));
    }

    #[test]
    fn a_search_finds_games_and_add_ons() {
        let mut store = store();
        store.search("game 2");
        // Every word has to be there, wherever: Games 2, 12 and 21 to 24, and
        // then the add-on called Game 20.
        assert_eq!(grid(&store).tiles.len(), 7);
        assert_eq!(grid(&store).chips.iter().map(Chip::name).collect::<Vec<_>>(), ["All", "Games (6)", "Add-ons (1)"]);
        let Some(&Tile::Addon(added)) = grid(&store).tiles.last() else { panic!("no add-on") };
        assert_eq!(store.titles[added as usize].name, "Game 20");
        // A game opens its page, and nothing is downloaded yet.
        assert_eq!(store.press(Button::A), Ask::Moved);
        assert!(store.offer.is_none());
        let product = page_of(&store).product;
        assert_eq!(store.shop.products[product as usize].kind, Kind::Arcade);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert_eq!(store.query, "game 2");
        // An add-on has no page, and is asked for.
        for _ in 0..6 {
            store.press(Button::Right);
        }
        assert_eq!(store.press(Button::A), Ask::Download(added as usize));
        // The chips keep it to one kind.
        store.press(Button::Up);
        assert!(grid(&store).on_chips);
        store.press(Button::Right);
        store.press(Button::Right);
        assert_eq!(grid(&store).tiles, [Tile::Addon(added)]);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert!(store.query.is_empty() && matches!(store.view(), View::Grid(grid) if grid.of != GridOf::Search));
    }

    #[test]
    fn a_new_search_takes_the_place_of_the_last() {
        let mut store = store();
        store.search("game 2");
        store.press(Button::A);
        store.search("blob");
        // One kind, so there is nothing to narrow.
        assert_eq!((grid(&store).tiles.len(), grid(&store).chips.len()), (1, 0));
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert!(matches!(store.view(), View::Grid(grid) if grid.of != GridOf::Search));
    }

    #[test]
    fn a_list_keeps_the_choice_in_view_and_wraps() {
        let mut store = loose(25);
        for _ in 0..ROWS {
            store.press(Button::Down);
        }
        assert_eq!((store.at, store.first), (ROWS, 1));
        assert_eq!(store.press(Button::Up), Ask::Moved);
        store.at = 0;
        store.first = 0;
        store.press(Button::Up);
        assert_eq!((store.at, store.first), (24, 25 - ROWS));
        store.press(Button::Lt);
        assert_eq!(store.at, 24 - ROWS);
        assert!(store.first <= store.at && store.at < store.first + ROWS);
        store.press(Button::Rt);
        assert_eq!(store.at, 24);
    }

    #[test]
    fn the_speed_is_what_comes_a_second() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut meter = Meter::default();
        // Carried on from 3 GB, at 10 MB a second, told of at uneven times.
        let (mut ms, mut step) = (0, 0);
        let mut readings = Vec::new();
        let mut next = 0;
        while ms < 20_000 {
            if ms >= next {
                meter.note(at(ms), 3_000_000_000 + ms * 10_000);
                step += 1;
                next = ms + [400, 900, 410, 650, 1200][step % 5];
            }
            readings.extend(meter.read(at(ms)));
            ms += 16;
        }
        assert!(readings.len() >= 15, "{}", readings.len());
        assert!(readings.iter().all(|speed| (9.9e6..10.1e6).contains(speed)), "{readings:?}");
        // It falls while nothing comes, to nothing at all.
        let mut fallen = Vec::new();
        while ms < 28_000 {
            fallen.extend(meter.read(at(ms)));
            ms += 16;
        }
        assert!(fallen.windows(2).all(|pair| pair[1] <= pair[0] * 1.02), "{fallen:?}");
        assert_eq!(fallen.last(), Some(&0.0));
        // And says how fast it is again once it goes on.
        for _ in 0..20 {
            ms += 400;
            meter.note(at(ms), 3_200_000_000 + (ms - 28_000) * 5_000);
            readings.extend(meter.read(at(ms)));
        }
        assert!((4.9e6..5.1e6).contains(readings.last().unwrap()), "{:?}", readings.last());
    }

    #[test]
    fn a_held_trigger_gathers_speed() {
        let mut store = loose(600);
        store.press(Button::Rt);
        assert_eq!(store.at, ROWS);
        for _ in 0..8 {
            store.press(Button::Rt);
        }
        // Eight screenfuls one at a time, then two.
        assert_eq!(store.at, ROWS * 10);
        // Turning back starts gently again.
        store.press(Button::Lt);
        assert_eq!(store.at, ROWS * 9);
    }

    #[test]
    fn a_pretended_download_stays_until_stopped() {
        let mut store = store();
        let title = store.titles[1].clone();
        store.pretend(title, Path::new("hdd"), Phase::Downloading, 0.5, 1e6);
        assert!(store.poll().is_empty());
        assert!(store.active.is_some());
        assert!((store.active.as_ref().unwrap().fraction() - 0.5).abs() < 0.01);
    }

    #[test]
    fn asks_for_what_a_button_means() {
        let mut store = loose(3);
        assert!(matches!(store.press(Button::A), Ask::Download(at) if store.title_at(at).unwrap().name == "Add-on 0"));
        assert_eq!(store.press(Button::X), Ask::NextDrive);
        assert_eq!(store.press(Button::Y), Ask::Search);
        assert_eq!(store.press(Button::Start), Ask::Account);
        assert_eq!(store.press(Button::Back), Ask::Nothing);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert!(store.is_installed(&title("b.zip", "Blob", Kind::Indie)));
    }

    #[test]
    fn the_front_page_leads_to_games_and_collections() {
        let mut store = stocked();
        store.turn_to(Page::Home);
        let front = |store: &Store| match store.view() {
            View::Front(front) => (front.row, front.item()),
            _ => panic!("not on the front page"),
        };
        // The large game first.
        assert_eq!(store.press(Button::A), Ask::Moved);
        assert!(matches!(store.view(), View::Game(_)));
        assert_eq!(store.press(Button::B), Ask::Moved);
        // Down to a row of cards, and into one.
        while !matches!(front(&store).1, Some(shop::Item::Series(_))) {
            assert_eq!(store.press(Button::Down), Ask::Moved);
        }
        let row = front(&store).0;
        assert_eq!(store.press(Button::A), Ask::Moved);
        assert_eq!(grid(&store).title, "Halo");
        let first = grid(&store).tile();
        assert_eq!(store.press(Button::X), Ask::Moved);
        assert!(grid(&store).order == shop::Order::Rating && grid(&store).at == 0 && first.is_some());
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert_eq!(front(&store).0, row);
    }

    #[test]
    fn a_game_with_no_id_has_launchbox_s_pictures_and_facts() {
        use crate::shopart::Piece;
        let store = stocked();
        let product = store.shop.products.iter().position(|product| product.id.is_none() && product.name.contains("Undead Nightmare")).expect("in the list") as u32;
        for piece in [Piece::Front, Piece::Back, Piece::Shot(1)] {
            assert!(matches!(store.picture_of(product, piece), Some((_, Piece::Launchbox))), "{piece:?}");
        }
        assert!(store.shots(product) > 0);
        assert!(store.shop.facts(product).is_some_and(|facts| facts.ratings > 0 && facts.genres.starts_with("Action")));
    }

    #[test]
    fn a_game_has_its_page_with_its_add_ons() {
        let mut store = stocked();
        let id = 0x4D53_07E6;
        let product = store.shop.by_id(id).expect("Halo 3");
        store.open_game(product);
        let count = store.addons_of(id);
        assert!(count > 0);
        assert_eq!(store.acts(product), [Act::Get, Act::Addons(count)]);
        // The screenshots are under the buttons, and like games under those.
        store.press(Button::Down);
        assert_eq!(page_of(&store).area, Area::Shots);
        assert_eq!(store.press(Button::A), Ask::Moved);
        store.press(Button::Right);
        assert!(matches!(store.view(), View::Shot { at: 2, .. }));
        store.press(Button::B);
        store.press(Button::Down);
        assert_eq!(page_of(&store).area, Area::Similar);
        assert_eq!(store.press(Button::A), Ask::Moved);
        assert_ne!(page_of(&store).product, product);
        store.press(Button::B);
        store.press(Button::Up);
        store.press(Button::Up);
        assert_eq!((page_of(&store).product, page_of(&store).area), (product, Area::Buttons));
        // Its add-ons, listed from here.
        store.press(Button::Right);
        assert_eq!(store.press(Button::A), Ask::Moved);
        assert_eq!(store.shown.len(), count);
        assert!(matches!(store.press(Button::A), Ask::Download(at) if store.title_at(at).unwrap().kind == Kind::AddOn || store.title_at(at).unwrap().kind == Kind::Update));
        // On the console, it can be played.
        store.press(Button::B);
        store.stock_up(HashSet::from([id]), 1);
        assert_eq!(store.acts(product)[0], Act::Play(id));
        assert_eq!(store.press(Button::Left), Ask::Moved);
        assert_eq!(store.press(Button::A), Ask::Play(id));
    }

    #[test]
    fn the_add_ons_of_a_game_wait_for_the_list() {
        let mut store = Store::new(None, Vec::new());
        store.listing = Listing::Loading;
        store.show_addons(0x4D53_07E6);
        assert_eq!(store.wanted_addons, Some(0x4D53_07E6));
    }

    /// The store with the Archive's real list, on the games page.
    fn stocked() -> Store {
        let mut store = Store::new(None, Vec::new());
        list(&mut store, archive::catalogue());
        store.turn_to(Page::Games);
        store
    }

    /// The games from discs that searching for `name` finds by that name.
    fn found(store: &mut Store, name: &str) -> Vec<usize> {
        store.search(name);
        let lead = |tile: &Tile| match *tile {
            Tile::Game(product) => Some(store.shop.products[product as usize].lead as usize),
            _ => None,
        };
        grid(store).tiles.iter().filter_map(lead).filter(|&at| store.row_name(at) == name).filter_map(|at| store.set_of(at)).collect()
    }

    fn find(store: &mut Store, name: &str) -> usize {
        *found(store, name).first().unwrap_or_else(|| panic!("{name} is not listed"))
    }

    #[test]
    fn a_game_from_discs_is_one_line_and_two_presses() {
        let mut store = stocked();
        // Every release of it under the one tile.
        let sets = found(&mut store, "Grand Theft Auto V");
        assert_eq!(sets.len(), 1);
        let set = sets[0];
        assert_eq!(store.shape(set), (2, 2));
        store.open_pick(set, "");
        let pick = store.pick.as_ref().unwrap();
        assert_eq!(pick.line(), crate::pick::Line::Download);
        assert_eq!(pick.items.len(), 2);
        // The game does not run without its install disc.
        assert!(pick.items.iter().any(|item| item.disc.needed));
        assert_eq!(store.press(Button::A), Ask::Confirm);
        let volume = Volume { name: "Hard drive".into(), root: PathBuf::new(), total: 100 << 30, free: 50 << 30 };
        assert!(store.room(&volume).unwrap().allows());

        assert_eq!(store.enqueue_pick(std::path::Path::new("/nowhere"), "Hard drive"), Some(("Grand Theft Auto V".to_string(), 2)));
        assert_eq!(store.waiting.len(), 2);
        // Neither is played from more than the one disc.
        assert!(store.waiting.iter().all(|w| w.install.as_ref().is_some_and(|i| i.disk.is_none())));
        assert!(store.set_queued(set));
    }

    #[test]
    fn chapters_can_be_left_for_later() {
        let mut store = stocked();
        let set = find(&mut store, "Lost Odyssey");
        store.open_pick(set, "");
        assert_eq!(store.pick.as_ref().unwrap().items.len(), 4);
        // Up from the button: the format, then the last disc.
        store.press(Button::Up);
        store.press(Button::Up);
        assert_eq!(store.press(Button::A), Ask::Moved);
        assert_eq!(store.pick.as_ref().unwrap().chosen().count(), 3);
        store.enqueue_pick(std::path::Path::new("/nowhere"), "Hard drive");
        let disks: Vec<_> = store.waiting.iter().map(|w| w.install.as_ref().unwrap().disk).collect();
        assert_eq!(disks, [Some(1), Some(2), Some(3)]);

        // With the first three here, the fourth alone is offered, of the same
        // release.
        let region = store.sets.versions(store.sets.get(set).unwrap())[0];
        store.installed = store.waiting.drain(..).map(|w| w.title.file.into_owned()).collect();
        store.open_pick(set, "Japan");
        let pick = store.pick.as_ref().unwrap();
        assert_eq!(store.sets.versions(store.sets.get(set).unwrap())[pick.version].title, region.title);
        assert_eq!(pick.chosen().count(), 1);
        assert_eq!(store.had(set), Some((3, 4)));
        assert_eq!(store.press(Button::A), Ask::Confirm);
    }

    #[test]
    fn the_release_is_picked_from_a_list() {
        let mut store = stocked();
        let set = find(&mut store, "Halo 4");
        store.open_pick(set, "Germany");
        let regions = |store: &Store| {
            let version = store.sets.versions(store.sets.get(set).unwrap())[store.pick.as_ref().unwrap().version];
            crate::discsets::read(&store.titles[version.title as usize].file).regions.to_string()
        };
        // The region picked before.
        assert_eq!(regions(&store), "Germany");
        // Up to the release and into its list, then to the first.
        for _ in 0..4 {
            store.press(Button::Up);
        }
        assert_eq!(store.press(Button::A), Ask::Moved);
        while store.pick.as_ref().unwrap().choosing != Some(0) {
            store.press(Button::Up);
        }
        assert_eq!(store.press(Button::A), Ask::Measure);
        assert_eq!(regions(&store), "World");
        // A release without a second disc of its own has the one that serves.
        assert_eq!(store.pick.as_ref().unwrap().items.len(), 2);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert!(store.pick.is_none());
    }

    #[test]
    fn the_list_of_downloads_outlasts_the_dashboard() {
        let home = std::env::temp_dir().join(format!("flux-queue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        let mut store = stocked();
        assert_eq!(store.restore(&home), 0);
        let set = find(&mut store, "Grand Theft Auto V");
        store.open_pick(set, "");
        store.enqueue_pick(&home, "Hard drive");
        let asked: Vec<_> = store.waiting.iter().cloned().collect();
        assert_eq!(asked.len(), 2);

        // Started again, both are there as they were, the list unread.
        drive::settle();
        let mut again = Store::new(None, Vec::new());
        assert_eq!(again.restore(&home), 2);
        assert_eq!(again.waiting.iter().cloned().collect::<Vec<_>>(), asked);
        assert!(again.is_queued(&asked[1].title) && again.stoppable());

        // A drive that is not plugged in keeps what is for it for later.
        again.resume(&[], [|| {}; 3]);
        assert!(again.active.is_none() && again.waiting() == 0 && again.stoppable());
        drive::settle();
        assert_eq!(Store::new(None, Vec::new()).restore(&home), 2);

        // Stopping forgets them for good.
        again.stop_all();
        assert!(!again.stoppable());
        drive::settle();
        assert_eq!(Store::new(None, Vec::new()).restore(&home), 0);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_offer_is_accepted_or_let_go() {
        let mut store = store();
        let mut big = title("d.zip", "A Big One", Kind::Arcade);
        big.size = 6 << 30;
        store.offer = Some(Offer { title: big, have: 0, there: false });
        assert_eq!(store.press(Button::Down), Ask::Nothing);
        assert_eq!(store.press(Button::X), Ask::NextDrive);
        assert_eq!(store.press(Button::A), Ask::Confirm);
        let volume = Volume { name: "Hard drive".into(), root: PathBuf::new(), total: 100 << 30, free: 5 << 30 };
        let room = store.room(&volume).unwrap();
        assert!(room.short() > 0 && !room.allows());
        // What is here already need not be found room for again.
        store.offer.as_mut().unwrap().have = 2 << 30;
        assert_eq!(store.room(&volume).unwrap().short(), 0);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert!(store.offer.is_none() && store.room(&volume).is_none());
    }

    #[test]
    fn the_form_moves_and_asks_for_the_keyboard() {
        let mut store = store();
        store.show_form();
        assert_eq!(store.press(Button::A), Ask::Type(Field::Email));
        store.set_field(Field::Email, " me@x.org ");
        assert_eq!(store.form.as_ref().unwrap().email, "me@x.org");
        assert_eq!(store.press(Button::A), Ask::Type(Field::Password));
        store.set_field(Field::Password, "secret");
        assert_eq!(store.press(Button::A), Ask::SignIn);
        assert_eq!(store.press(Button::Up), Ask::Moved);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert!(store.form.is_none());
        // Nothing typed, nothing sent.
        store.show_form();
        store.submit(|| {});
        assert!(store.form.as_ref().unwrap().error.is_some());
    }

    #[test]
    fn downloads_are_hurried_and_stopped_one_by_one() {
        let mut store = Store::new(None, Vec::new());
        let root = std::env::temp_dir().join(format!("flux-hurry-{}", std::process::id()));
        for name in ["A", "B", "C"] {
            store.pretend_waiting(title(&format!("{name}.zip"), name, Kind::Arcade), &root, None);
        }
        store.pretend_waiting(title("D.zip", "D", Kind::Arcade), &root, Some("The drive is full"));
        let order = |store: &Store| store.downloads().map(|wanted| (wanted.title.name.to_string(), wanted.standing == Standing::Held)).collect::<Vec<_>>();
        assert_eq!(store.why("D.zip"), Some("The drive is full"));
        store.hurry(&["C.zip".into()]);
        store.hurry(&["D.zip".into()]);
        assert_eq!(order(&store), [("D", false), ("C", false), ("A", false), ("B", false)].map(|(name, held)| (name.to_string(), held)));
        assert_eq!(store.why("D.zip"), None);
        assert!(store.stop_these(&["A.zip".into(), "D.zip".into()]));
        assert!(!store.stop_these(&["A.zip".into()]));
        assert_eq!(order(&store).len(), 2);
    }
}
