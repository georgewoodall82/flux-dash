//! The Marketplace's pictures and words about games, fetched from Microsoft's
//! store servers as they are come to, several at once, and kept in the `Store`
//! folder beside the dashboard. Nothing is asked for twice.
//!
//! Drawing only says what it would like; [`Stock::poll`] has it fetched.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::covers;
use crate::details;
use crate::drive;
use crate::http;
use crate::launchbox;

/// Pictures fetched at once.
const AT_ONCE: usize = 4;
/// The most that wait their turn: what was scrolled past long ago is let go.
const LINE: usize = 72;
/// A picture that could not be had for want of a network is tried again after
/// this long.
const AGAIN: Duration = Duration::from_secs(30);
const PICTURE_LIMIT: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Piece {
    /// The front of the box.
    Front,
    /// Any picture of LaunchBox's, by the number [`launchbox`] gives it in
    /// place of a title id.
    Launchbox,
    /// The game's wide wallpaper.
    Back,
    /// A screenshot, counted from 1.
    Shot(u8),
    /// What the game is about.
    Words,
}

impl Piece {
    fn file(self, id: u32) -> String {
        match self {
            Piece::Front => format!("{id:08X}.jpg"),
            Piece::Launchbox => format!("{id:08X}x.jpg"),
            Piece::Back => format!("{id:08X}b.jpg"),
            Piece::Shot(n) => format!("{id:08X}s{n}.jpg"),
            Piece::Words => format!("{id:08X}.txt"),
        }
    }

    /// What a file of the folder is, and whether it holds the piece or says
    /// that there is none.
    fn read(name: &str) -> Option<(u32, Piece, bool)> {
        let (stem, ending) = name.split_once('.')?;
        let there = match ending {
            "jpg" => true,
            "non" => false,
            _ => return None,
        };
        let id = u32::from_str_radix(stem.get(..8)?, 16).ok()?;
        let piece = match &stem[8..] {
            "" => Piece::Front,
            "b" => Piece::Back,
            "x" => Piece::Launchbox,
            rest => Piece::Shot(rest.strip_prefix('s')?.parse().ok()?),
        };
        Some((id, piece, there))
    }

    fn address(self, store: &str, id: u32) -> String {
        let folder = format!("{store}/content/images/66acd000-77fe-1000-9115-d802{id:08x}/1033");
        match self {
            Piece::Front => covers::front_address(store, id),
            Piece::Launchbox => launchbox::address(id).unwrap_or_default(),
            Piece::Back => format!("{folder}/background.jpg"),
            Piece::Shot(n) => format!("{folder}/screenlg{n}.jpg"),
            Piece::Words => String::new(),
        }
    }
}

enum Got {
    /// It is in the folder.
    Here,
    /// The store has none.
    None,
    /// The store could not be asked.
    Trouble,
    Words(details::Info),
    /// What the folder held as the store opened.
    Held(Vec<(u32, Piece, bool)>),
}

/// A piece, what came of fetching it, and how long that took.
type Answer = (u32, Piece, Got, Duration);

#[derive(Default)]
struct Line {
    wanted: VecDeque<(u32, Piece)>,
    closed: bool,
}

struct Workers {
    line: Arc<(Mutex<Line>, Condvar)>,
    got: Receiver<Answer>,
}

impl Drop for Workers {
    fn drop(&mut self) {
        let (line, more) = &*self.line;
        line.lock().unwrap_or_else(PoisonError::into_inner).closed = true;
        more.notify_all();
    }
}

#[derive(Default)]
pub struct Stock {
    folder: PathBuf,
    /// Pieces in the folder, and those the store has none of.
    known: HashMap<(u32, Piece), bool>,
    /// Asked for and not answered.
    asked: HashSet<(u32, Piece)>,
    failed: HashMap<(u32, Piece), Instant>,
    /// What drawing would have liked since the last poll, the first first.
    wants: RefCell<Vec<(u32, Piece)>>,
    workers: Option<Workers>,
    /// What the folder holds is known.
    listed: bool,
    online: bool,
    tally: Tally,
}

/// How the fetching of pictures went, for the log: of those since the last line.
#[derive(Default)]
struct Tally {
    pictures: u32,
    total: Duration,
    slowest: Duration,
}

/// Fetches one piece and keeps it.
fn fetch(link: &mut http::Kept, sources: &details::Sources, folder: &Path, details: &Path, (id, piece): (u32, Piece)) -> Got {
    if piece == Piece::Words {
        if !details::wanted(details, id) {
            return Got::Words(details::Details::new(details.to_path_buf()).get(id));
        }
        return match details::fetch(sources, details, id, None) {
            Ok((info, _)) => Got::Words(info),
            Err(_) => Got::Trouble,
        };
    }
    let path = folder.join(piece.file(id));
    let (status, body) = match link.get(&piece.address(&sources.store, id), PICTURE_LIMIT) {
        Ok(answer) => answer,
        Err(_) => return Got::Trouble,
    };
    if status >= 500 {
        return Got::Trouble;
    }
    if status != 200 || !body.starts_with(&[0xff, 0xd8, 0xff]) || (piece == Piece::Front && covers::blank(&body)) {
        drive::later(move || drop(drive::replace(&path.with_extension("non"), &path.with_extension("prt"), &[])));
        return Got::None;
    }
    // Shown from memory: the drive takes its own time.
    drive::keep(path, body);
    Got::Here
}

