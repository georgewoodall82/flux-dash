//! The Marketplace: a page each for the Internet Archive's games, its add-ons
//! and ConsoleMods' homebrew, searching them, signing in, and the downloads
//! waiting and under way. What needs the console, the settings or other screens
//! is asked of the app by what a button returns.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use crate::archive::{self, Account, Kind, Progress, Section, Space, Title};
use crate::homebrew::{self, Catalogue, Installed};
use crate::input::Button;
use crate::platform::Volume;

/// Titles in view at once.
pub const ROWS: usize = 7;

/// A page of the Marketplace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// Where one of the others is chosen.
    Hub,
    Games,
    Dlc,
    Homebrew,
}

impl Page {
    /// Those the hub offers.
    pub const CHOICES: [Self; 3] = [Self::Games, Self::Dlc, Self::Homebrew];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hub => "Marketplace",
            Self::Games => "Xbox 360 Games",
            Self::Dlc => "DLC",
            Self::Homebrew => "Homebrew",
        }
    }

    /// The parts of the Archive's list that are this page's.
    fn sections(self) -> &'static [Section] {
        match self {
            Self::Games => &[Section::All, Section::Discs, Section::Arcade, Section::Indie],
            Self::Dlc => &[Section::AddOns, Section::Updates],
            Self::Hub | Self::Homebrew => &[],
        }
    }
}

/// A part of a page's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    Section(Section),
    /// All the homebrew.
    Everything,
    /// The homebrew with a newer version than is installed, and how many.
    Updates(usize),
    /// One of the store's lists.
    Category(String),
}

impl Tab {
    pub fn name(&self) -> String {
        match self {
            Self::Section(section) => section.name().to_string(),
            Self::Everything => "All".to_string(),
            Self::Updates(count) => format!("Updates ({count})"),
            Self::Category(name) => name.clone(),
        }
    }
}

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
    /// A disc image goes to a folder, not a package.
    pub extract: bool,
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

/// The download under way.
pub struct Active {
    pub title: Title,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    /// The drive it is going to.
    pub drive: String,
    extract: bool,
    /// Bytes a second, smoothed.
    pub speed: f32,
    sample: (Instant, u64),
    started: Instant,
    progress: Receiver<Progress>,
    stop: Arc<AtomicBool>,
    /// Keeps a made-up download's channel open.
    _kept: Option<mpsc::Sender<Progress>>,
}

impl Active {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f32 / self.total as f32).min(1.0) }
    }

    /// Seconds left of the download, if it has gone long enough to tell.
    pub fn left(&self) -> Option<u32> {
        (self.phase == Phase::Downloading && self.speed > 1024.0).then(|| (self.total.saturating_sub(self.done) as f32 / self.speed) as u32)
    }
}

/// One that waits its turn.
struct Waiting {
    title: Title,
    root: PathBuf,
    drive: String,
    /// A disc image goes to a folder, not a package.
    extract: bool,
}

/// What a button asked the app for.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Nothing,
    /// The list or the form moved: no more is to be done.
    Moved,
    Close,
    /// The chosen title, to be offered.
    Download(Title),
    /// A page was chosen on the hub.
    Enter(Page),
    /// What is offered was accepted.
    Confirm,
    NextDrive,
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
}

pub struct Store {
    pub page: Page,
    /// The page the hub has chosen, of [`Page::CHOICES`].
    pub hub: usize,
    /// The Archive's list.
    pub titles: Vec<Title>,
    /// The homebrew store's, as last fetched.
    pub brew: Vec<Title>,
    /// The homebrew installed from here.
    pub brew_installed: Vec<Installed>,
    /// Indices into the page's list, of those the tab and the search let
    /// through.
    pub shown: Vec<usize>,
    /// Which of [`tabs`](Self::tabs).
    pub tab: usize,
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
    /// How fast the last download went, in bytes a second.
    pace: f32,
    /// The files installed from here.
    pub installed: Vec<String>,
    pub active: Option<Active>,
    waiting: VecDeque<Waiting>,
    /// What went wrong with the last download, for the screen to say.
    pub trouble: Option<(String, String)>,
    listed: Option<Receiver<Vec<Title>>>,
    /// Which of those installed are still here, being looked for.
    checked: Option<Receiver<Vec<String>>>,
    asked: Instant,
    signing: Option<Receiver<Result<Account, String>>>,
}

