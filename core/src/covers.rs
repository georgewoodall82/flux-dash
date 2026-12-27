//! Fetches what games are missing, in the background: covers into the
//! `Covers` folder beside the dashboard, and what each is about, with a
//! picture from it, into `Details`.
//!
//! First every game with no cover gets Microsoft's small store picture of its
//! front, which one request brings. Then each title has its whole wrap (back,
//! spine and front) from XboxUnity, its details and its screenshot. Where
//! XboxUnity has no wrap or does not answer, the front stays, and XboxUnity is
//! asked again another time if it was down. A few titles are fetched at once.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::details;
use crate::drive;
use crate::http;

/// The most a cover or a list of covers may weigh.
pub(crate) const LIMIT: usize = 4 << 20;
/// Wraps tried from one list before giving up on it.
const TRIES: usize = 3;
/// Titles in a row that could not be reached before the run is given up.
const UNREACHABLE: usize = 3;
/// Titles fetched at once: most of the time goes on waiting for answers.
const AT_ONCE: usize = 3;
/// How long the console's network may take to come up, in steps.
const START_TRIES: u32 = 4;
const START_WAIT: Duration = Duration::from_secs(4);
/// XboxUnity's API turns away a request made while it is answering another.
static UNITY: Mutex<()> = Mutex::new(());
const BUSY_TRIES: u32 = 3;
const BUSY_WAIT: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 1000 });
/// Marks a title id that no source has a cover for.
const NONE: &str = "none";
/// Marks a front that was taken because XboxUnity did not answer.
const RETRY: &str = "retry";

/// Where the sources are, apart so that tests can stand in for them.
pub struct Sources {
    pub unity: String,
    pub store: String,
    pub catalog: String,
}

impl Default for Sources {
    fn default() -> Self {
        let details = details::Sources::default();
        Self { unity: "http://xboxunity.net".into(), store: details.store, catalog: details.catalog }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Found {
    /// A picture, and whether a better one should be looked for another time.
    Picture { bytes: Vec<u8>, again: bool },
    /// No wrap: the front already here stays. `settled` when XboxUnity
    /// answered that it has none.
    Front { settled: bool },
    /// Neither source has one.
    Nothing,
    /// Neither source could be asked.
    Unreachable(String),
}

/// One title, and what of it is to be fetched.
#[derive(Clone, Copy, Debug)]
pub struct Want {
    pub title_id: u32,
    pub cover: bool,
    pub details: bool,
}

/// How far a run has got.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// The small fronts are being fetched, ahead of everything else.
    pub fronts: bool,
    /// Titles dealt with, and titles there are to deal with.
    pub done: usize,
    pub total: usize,
    /// Covers and pictures saved.
    pub covers: usize,
    pub screenshots: usize,
}

#[derive(Debug)]
pub enum Event {
    Saved { title_id: u32, path: PathBuf },
    /// What a title is about has been saved, with the store's name for it.
    Described { title_id: u32, info: details::Info, name: String },
    Progress(Progress),
    /// A line for the log.
    Note(String),
    /// The run has ended. `offline` when it was given up because nothing
    /// answered.
    Done { got: Progress, offline: bool },
}

/// The file ending of the picture `bytes` hold.
pub(crate) fn picture_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("jpg")
    } else if bytes.starts_with(b"\x89PNG") {
        Some("png")
    } else {
        None
    }
}

