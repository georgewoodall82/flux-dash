//! The screen for getting games: the list from the Internet Archive and
//! searching it, signing in, and the downloads waiting and under way. What
//! needs the console, the settings or other screens is asked of the app by what
//! a button returns.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Instant;

use crate::archive::{self, Account, Progress, Section, Title};
use crate::input::Button;

/// Titles in view at once.
pub const ROWS: usize = 8;

/// Where the list is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Listing {
    /// Not asked for yet.
    Idle,
    /// Being fetched, with what was saved last time shown meanwhile.
    Loading,
    Failed(String),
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
    /// What to download once signed in.
    pub pending: Option<Title>,
}

/// Where a download is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Downloading,
    Unpacking,
}

/// The download under way.
pub struct Active {
    pub title: Title,
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    /// The drive it is going to.
    pub drive: String,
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
}

/// What a button asked the app for.
#[derive(Debug, PartialEq)]
pub enum Ask {
    Nothing,
    /// The list or the form moved: no more is to be done.
    Moved,
    Close,
    Download(Title),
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
    /// What the list holds changed, from the network, after this many
    /// milliseconds.
    Listed(u128),
    /// A download moved on: the screen is to show it.
    Progress,
}

pub struct Store {
    pub titles: Vec<Title>,
    /// Indices into `titles`, of those the section and the search let through.
    pub shown: Vec<usize>,
    pub section: Section,
    pub query: String,
    pub at: usize,
    pub first: usize,
    pub listing: Listing,
    pub account: Option<Account>,
    pub form: Option<Form>,
    /// The files installed from here.
    pub installed: Vec<String>,
    pub active: Option<Active>,
    waiting: VecDeque<Waiting>,
    /// What went wrong with the last download, for the screen to say.
    pub trouble: Option<(String, String)>,
    listed: Option<Receiver<Result<Vec<Title>, String>>>,
    asked: Instant,
    signing: Option<Receiver<Result<Account, String>>>,
}

impl Store {
    pub fn new(account: Option<Account>, installed: Vec<String>) -> Self {
        Self {
            titles: Vec::new(),
            shown: Vec::new(),
            section: Section::Games,
            query: String::new(),
            at: 0,
            first: 0,
            listing: Listing::Idle,
            account,
            form: None,
            installed,
            active: None,
            waiting: VecDeque::new(),
            trouble: None,
            listed: None,
            asked: Instant::now(),
            signing: None,
        }
    }

    /// The title chosen, if the list holds any.
    pub fn chosen(&self) -> Option<&Title> {
        self.titles.get(*self.shown.get(self.at)?)
    }

    pub fn is_installed(&self, title: &Title) -> bool {
        self.installed.contains(&title.file)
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
        self.active.is_some() || self.listing == Listing::Loading || self.form.as_ref().is_some_and(|form| form.busy)
    }

    /// Picks the titles to show and keeps the choice in view.
    pub fn refilter(&mut self) {
        let (section, query) = (self.section, &self.query);
        self.shown = (0..self.titles.len()).filter(|&i| section.holds(self.titles[i].kind) && self.titles[i].matches(query)).collect();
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

    /// Called as the screen opens: the saved list at once, and a new one from
    /// the archive unless the saved one is fresh.
    pub fn open(&mut self, home: &std::path::Path, online: bool, worker: fn()) {
        if self.listing == Listing::Idle || matches!(self.listing, Listing::Failed(_)) {
            let saved = archive::cached(home);
            let fresh = saved.as_ref().is_some_and(|(_, fresh)| *fresh);
            if let Some((list, _)) = saved {
                self.titles = list;
                self.refilter();
                self.listing = Listing::Ready;
            }
            if !fresh {
                match online.then(|| archive::fetch_list_later(home.to_path_buf(), worker)).flatten() {
                    Some(answer) => {
                        self.listed = Some(answer);
                        self.asked = Instant::now();
                        if self.titles.is_empty() {
                            self.listing = Listing::Loading;
                        }
                    }
                    None if self.titles.is_empty() => self.listing = Listing::Failed(if online { "A thread could not be started".into() } else { "The console is not online".into() }),
                    None => {}
                }
            }
        }
    }

    /// Opens the sign-in form, with the email used last.
    pub fn show_form(&mut self, pending: Option<Title>) {
        let email = self.account.as_ref().map(|a| a.email.clone()).unwrap_or_default();
        self.form = Some(Form { email, password: String::new(), at: 0, error: None, busy: false, pending });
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
    pub fn enqueue(&mut self, title: Title, root: PathBuf, drive: String) {
        self.trouble = None;
        self.waiting.push_back(Waiting { title, root, drive });
    }

    /// Starts the next download if none is under way.
    pub fn start_next(&mut self, places: [fn(); 2]) {
        if self.active.is_some() {
            return;
        }
        let Some(account) = self.account.clone() else { return };
        while let Some(next) = self.waiting.pop_front() {
            let stop = Arc::new(AtomicBool::new(false));
            match archive::start(next.title.clone(), next.root.clone(), account.credentials.clone(), places, stop.clone()) {
                Some(progress) => {
                    let total = next.title.size;
                    self.active = Some(Active { title: next.title, phase: Phase::Starting, done: 0, total, drive: next.drive, speed: 0.0, sample: (Instant::now(), 0), started: Instant::now(), progress, stop, _kept: None });
                    return;
                }
                None => self.trouble = Some((next.title.name, "A thread could not be started".to_string())),
            }
        }
    }

    /// Shows a download that is not happening, `fraction` of the way, for
    /// pictures of the screen.
    pub fn pretend(&mut self, title: Title, drive: &str, phase: Phase, fraction: f32, speed: f32) {
        let (send, progress) = mpsc::channel();
        let total = title.size;
        let sample = (Instant::now(), 0);
        self.active = Some(Active { title, phase, done: (total as f32 * fraction) as u64, total, drive: drive.to_string(), speed, sample, started: Instant::now(), progress, stop: Arc::default(), _kept: Some(send) });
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
                Ok(Ok(list)) => {
                    self.titles = list;
                    self.listing = Listing::Ready;
                    self.listed = None;
                    self.refilter();
                    events.push(Event::Listed(self.asked.elapsed().as_millis()));
                }
                Ok(Err(why)) => {
                    // What was saved stays on show.
                    if self.titles.is_empty() {
                        self.listing = Listing::Failed(why);
                    } else {
                        self.listing = Listing::Ready;
                    }
                    self.listed = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.listed = None;
                    if self.titles.is_empty() {
                        self.listing = Listing::Failed("The list could not be fetched".to_string());
                    }
                }
            }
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
            if let Err(why) = &result
                && why != archive::STOPPED
            {
                self.trouble = Some((active.title.name.clone(), why.clone()));
            }
            events.push(Event::Done(active.title, result, active.started.elapsed().as_secs()));
        }
        events
    }