impl Store {
    pub fn new(account: Option<Account>, installed: Vec<String>) -> Self {
        Self {
            page: Page::Hub,
            hub: 0,
            titles: Vec::new(),
            brew: Vec::new(),
            brew_installed: Vec::new(),
            shown: Vec::new(),
            tab: 0,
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
            pace: 0.0,
            installed,
            active: None,
            waiting: VecDeque::new(),
            trouble: None,
            listed: None,
            checked: None,
            asked: Instant::now(),
            signing: None,
        }
    }

    /// The list the page shows from.
    pub fn list(&self) -> &[Title] {
        if self.page == Page::Homebrew { &self.brew } else { &self.titles }
    }

    /// Where the page's list is.
    pub fn listed_as(&self) -> &Listing {
        if self.page == Page::Homebrew { &self.brew_listing } else { &self.listing }
    }

    /// The title chosen, if the list holds any.
    pub fn chosen(&self) -> Option<&Title> {
        self.list().get(*self.shown.get(self.at)?)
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

    /// The parts of the page's list.
    pub fn tabs(&self) -> Vec<Tab> {
        if self.page != Page::Homebrew {
            return self.page.sections().iter().map(|&section| Tab::Section(section)).collect();
        }
        let mut tabs = vec![Tab::Everything];
        let updates = self.brew.iter().filter(|title| self.has_update(title)).count();
        if updates > 0 {
            tabs.push(Tab::Updates(updates));
        }
        for package in self.brew.iter().filter_map(|title| title.brew.as_ref()) {
            let tab = Tab::Category(package.category.clone());
            if !tabs.contains(&tab) {
                tabs.push(tab);
            }
        }
        tabs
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
        self.active.is_some() || self.checked.is_some() || self.fetched.is_some() || self.listing == Listing::Loading || self.form.as_ref().is_some_and(|form| form.busy)
    }

    /// Picks the titles to show and keeps the choice in view.
    pub fn refilter(&mut self) {
        let tabs = self.tabs();
        self.tab = self.tab.min(tabs.len().saturating_sub(1));
        let list = self.list();
        let holds = |title: &Title| match tabs.get(self.tab) {
            Some(Tab::Section(section)) => section.holds(title.kind),
            Some(Tab::Everything) => true,
            Some(Tab::Updates(_)) => self.has_update(title),
            Some(Tab::Category(name)) => title.brew.as_ref().is_some_and(|package| package.category == *name),
            None => false,
        };
        self.shown = (0..list.len()).filter(|&i| holds(&list[i]) && list[i].matches(&self.query)).collect();
        self.at = self.at.min(self.shown.len().saturating_sub(1));
        self.scroll();
    }

    fn scroll(&mut self) {
        if self.at < self.first {
            self.first = self.at;
        } else if self.at >= self.first + ROWS {
            self.first = self.at + 1 - ROWS;
        }
        self.first = self.first.min(self.shown.len().saturating_sub(ROWS));
    }

    /// Called as the screen opens: the list is read the first time, and what
    /// was installed is looked for, since `games`, the game list's names, or
    /// the files may have changed.
    pub fn open(&mut self, home: PathBuf, games: Vec<String>, worker: fn()) {
        self.offer = None;
        self.form = None;
        self.page = Page::Hub;
        self.checked = archive::installed_later(home, games, worker);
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
        if page == Page::Homebrew && self.fetched.is_none() {
            self.fetched = homebrew::fetch_later(home, places);
            self.fetching = Instant::now();
            self.brew_trouble = None;
            if self.brew.is_empty() {
                self.brew_listing = if self.fetched.is_some() { Listing::Loading } else { Listing::Failed };
            }
        }
    }

    /// Shows a page as it is.
    pub fn turn_to(&mut self, page: Page) {
        if let Some(at) = Page::CHOICES.iter().position(|&choice| choice == page) {
            self.hub = at;
        }
        self.page = page;
        self.query.clear();
        self.tab = 0;
        self.at = 0;
        self.first = 0;
        self.refilter();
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
        let offer = self.offer.as_ref()?;
        let active = self.active.iter().filter(|a| a.drive == volume.name).map(|a| a.title.space(a.extract).installed.saturating_sub(a.done));
        let waiting = self.waiting.iter().filter(|w| w.drive == volume.name).map(|w| w.title.space(w.extract).installed);
        Some(Room { space: offer.title.space(offer.extract), total: volume.total, free: volume.free, reserved: active.chain(waiting).sum(), have: offer.have })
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
    pub fn enqueue(&mut self, title: Title, root: PathBuf, drive: String, extract: bool) {
        self.trouble = None;
        self.waiting.push_back(Waiting { title, root, drive, extract });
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
                (None, Some(account)) => archive::start(next.title.clone(), next.root.clone(), next.extract, account.credentials.clone(), places, stop.clone()),
                // The Archive's wait to be signed in.
                (None, None) => {
                    self.waiting.push_front(next);
                    return;
                }
            };
            match started {
                Some(progress) => {
                    let total = next.title.size;
                    self.active = Some(Active { title: next.title, phase: Phase::Starting, done: 0, total, drive: next.drive, extract: next.extract, speed: 0.0, sample: (Instant::now(), 0), started: Instant::now(), progress, stop, _kept: None });
                    return;
                }
                None => self.trouble = Some((next.title.name.into_owned(), "A thread could not be started".to_string())),
            }
        }
    }