fn list(folder: &Path) -> Vec<(u32, Piece, bool)> {
    let Ok(entries) = fs::read_dir(folder) else { return Vec::new() };
    entries
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let (id, piece, there) = Piece::read(&entry.file_name().to_string_lossy())?;
            let blank = piece == Piece::Front && there && entry.metadata().is_ok_and(|file| file.len() == covers::BLANK_LENGTH as u64);
            Some((id, piece, there && !(blank && fs::read(entry.path()).is_ok_and(|picture| covers::blank(&picture)))))
        })
        .collect()
}

impl Stock {
    /// Starts fetching for the store in `home`. `worker` is what each thread
    /// runs first. Offline, only what is kept already is shown.
    pub fn open(&mut self, home: &Path, online: bool, sources: details::Sources, worker: fn()) {
        if self.workers.is_some() {
            return;
        }
        self.folder = home.join("Store");
        self.online = online;
        let line = Arc::new((Mutex::new(Line::default()), Condvar::new()));
        let (send, got) = mpsc::channel();
        let sources = Arc::new(sources);
        {
            let (folder, send) = (self.folder.clone(), send.clone());
            std::thread::Builder::new()
                .spawn(move || {
                    worker();
                    let _ = send.send((0, Piece::Front, Got::Held(list(&folder)), Duration::ZERO));
                })
                .ok();
        }
        for _ in 0..if online { AT_ONCE } else { 0 } {
            let (line, send, sources) = (line.clone(), send.clone(), sources.clone());
            let (folder, details) = (self.folder.clone(), home.join("Details"));
            std::thread::Builder::new()
                .spawn(move || {
                    worker();
                    serve(&line, &send, &sources, &folder, &details);
                })
                .ok();
        }
        self.workers = Some(Workers { line, got });
    }

    /// The file of a picture, if it is here. If not, it is noted as wanted.
    pub fn picture(&self, id: u32, piece: Piece) -> Option<PathBuf> {
        match self.known.get(&(id, piece)) {
            Some(true) => Some(self.folder.join(piece.file(id))),
            Some(false) => None,
            None => {
                self.wants.borrow_mut().push((id, piece));
                None
            }
        }
    }

    /// Whether what a game is about has come, or what there is of it.
    pub fn told(&self, id: u32) -> bool {
        self.known.contains_key(&(id, Piece::Words))
    }

    /// Whether there is no more to wait for of a picture: none will come.
    pub fn without(&self, id: u32, piece: Piece) -> bool {
        self.known.get(&(id, piece)) == Some(&false)
    }

    /// Asks for what a game is about, if it has not been asked.
    pub fn words(&self, id: u32) {
        if !self.known.contains_key(&(id, Piece::Words)) {
            self.wants.borrow_mut().push((id, Piece::Words));
        }
    }

    /// Whether anything is still on its way.
    pub fn busy(&self) -> bool {
        !self.asked.is_empty() || !self.wants.borrow().is_empty()
    }

    /// Has what was wanted fetched and takes in what has come: whether the
    /// screen is to change, and what was learnt of games.
    pub fn poll(&mut self) -> (bool, Vec<(u32, details::Info)>) {
        let (mut changed, mut words) = (false, Vec::new());
        let Some(workers) = &self.workers else { return (changed, words) };
        while let Ok((id, piece, got, took)) = workers.got.try_recv() {
            self.asked.remove(&(id, piece));
            changed = true;
            if matches!(got, Got::Here) {
                let tally = &mut self.tally;
                (tally.pictures, tally.total, tally.slowest) = (tally.pictures + 1, tally.total + took, tally.slowest.max(took));
            }
            match got {
                Got::Here => drop(self.known.insert((id, piece), true)),
                Got::None => drop(self.known.insert((id, piece), false)),
                Got::Trouble => drop(self.failed.insert((id, piece), Instant::now())),
                Got::Words(info) => {
                    self.known.insert((id, piece), true);
                    words.push((id, info));
                }
                Got::Held(held) => {
                    for (id, piece, there) in held {
                        self.known.insert((id, piece), there);
                    }
                    self.listed = true;
                }
            }
        }
        if self.asked.is_empty() && self.tally.pictures >= 8 {
            let Tally { pictures, total, slowest } = std::mem::take(&mut self.tally);
            drive::note(format!(
                "store: {pictures} pictures fetched, {} ms each, slowest {} ms; {} files still to write",
                (total / pictures).as_millis(),
                slowest.as_millis(),
                drive::backlog()
            ));
        }
        // Until the folder has been looked in, what it holds is not fetched.
        if !self.listed {
            return (changed, words);
        }
        let wants = std::mem::take(&mut *self.wants.borrow_mut());
        // Offline, what is not kept is not to be had.
        if wants.is_empty() || !self.online {
            return (changed, words);
        }
        let (line, more) = &*workers.line;
        let mut line = line.lock().unwrap_or_else(PoisonError::into_inner);
        let mut front = VecDeque::new();
        let mut seen = HashSet::new();
        for want in wants {
            let waiting = line.wanted.contains(&want);
            let asked = self.asked.contains(&want) && !waiting;
            let failed = self.failed.get(&want).is_some_and(|when| when.elapsed() < AGAIN);
            if seen.insert(want) && !asked && !failed && !self.known.contains_key(&want) {
                self.asked.insert(want);
                front.push_back(want);
            }
        }
        // What is wanted now goes ahead of what was wanted before.
        line.wanted.retain(|want| !seen.contains(want));
        front.append(&mut line.wanted);
        for dropped in front.split_off(front.len().min(LINE)) {
            self.asked.remove(&dropped);
        }
        line.wanted = front;
        more.notify_all();
        (changed, words)
    }
}