/// The text of the JSON string that starts after a quote, and what follows it.
fn string(text: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut chars = text.char_indices();
    while let Some((at, c)) = chars.next() {
        match c {
            '"' => return Some((out, &text[at + 1..])),
            '\\' => match chars.next()?.1 {
                'u' => {
                    let code: String = (0..4).filter_map(|_| chars.next().map(|c| c.1)).collect();
                    out.extend(u32::from_str_radix(&code, 16).ok().and_then(char::from_u32));
                }
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

/// The fields of each object in a JSON list of flat objects, values as text.
/// Objects and lists inside others are read too, each object by itself.
pub(crate) fn objects(mut text: &str) -> Vec<Vec<(String, String)>> {
    let mut list = Vec::new();
    let mut fields = Vec::new();
    let mut key: Option<String> = None;
    let mut value_next = false;
    while let Some(c) = text.chars().next() {
        text = &text[c.len_utf8()..];
        match c {
            '{' => {
                fields = Vec::new();
                key = None;
                value_next = false;
            }
            '}' => list.push(std::mem::take(&mut fields)),
            ':' => value_next = true,
            // A list or object as a value starts what is inside it, not a value.
            ',' | '[' | ']' => value_next = false,
            '"' => {
                let Some((found, rest)) = string(text) else { break };
                text = rest;
                match (value_next, key.take()) {
                    (true, Some(key)) => fields.push((key, found)),
                    _ => key = Some(found),
                }
                value_next = false;
            }
            c if value_next && !c.is_whitespace() => {
                let end = text.find([',', '}']).unwrap_or(text.len());
                if let Some(key) = key.take() {
                    fields.push((key, format!("{c}{}", &text[..end]).trim().to_string()));
                }
                text = &text[end..];
                value_next = false;
            }
            _ => {}
        }
    }
    list
}

/// One of XboxUnity's covers for a title: back, spine and front.
#[derive(Clone, Debug, PartialEq)]
pub struct Wrap {
    pub url: String,
    /// A small picture of its front.
    pub front: String,
    /// The cover the game was sold in, rather than one someone made.
    pub official: bool,
    /// Out of 5, or 0 where no one has rated it.
    pub rating: f32,
    /// The year it was sent in.
    pub year: String,
    pub size: u64,
}

/// XboxUnity's list, the best first: official ones, then by rating, and as it
/// gave them after that, which is the oldest first. The same file sent in
/// twice is listed once.
fn wraps(list: &str) -> Vec<Wrap> {
    let mut found: Vec<Wrap> = objects(list)
        .into_iter()
        .filter_map(|fields| {
            let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
            Some(Wrap {
                url: field("url")?.to_string(),
                front: field("front").unwrap_or_default().to_string(),
                official: field("official") == Some("true"),
                rating: field("rating").and_then(|v| v.parse().ok()).unwrap_or(0.0),
                year: field("uploaddate").and_then(|date| date.get(..4)).unwrap_or_default().to_string(),
                size: field("filesize").and_then(|v| v.parse().ok()).unwrap_or(0),
            })
        })
        .collect();
    found.sort_by(|a, b| b.official.cmp(&a.official).then(b.rating.total_cmp(&a.rating)));
    let mut sizes = std::collections::HashSet::new();
    found.retain(|wrap| wrap.size == 0 || sizes.insert(wrap.size));
    found
}

/// Asks XboxUnity's API for `url`, one request at a time, and again after a
/// moment if it is turned away. The pictures themselves need no such care.
pub(crate) fn ask_unity(url: &str, limit: usize) -> std::io::Result<http::Response> {
    let _one = UNITY.lock().unwrap_or_else(PoisonError::into_inner);
    let mut tries = 1;
    loop {
        let answer = http::get(url, limit)?;
        if answer.status != 503 || tries == BUSY_TRIES {
            return Ok(answer);
        }
        tries += 1;
        std::thread::sleep(BUSY_WAIT);
    }
}

/// What XboxUnity has for `title_id`.
pub fn list(unity: &str, title_id: u32) -> Result<Vec<Wrap>, String> {
    match ask_unity(&format!("{unity}/api/Covers/{title_id:08X}"), LIMIT) {
        Ok(answer) if answer.status == 200 => Ok(wraps(&String::from_utf8_lossy(&answer.body))),
        Ok(answer) => Err(format!("XboxUnity gave status {}", answer.status)),
        Err(error) => Err(format!("XboxUnity: {error}")),
    }
}

/// Puts `bytes`, a picture, in `dir` as `stem`, in place of any there. It is
/// put in place whole: a game may be started while this runs.
pub(crate) fn put(dir: &Path, stem: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let kind = picture_type(bytes).ok_or_else(|| std::io::Error::other("not a picture"))?;
    fs::create_dir_all(dir)?;
    let part = dir.join(format!("{stem}.part"));
    fs::write(&part, bytes)?;
    remove(dir, stem);
    let path = dir.join(format!("{stem}.{kind}"));
    fs::rename(&part, &path)?;
    Ok(path)
}

/// Takes away the pictures called `stem` in `dir`.
pub(crate) fn remove(dir: &Path, stem: &str) {
    for kind in ["jpg", "png"] {
        let _ = fs::remove_file(dir.join(format!("{stem}.{kind}")));
    }
}

/// Where the store keeps a title's front. Indie games, whose ids start 5855,
/// have theirs somewhere of their own.
fn front_address(store: &str, title_id: u32) -> String {
    if title_id >> 16 == 0x5855 {
        format!("{store}/content/xna/assets/{title_id:08X}_World/xboxboxart.jpg")
    } else {
        format!("{store}/content/images/66acd000-77fe-1000-9115-d802{title_id:08x}/1033/boxartlg.jpg")
    }
}

/// Microsoft's picture of the front, which is small. `None` when the store has
/// none.
fn store_front(sources: &Sources, title_id: u32) -> Result<Option<Vec<u8>>, String> {
    match http::get(&front_address(&sources.store, title_id), LIMIT) {
        Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => Ok(Some(picture.body)),
        Ok(picture) if picture.status >= 500 => Err(format!("the store gave status {}", picture.status)),
        Ok(_) => Ok(None),
        Err(error) => Err(format!("the store: {error}")),
    }
}

/// XboxUnity's best wrap. `None` when it has none.
fn best_wrap(sources: &Sources, title_id: u32) -> Result<Option<Vec<u8>>, String> {
    let mut failed = None;
    for wrap in list(&sources.unity, title_id)?.iter().take(TRIES) {
        match http::get(&wrap.url, LIMIT) {
            Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => return Ok(Some(picture.body)),
            Ok(picture) => failed = Some(format!("XboxUnity gave status {}", picture.status)),
            Err(error) => failed = Some(format!("XboxUnity: {error}")),
        }
    }
    failed.map_or(Ok(None), Err)
}

/// Looks for the cover of `title_id`. With `have_front` there is a front here
/// already, so only a wrap will do.
pub fn fetch(sources: &Sources, title_id: u32, have_front: bool) -> Found {
    let unity_down = match best_wrap(sources, title_id) {
        Ok(Some(bytes)) => return Found::Picture { bytes, again: false },
        Ok(None) => None,
        Err(why) => Some(why),
    };
    if have_front {
        return Found::Front { settled: unity_down.is_none() };
    }
    match store_front(sources, title_id) {
        Ok(Some(bytes)) => Found::Picture { bytes, again: unity_down.is_some() },
        // With XboxUnity down, the store not having it settles nothing.
        Ok(None) => unity_down.map_or(Found::Nothing, Found::Unreachable),
        Err(why) => Found::Unreachable(unity_down.unwrap_or(why)),
    }
}

fn marker(dir: &Path, title_id: u32, kind: &str) -> PathBuf {
    dir.join(format!("{title_id:08X}.{kind}"))
}

/// Whether `title_id` should be looked for, given whether it has a cover that
/// was downloaded earlier or none at all.
pub fn wanted(dir: &Path, title_id: u32, has_cover: bool) -> bool {
    if has_cover {
        marker(dir, title_id, RETRY).exists()
    } else {
        !marker(dir, title_id, NONE).exists()
    }
}

/// Forgets which covers could not be found, so that they are looked for
/// again.
pub fn forget_misses(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        if entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case(NONE)) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Saves what was found for `title_id`, and says where.
fn keep(dir: &Path, title_id: u32, found: &Found) -> std::io::Result<Option<PathBuf>> {
    match found {
        Found::Picture { bytes, again } => {
            if picture_type(bytes).is_none() {
                return Ok(None);
            }
            // Marked first, so that a run cut short here is taken up again.
            fs::create_dir_all(dir)?;
            if *again {
                fs::write(marker(dir, title_id, RETRY), b"")?;
            }
            let path = put(dir, &format!("{title_id:08X}"), bytes)?;
            if !*again {
                let _ = fs::remove_file(marker(dir, title_id, RETRY));
            }
            Ok(Some(path))
        }
        Found::Front { settled } => {
            if *settled {
                let _ = fs::remove_file(marker(dir, title_id, RETRY));
            }
            Ok(None)
        }
        Found::Nothing => {
            fs::write(marker(dir, title_id, NONE), b"")?;
            Ok(None)
        }
        Found::Unreachable(_) => Ok(None),
    }
}

/// Where a run saves to.
pub struct Folders {
    pub covers: PathBuf,
    pub details: PathBuf,
}

/// Whether there is a picture here already for `title_id`, or on its way.
fn has_picture(dir: &Path, title_id: u32) -> bool {
    ["jpg", "png"].iter().any(|kind| drive::exists(&marker(dir, title_id, kind)))
}

/// Whether a picture for `title_id` is still on its way to the drive.
pub fn on_the_way(dir: &Path, title_id: u32) -> bool {
    ["jpg", "png"].iter().any(|kind| drive::waiting(&marker(dir, title_id, kind)).is_some())
}

/// Keeps what was found, in its turn: a picture can be read from memory until
/// then. True when there is one, and where it will be.
fn keep_later(dir: &Path, title_id: u32, found: Found) -> Option<PathBuf> {
    let folder = dir.to_path_buf();
    match found {
        Found::Picture { bytes, again } => {
            let path = marker(dir, title_id, picture_type(&bytes)?);
            drive::file(path.clone(), bytes, move |bytes| keep(&folder, title_id, &Found::Picture { bytes: bytes.to_vec(), again }).map(drop));
            Some(path)
        }
        other => {
            drive::later(move || drop(keep(&folder, title_id, &other)));
            None
        }
    }
}

/// Does `work` for each of `items`, `AT_ONCE` at a time, until they are done
/// or `UNREACHABLE` in a row could not be reached, which `work` says by
/// returning false. True when it gave up. `worker` is run by each new thread.
fn together<T: Sync>(items: &[T], worker: fn(), work: impl Fn(&T) -> bool + Sync) -> bool {
    let (next, failures) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let gave_up = AtomicBool::new(false);
    let take = || {
        while !gave_up.load(Ordering::SeqCst) {
            let Some(item) = items.get(next.fetch_add(1, Ordering::SeqCst)) else { break };
            if work(item) {
                failures.store(0, Ordering::SeqCst);
            } else if failures.fetch_add(1, Ordering::SeqCst) + 1 >= UNREACHABLE {
                gave_up.store(true, Ordering::SeqCst);
            }
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..AT_ONCE.min(items.len()) {
            // Where no thread starts, the others do its share.
            let _ = std::thread::Builder::new().stack_size(256 << 10).spawn_scoped(scope, || {
                worker();
                take();
            });
        }
        take();
    });
    gave_up.load(Ordering::SeqCst)
}

fn run(sources: &Sources, folders: &Folders, wants: &[Want], wait: Duration, worker: fn(), send: &(dyn Fn(Event) + Sync)) {
    let dir = &folders.covers;
    let _ = fs::create_dir_all(dir);
    let store = details::Sources { catalog: sources.catalog.clone(), store: sources.store.clone() };
    let fronts: Vec<u32> = wants.iter().filter(|want| want.cover && !has_picture(dir, want.title_id)).map(|want| want.title_id).collect();
    let got = Mutex::new(Progress { fronts: !fronts.is_empty(), total: if fronts.is_empty() { wants.len() } else { fronts.len() }, ..Progress::default() });
    // Reports a change to how far the run has got.
    let report = |change: &dyn Fn(&mut Progress)| {
        let mut got = got.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut got);
        send(Event::Progress(*got));
    };
    report(&|_| {});
    // Set by the first answer: until then the console may still be getting
    // onto the network.
    let answered = AtomicBool::new(false);
    let patiently = |unreached: &dyn Fn() -> bool| {
        let mut tries = 0;
        while unreached() {
            if answered.load(Ordering::SeqCst) || tries == START_TRIES {
                return;
            }
            tries += 1;
            std::thread::sleep(wait);
        }
        answered.store(true, Ordering::SeqCst);
    };
    // Hands on what was found. True when it was a picture.
    let kept = |title_id: u32, found: Found, fetching: Duration| {
        let size = if let Found::Picture { bytes, .. } = &found { bytes.len() / 1024 } else { 0 };
        let Some(path) = keep_later(dir, title_id, found) else {
            return false;
        };
        send(Event::Note(format!("cover {title_id:08X}: {size} KB, fetched in {} ms", fetching.as_millis())));
        send(Event::Saved { title_id, path });
        true
    };
    let began = Instant::now();

    if !fronts.is_empty() {
        together(&fronts, worker, |&title_id| {
            let fetching = Instant::now();
            let front = Mutex::new(Ok(None));
            patiently(&|| {
                let found = store_front(sources, title_id);
                let unreached = found.is_err();
                *front.lock().unwrap_or_else(PoisonError::into_inner) = found;
                unreached
            });
            let front = front.into_inner().unwrap_or_else(PoisonError::into_inner);
            let reached = front.is_ok();
            let mut covers = 0;
            match front {
                // To be bettered with a wrap.
                Ok(Some(bytes)) => covers = usize::from(kept(title_id, Found::Picture { bytes, again: true }, fetching.elapsed())),
                Ok(None) => {}
                Err(why) => send(Event::Note(format!("front {title_id:08X}: {why}"))),
            }
            report(&|got| (got.covers, got.done) = (got.covers + covers, got.done + 1));
            reached
        });
        // The network has had its time to come up.
        answered.store(true, Ordering::SeqCst);
        send(Event::Note(format!("small fronts done after {} ms", began.elapsed().as_millis())));
        report(&|got| (got.fronts, got.done, got.total) = (false, 0, wants.len()));
    }

    let gave_up = together(wants, worker, |want| {
        let title_id = want.title_id;
        let mut reached = true;
        if want.cover {
            let have_front = has_picture(dir, title_id);
            let fetching = Instant::now();
            let found = Mutex::new(Found::Nothing);
            patiently(&|| {
                let new = fetch(sources, title_id, have_front);
                let unreached = matches!(new, Found::Unreachable(_));
                *found.lock().unwrap_or_else(PoisonError::into_inner) = new;
                unreached
            });
            let found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
            if let Found::Unreachable(why) = &found {
                reached = false;
                send(Event::Note(format!("cover {title_id:08X}: {why}")));
            }
            if found == Found::Nothing {
                send(Event::Note(format!("cover {title_id:08X}: none to be had")));
            }
            if kept(title_id, found, fetching.elapsed()) && !have_front {
                report(&|got| got.covers += 1);
            }
        }
        let mut screenshots = 0;
        if want.details {
            let fetching = Instant::now();
            let fetched = Mutex::new(Err(String::new()));
            patiently(&|| {
                let new = details::fetch(&store, &folders.details, title_id);
                let unreached = new.is_err();
                *fetched.lock().unwrap_or_else(PoisonError::into_inner) = new;
                unreached
            });
            match fetched.into_inner().unwrap_or_else(PoisonError::into_inner) {
                Ok((info, name)) => {
                    screenshots = usize::from(info.picture.is_some());
                    send(Event::Note(format!("details {title_id:08X}: fetched in {} ms", fetching.elapsed().as_millis())));
                    send(Event::Described { title_id, info, name });
                }
                Err(why) => {
                    reached = false;
                    send(Event::Note(format!("details {title_id:08X}: {why}")));
                }
            }
        }
        report(&|got| (got.screenshots, got.done) = (got.screenshots + screenshots, got.done + 1));
        reached
    });
    let got = *got.lock().unwrap_or_else(PoisonError::into_inner);
    send(Event::Note(format!("downloads done after {} ms", began.elapsed().as_millis())));
    send(Event::Done { got, offline: gave_up });
}

/// A run in the background.
pub struct Downloader {
    events: Receiver<Event>,
}

impl Downloader {
    /// Fetches what is in `wants` into `folders`, on a thread that runs
    /// `worker` first. `None` when no thread could be started.
    pub fn start(folders: Folders, wants: Vec<Want>, worker: fn()) -> Option<Self> {
        drive::start(worker);
        let (sender, events) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                worker();
                let send = |event| drop(sender.send(event));
                run(&Sources::default(), &folders, &wants, START_WAIT, worker, &send);
            })
            .ok()?;
        Some(Self { events })
    }

    pub fn poll(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];
    const SMALL: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 9];

    /// Answers each request by its path until the test ends.
    fn serve(answer: fn(&str, &str) -> (u16, Vec<u8>)) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let own = base.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut request = [0; 2048];
                let read = stream.read(&mut request).unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..read]).into_owned();
                let (status, body) = answer(text.split_whitespace().nth(1).unwrap_or(""), &own);
                let _ = write!(stream, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n", body.len());
                let _ = stream.write_all(&body);
            }
        });
        base
    }

    #[test]
    fn indie_games_have_their_box_art_elsewhere() {
        assert_eq!(front_address("http://s", 0x5855_0ea6), "http://s/content/xna/assets/58550EA6_World/xboxboxart.jpg");
        assert!(front_address("http://s", 0x5454_07e8).ends_with("d802545407e8/1033/boxartlg.jpg"));
    }

    #[test]
    fn reads_the_list_and_prefers_official_wraps() {
        let list = r#"[{"titleid":"1","official":false,"url":"http:\/\/a\/1","rating":"5","filesize":10},
            {"official":true,"url":"http:\/\/a\/2","rating":"0"},
            {"official":false,"url":"http:\/\/a\/3","rating":"9"}]"#;
        let urls = |list| wraps(list).into_iter().map(|wrap| wrap.url).collect::<Vec<_>>();
        assert_eq!(urls(list), ["http://a/2", "http://a/3", "http://a/1"]);
        // The same file twice is one cover.
        let twice = r#"[{"url":"a","filesize":"7","uploaddate":"2011-02-22 00:00:00","rating":null},{"url":"b","filesize":"7"}]"#;
        assert_eq!(wraps(twice), [Wrap { url: "a".into(), front: String::new(), official: false, rating: 0.0, year: "2011".into(), size: 7 }]);
        assert!(wraps("[]").is_empty());
        assert!(wraps("<html>\"oops").is_empty());
    }

    #[test]
    fn takes_the_wrap_then_the_store_front() {
        let base = serve(|path, own| match path {
            "/api/Covers/00000001" => (200, format!(r#"[{{"url":"{own}/wrap","official":true}}]"#).into_bytes()),
            "/wrap" => (200, JPEG.to_vec()),
            "/content/images/66acd000-77fe-1000-9115-d80200000001/1033/boxartlg.jpg" => (200, SMALL.to_vec()),
            "/api/Covers/00000002" => (200, b"[]".to_vec()),
            "/content/images/66acd000-77fe-1000-9115-d80200000002/1033/boxartlg.jpg" => (200, JPEG.to_vec()),
            "/api/Covers/00000003" => (503, Vec::new()),
            "/content/images/66acd000-77fe-1000-9115-d80200000003/1033/boxartlg.jpg" => (200, JPEG.to_vec()),
            "/api/Covers/00000004" => (200, b"[]".to_vec()),
            _ => (404, Vec::new()),
        });
        let sources = Sources { unity: base.clone(), store: base.clone(), catalog: base };
        let picture = |again| Found::Picture { bytes: JPEG.to_vec(), again };
        assert_eq!(fetch(&sources, 1, false), picture(false));
        assert_eq!(fetch(&sources, 2, false), picture(false));
        // A front taken while XboxUnity is down is to be bettered later.
        assert_eq!(fetch(&sources, 3, false), picture(true));
        assert_eq!(fetch(&sources, 4, false), Found::Nothing);
        // With a front here, only a wrap is wanted.
        assert_eq!(fetch(&sources, 1, true), picture(false));
        assert_eq!(fetch(&sources, 3, true), Found::Front { settled: false });
        assert_eq!(fetch(&sources, 4, true), Found::Front { settled: true });

        let dir = std::env::temp_dir().join(format!("flux-covers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let events = Mutex::new(Vec::new());
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        let wants = |ids: &[u32]| ids.iter().map(|&title_id| Want { title_id, cover: true, details: true }).collect::<Vec<_>>();
        run(&sources, &folders, &wants(&[1, 3, 4]), Duration::ZERO, || {}, &|event| events.lock().unwrap().push(event));
        let events = events.into_inner().unwrap();
        drive::settle();
        assert!(matches!(events.last(), Some(Event::Done { got: Progress { fronts: false, done: 3, total: 3, covers: 2, screenshots: 0 }, offline: false })));
        // Both fronts come before anything else, and one is then bettered.
        let saved: Vec<u32> = events.iter().filter_map(|event| if let Event::Saved { title_id, .. } = event { Some(*title_id) } else { None }).collect();
        assert_eq!(saved.len(), 3, "{saved:?}");
        assert!(saved[..2].contains(&1) && saved[..2].contains(&3) && saved[2] == 1, "{saved:?}");
        assert_eq!(fs::read(dir.join("00000001.jpg")).unwrap(), JPEG);
        // The catalogue's answer that it has nothing settles it.
        assert!(!details::wanted(&folders.details, 4));
        assert!(dir.join("00000001.jpg").exists());
        assert!(!wanted(&dir, 1, true) && wanted(&dir, 3, true));
        assert!(!wanted(&dir, 4, false));
        forget_misses(&dir);
        assert!(wanted(&dir, 4, false));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn asks_again_when_turned_away_as_busy() {
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let base = serve(|_, _| if ASKED.fetch_add(1, Ordering::SeqCst) == 0 { (503, Vec::new()) } else { (200, br#"[{"url":"a"}]"#.to_vec()) });
        assert_eq!(list(&base, 1).unwrap().len(), 1);
    }

    #[test]
    fn gives_up_when_nothing_answers() {
        // A port that nothing listens on.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let nothing = format!("http://{closed}");
        let sources = Sources { unity: nothing.clone(), store: nothing.clone(), catalog: nothing };
        let dir = std::env::temp_dir().join(format!("flux-offline-{}", std::process::id()));
        let events = Mutex::new(Vec::new());
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        let wants: Vec<Want> = (1..=5).map(|title_id| Want { title_id, cover: true, details: true }).collect();
        run(&sources, &folders, &wants, Duration::ZERO, || {}, &|event| events.lock().unwrap().push(event));
        assert!(matches!(events.lock().unwrap().last(), Some(Event::Done { got: Progress { covers: 0, .. }, offline: true })));
        assert!(details::wanted(&folders.details, 1), "an unreachable game is asked about again");
        assert!(wanted(&dir, 1, false), "an unreachable game is not marked as missing");
        let _ = fs::remove_dir_all(&dir);
    }
}