    /// Shows a download that is not happening, `fraction` of the way, for
    /// pictures of the screen.
    pub fn pretend(&mut self, title: Title, drive: &str, phase: Phase, fraction: f32, speed: f32) {
        let (send, progress) = mpsc::channel();
        let total = title.size;
        let sample = (Instant::now(), 0);
        self.active = Some(Active { title, phase, done: (total as f32 * fraction) as u64, total, drive: drive.to_string(), extract: false, speed, sample, started: Instant::now(), progress, stop: Arc::default(), _kept: Some(send) });
    }

    /// Stops what is under way and forgets what waits.
    pub fn stop_all(&mut self) {
        self.waiting.clear();
        if let Some(active) = &self.active {
            active.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Takes in what the threads have said.
    pub fn poll(&mut self) -> Vec<Event> {
        let mut events = Vec::new();
        if let Some(answer) = &self.listed {
            match answer.try_recv() {
                Ok(list) => {
                    self.titles = list;
                    self.listing = Listing::Ready;
                    self.listed = None;
                    self.refilter();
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
        let mut finished = None;
        if let Some(active) = &mut self.active {
            let mut moved = false;
            loop {
                match active.progress.try_recv() {
                    Ok(Progress::Downloading { done, total }) => {
                        active.phase = Phase::Downloading;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Unpacking { done, total }) => {
                        active.phase = Phase::Unpacking;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Converting { done, total }) => {
                        active.phase = Phase::Converting;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Extracting { done, total }) => {
                        active.phase = Phase::Extracting;
                        (active.done, active.total) = (done, total);
                        moved = true;
                    }
                    Ok(Progress::Finished(result)) => finished = Some(result),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        finished.get_or_insert_with(|| Err("The download stopped without saying why".to_string()));
                        break;
                    }
                }
            }
            let (then, was) = active.sample;
            let seconds = then.elapsed().as_secs_f32();
            if seconds >= 1.0 && active.phase == Phase::Downloading {
                let rate = active.done.saturating_sub(was) as f32 / seconds;
                active.speed = if active.speed == 0.0 { rate } else { active.speed * 0.6 + rate * 0.4 };
                active.sample = (Instant::now(), active.done);
                moved = true;
            }
            if moved {
                events.push(Event::Progress);
            }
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
            }
            events.push(Event::Done(active.title, result, active.started.elapsed().as_secs()));
        }
        events
    }

    /// Takes in the store as fetched, keeping the tab and the title chosen
    /// where they were.
    pub fn take_catalogue(&mut self, catalogue: Catalogue) -> Event {
        let tab = self.tabs().get(self.tab).cloned();
        let chosen = self.chosen().map(|title| title.file.clone());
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
        if self.page == Page::Homebrew {
            let same = |other: &Tab| match (other, &tab) {
                (Tab::Updates(_), Some(Tab::Updates(_))) => true,
                _ => tab.as_ref() == Some(other),
            };
            self.tab = self.tabs().iter().position(same).unwrap_or(0);
            self.refilter();
            if let Some(at) = chosen.and_then(|file| self.shown.iter().position(|&i| self.brew[i].file == file)) {
                self.at = at;
                self.scroll();
            }
        }
        Event::Checked(checked, self.fetching.elapsed().as_millis())
    }

    /// What a button does on the hub, a page or the form.
    pub fn press(&mut self, button: Button) -> Ask {
        if self.form.is_some() {
            return self.press_form(button);
        }
        if self.offer.is_some() {
            return self.press_offer(button);
        }
        let stoppable = self.active.is_some() || !self.waiting.is_empty();
        if self.page == Page::Hub {
            return match button {
                Button::Left | Button::Up | Button::Lb | Button::Right | Button::Down | Button::Rb => {
                    let by = if matches!(button, Button::Left | Button::Up | Button::Lb) { Page::CHOICES.len() - 1 } else { 1 };
                    self.hub = (self.hub + by) % Page::CHOICES.len();
                    Ask::Moved
                }
                Button::A => Ask::Enter(Page::CHOICES[self.hub]),
                Button::Start => Ask::Account,
                Button::Back if stoppable => Ask::StopAll,
                Button::B => Ask::Close,
                _ => Ask::Nothing,
            };
        }
        let count = self.shown.len();
        match button {
            Button::Up | Button::Down if count > 0 => {
                self.at = if button == Button::Up { (self.at + count - 1) % count } else { (self.at + 1) % count };
                self.scroll();
                Ask::Moved
            }
            Button::Lt | Button::Rt if count > 0 => {
                let step = self.jump(button);
                self.at = if button == Button::Lt { self.at.saturating_sub(step) } else { (self.at + step).min(count - 1) };
                self.scroll();
                Ask::Moved
            }
            Button::Lb | Button::Rb | Button::Left | Button::Right => {
                let tabs = self.tabs().len().max(1);
                let by = if matches!(button, Button::Lb | Button::Left) { tabs - 1 } else { 1 };
                self.tab = (self.tab + by) % tabs;
                self.at = 0;
                self.first = 0;
                self.refilter();
                Ask::Moved
            }
            Button::A => self.chosen().cloned().map_or(Ask::Nothing, Ask::Download),
            Button::X => Ask::NextDrive,
            Button::Y => Ask::Search,
            // Homebrew needs no account.
            Button::Start if self.page != Page::Homebrew => Ask::Account,
            Button::Back if stoppable => Ask::StopAll,
            Button::B => {
                self.turn_to(Page::Hub);
                Ask::Moved
            }
            _ => Ask::Nothing,
        }
    }

    /// How far a pull of a trigger goes: a screenful, and more the longer it
    /// is held, the lists being thousands long.
    fn jump(&mut self, button: Button) -> usize {
        let run = match self.jumped {
            // Held, it comes again sooner than this.
            Some((last, when, run)) if last == button && when.elapsed().as_secs_f32() < 0.45 => run + 1,
            _ => 0,
        };
        self.jumped = Some((button, Instant::now(), run));
        ROWS * (1 + run / 8).min(8)
    }

    fn press_offer(&mut self, button: Button) -> Ask {
        let Some(offer) = &mut self.offer else { return Ask::Nothing };
        match button {
            Button::Left | Button::Right if offer.title.kind == Kind::Image => {
                offer.extract = button == Button::Right;
                Ask::Moved
            }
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

    fn title(file: &str, name: &str, kind: Kind) -> Title {
        Title { file: file.to_string().into(), name: name.to_string().into(), kind, item: "digital_part1".into(), size: 100, game: None, brew: None }
    }

    fn store() -> Store {
        let mut store = Store::new(None, vec!["b.zip".into()]);
        store.titles = (0..25).map(|i| title(&format!("g{i}.zip"), &format!("Game {i}"), if i % 5 == 0 { Kind::AddOn } else { Kind::Arcade })).collect();
        store.titles.push(title("b.zip", "Blob", Kind::Indie));
        store.listing = Listing::Ready;
        store.turn_to(Page::Games);
        store
    }

    fn package(key: &str, category: &str, version: &str) -> Title {
        let package = homebrew::Package { key: key.into(), category: category.into(), version: version.into(), author: "Me".into(), about: String::new(), parts: vec![("https://x/a.7z".into(), "Apps/A".into())], usb: false };
        Title { file: format!("homebrew:{key}").into(), name: key.to_string().into(), kind: Kind::App, item: "".into(), size: 0, game: None, brew: Some(Arc::new(package)) }
    }

    #[test]
    fn the_hub_leads_to_each_page_and_back() {
        let mut store = store();
        store.turn_to(Page::Hub);
        assert_eq!(store.press(Button::A), Ask::Enter(Page::Games));
        store.press(Button::Right);
        assert_eq!(store.press(Button::A), Ask::Enter(Page::Dlc));
        store.press(Button::Right);
        store.press(Button::Right);
        store.press(Button::Left);
        assert_eq!(store.press(Button::A), Ask::Enter(Page::Homebrew));
        assert_eq!(store.press(Button::B), Ask::Close);
        store.turn_to(Page::Dlc);
        // The add-ons alone.
        assert_eq!(store.shown.len(), 5);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert_eq!((store.page, store.hub), (Page::Hub, 1));
    }

    #[test]
    fn homebrew_has_its_lists_and_shows_updates() {
        let mut store = store();
        store.turn_to(Page::Homebrew);
        assert_eq!(store.press(Button::Start), Ask::Nothing);
        let titles = vec![package("apps/a", "Apps", "2.0"), package("apps/b", "Apps", "1.0"), package("emu/c", "Emulators", "1.0")];
        let installed = vec![Installed { key: "apps/a".into(), version: "1.0".into(), folder: "x".into() }, Installed { key: "apps/b".into(), version: "1.0".into(), folder: "y".into() }];
        store.take_catalogue(Catalogue { titles: Ok(titles.clone()), installed: installed.clone() });
        let names: Vec<_> = store.tabs().iter().map(Tab::name).collect();
        assert_eq!(names, ["All", "Updates (1)", "Apps", "Emulators"]);
        assert_eq!(store.shown.len(), 3);
        assert!(store.has_update(&titles[0]) && !store.has_update(&titles[1]) && store.is_installed(&titles[1]));
        store.press(Button::Right);
        assert_eq!(store.chosen().unwrap().name, "apps/a");
        // Fetched again, the choice stays; failing, the old list does.
        store.press(Button::Right);
        store.press(Button::Down);
        store.take_catalogue(Catalogue { titles: Ok(titles.clone()), installed: installed.clone() });
        assert_eq!(store.chosen().unwrap().name, "apps/b");
        store.take_catalogue(Catalogue { titles: Err("no".into()), installed });
        assert_eq!((store.brew.len(), store.brew_trouble.as_deref()), (3, Some("no")));
    }

    #[test]
    fn browses_by_section_and_searches() {
        let mut store = store();
        // Add-ons are not among the games.
        assert_eq!(store.shown.len(), 21);
        assert_eq!(store.press(Button::Rb), Ask::Moved);
        assert_eq!((store.tab, store.shown.len()), (1, 0));
        assert_eq!(store.press(Button::Rb), Ask::Moved);
        assert_eq!(store.tabs()[store.tab], Tab::Section(Section::Arcade));
        assert_eq!(store.shown.len(), 20);
        store.query = "game 2".into();
        store.refilter();
        // Every word has to be there, wherever: Games 2, 12 and 21 to 24.
        assert_eq!(store.shown.len(), 6);
        // Back at the start by going round.
        store.query.clear();
        store.press(Button::Right);
        store.press(Button::Right);
        assert_eq!((store.tab, store.shown.len()), (0, 21));
    }

    #[test]
    fn keeps_the_choice_in_view_and_wraps() {
        let mut store = store();
        for _ in 0..ROWS {
            store.press(Button::Down);
        }
        assert_eq!((store.at, store.first), (ROWS, 1));
        assert_eq!(store.press(Button::Up), Ask::Moved);
        store.press(Button::Up);
        store.at = 0;
        store.first = 0;
        store.press(Button::Up);
        assert_eq!(store.at, 20);
        assert_eq!(store.first, 21 - ROWS);
        store.press(Button::Lt);
        assert_eq!(store.at, 20 - ROWS);
        assert!(store.first <= store.at && store.at < store.first + ROWS);
        store.press(Button::Rt);
        assert_eq!(store.at, 20);
    }

    #[test]
    fn a_held_trigger_gathers_speed_and_left_and_right_change_section() {
        let mut store = store();
        store.titles = (0..600).map(|i| title(&format!("g{i}.zip"), "Game", Kind::Arcade)).collect();
        store.refilter();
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
        assert_eq!(store.press(Button::Right), Ask::Moved);
        assert_eq!((store.tab, store.at), (1, 0));
        store.press(Button::Left);
        assert_eq!(store.tab, 0);
    }

    #[test]
    fn a_pretended_download_stays_until_stopped() {
        let mut store = store();
        let title = store.chosen().cloned().unwrap();
        store.pretend(title, "Hard drive", Phase::Downloading, 0.5, 1e6);
        assert!(store.poll().is_empty());
        assert!(store.active.is_some());
        assert!((store.active.as_ref().unwrap().fraction() - 0.5).abs() < 0.01);
    }

    #[test]
    fn asks_for_what_a_button_means() {
        let mut store = store();
        assert!(matches!(store.press(Button::A), Ask::Download(t) if t.name == "Game 1"));
        assert_eq!(store.press(Button::X), Ask::NextDrive);
        assert_eq!(store.press(Button::Y), Ask::Search);
        assert_eq!(store.press(Button::Start), Ask::Account);
        assert_eq!(store.press(Button::Back), Ask::Nothing);
        assert_eq!(store.press(Button::B), Ask::Moved);
        assert_eq!(store.press(Button::B), Ask::Close);
        assert!(store.is_installed(&title("b.zip", "Blob", Kind::Indie)));
    }

    #[test]
    fn an_offer_is_accepted_or_let_go() {
        let mut store = store();
        let mut disc = title("d.zip", "A Disc", Kind::Image);
        disc.size = 6 << 30;
        store.offer = Some(Offer { title: disc, extract: false, have: 0, there: false });
        assert_eq!(store.press(Button::Down), Ask::Nothing);
        assert_eq!(store.press(Button::Right), Ask::Moved);
        assert!(store.offer.as_ref().unwrap().extract);
        assert_eq!(store.press(Button::X), Ask::NextDrive);
        assert_eq!(store.press(Button::A), Ask::Confirm);
        let volume = Volume { name: "Hard drive".into(), root: PathBuf::new(), total: 100 << 30, free: 10 << 30 };
        let room = store.room(&volume).unwrap();
        assert!(room.short() > 0 && !room.allows());
        // What is here already need not be found room for again.
        store.offer.as_mut().unwrap().have = 9 << 30;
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
}