fn serve(line: &(Mutex<Line>, Condvar), send: &Sender<Answer>, sources: &details::Sources, folder: &Path, details: &Path) {
    let (line, more) = line;
    let mut links = [http::Kept::default(), http::Kept::default()];
    loop {
        let want = {
            let mut line = line.lock().unwrap_or_else(PoisonError::into_inner);
            loop {
                if line.closed {
                    return;
                }
                if let Some(want) = line.wanted.pop_front() {
                    break want;
                }
                line = more.wait(line).unwrap_or_else(PoisonError::into_inner);
            }
        };
        let started = Instant::now();
        let got = fetch(&mut links[usize::from(want.1 == Piece::Launchbox)], sources, folder, details, want);
        if send.send((want.0, want.1, got, started.elapsed())).is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn names_of_files_are_read_back() {
        for piece in [Piece::Front, Piece::Launchbox, Piece::Back, Piece::Shot(3)] {
            let name = piece.file(0x4D53_07E6);
            assert!(name.len() <= 42);
            assert_eq!(Piece::read(&name), Some((0x4D53_07E6, piece, true)));
        }
        assert_eq!(Piece::read("4D5307E6b.non"), Some((0x4D53_07E6, Piece::Back, false)));
        assert_eq!(Piece::read("4D5307E6.prt"), None);
        assert_eq!(Piece::read("junk.jpg"), None);
    }

    /// Many pictures come over few connections, and none is asked for twice.
    #[test]
    fn pictures_are_fetched_once_and_kept() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let at = format!("http://{}", listener.local_addr().unwrap());
        let (dialled, asked) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        {
            let (dialled, asked) = (dialled.clone(), asked.clone());
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    dialled.fetch_add(1, Ordering::SeqCst);
                    let asked = asked.clone();
                    std::thread::spawn(move || {
                        let mut request = [0; 1024];
                        while let Ok(length @ 1..) = stream.read(&mut request) {
                            asked.fetch_add(1, Ordering::SeqCst);
                            let missing = String::from_utf8_lossy(&request[..length]).contains("d80200000009/");
                            let body: &[u8] = &[0xff, 0xd8, 0xff, 1];
                            let status = if missing { "404 No" } else { "200 OK" };
                            write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
                            stream.write_all(body).unwrap();
                        }
                    });
                }
            });
        }
        let home = std::env::temp_dir().join(format!("flux-stock-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        let sources = || details::Sources { catalog: at.clone(), store: at.clone() };
        let mut stock = Stock::default();
        stock.open(&home, true, sources(), || {});
        let wait = |stock: &mut Stock, ids: std::ops::Range<u32>| {
            let started = Instant::now();
            while !ids.clone().all(|id| stock.picture(id, Piece::Front).is_some() || stock.without(id, Piece::Front)) {
                stock.poll();
                assert!(started.elapsed() < Duration::from_secs(20), "pictures did not come");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(&mut stock, 1..21);
        let eighth = stock.picture(8, Piece::Front).unwrap();
        assert!(stock.without(9, Piece::Front) && drive::kept(&eighth).is_some());
        drive::settle();
        assert!(eighth.exists());
        assert_eq!(asked.load(Ordering::SeqCst), 20);
        assert!(dialled.load(Ordering::SeqCst) <= AT_ONCE);
        // Opened again, what is kept is not fetched.
        drop(stock);
        let mut stock = Stock::default();
        stock.open(&home, true, sources(), || {});
        wait(&mut stock, 1..21);
        assert_eq!(asked.load(Ordering::SeqCst), 20);
        let _ = fs::remove_dir_all(home);
    }
}