    /// What a button does on the list or the form.
    pub fn press(&mut self, button: Button) -> Ask {
        if self.form.is_some() {
            return self.press_form(button);
        }
        let count = self.shown.len();
        match button {
            Button::Up | Button::Down if count > 0 => {
                self.at = if button == Button::Up { (self.at + count - 1) % count } else { (self.at + 1) % count };
                self.scroll();
                Ask::Moved
            }
            Button::Left | Button::Right if count > 0 => {
                self.at = if button == Button::Left { self.at.saturating_sub(ROWS) } else { (self.at + ROWS).min(count - 1) };
                self.scroll();
                Ask::Moved
            }
            Button::Lb | Button::Rb => {
                self.section = self.section.step(if button == Button::Lb { -1 } else { 1 });
                self.at = 0;
                self.first = 0;
                self.refilter();
                Ask::Moved
            }
            Button::A => self.chosen().cloned().map_or(Ask::Nothing, Ask::Download),
            Button::X => Ask::NextDrive,
            Button::Y => Ask::Search,
            Button::Start => Ask::Account,
            Button::Back if self.active.is_some() || !self.waiting.is_empty() => Ask::StopAll,
            Button::B => Ask::Close,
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

    fn title(file: &str, name: &str, kind: Kind) -> Title {
        Title { file: file.into(), name: name.into(), kind, size: 100, game: None }
    }

    fn store() -> Store {
        let mut store = Store::new(None, vec!["b.zip".into()]);
        store.titles = (0..25).map(|i| title(&format!("g{i}.zip"), &format!("Game {i}"), if i % 5 == 0 { Kind::AddOn } else { Kind::Arcade })).collect();
        store.titles.push(title("b.zip", "Blob", Kind::Indie));
        store.listing = Listing::Ready;
        store.refilter();
        store
    }

    #[test]
    fn browses_by_section_and_searches() {
        let mut store = store();
        // Add-ons are not among the games.
        assert_eq!(store.shown.len(), 21);
        assert_eq!(store.press(Button::Rb), Ask::Moved);
        assert_eq!(store.section, Section::Arcade);
        assert_eq!(store.shown.len(), 20);
        store.query = "game 2".into();
        store.refilter();
        // Every word has to be there, wherever: Games 2, 12 and 21 to 24.
        assert_eq!(store.shown.len(), 6);
        store.query.clear();
        store.section = Section::Everything;
        store.refilter();
        assert_eq!(store.shown.len(), 26);
    }

    #[test]
    fn keeps_the_choice_in_view_and_wraps() {
        let mut store = store();
        store.section = Section::Everything;
        store.refilter();
        for _ in 0..ROWS {
            store.press(Button::Down);
        }
        assert_eq!((store.at, store.first), (ROWS, 1));
        assert_eq!(store.press(Button::Up), Ask::Moved);
        store.press(Button::Up);
        store.at = 0;
        store.first = 0;
        store.press(Button::Up);
        assert_eq!(store.at, 25);
        assert_eq!(store.first, 26 - ROWS);
        store.press(Button::Left);
        assert_eq!(store.at, 25 - ROWS);
        assert!(store.first <= store.at && store.at < store.first + ROWS);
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
        assert_eq!(store.press(Button::B), Ask::Close);
        assert!(store.is_installed(&title("b.zip", "Blob", Kind::Indie)));
    }

    #[test]
    fn the_form_moves_and_asks_for_the_keyboard() {
        let mut store = store();
        store.show_form(None);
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
        store.show_form(None);
        store.submit(|| {});
        assert!(store.form.as_ref().unwrap().error.is_some());
    }
}
