//! Fetches what games are missing, in the background: covers into the
//! `Covers` folder beside the dashboard, and what each is about, with a
//! picture from it, into `Details`.
//!
//! XboxUnity has whole wraps (back, spine and front) and is asked first. When
//! it has none or does not answer, Microsoft's store picture of the front is
//! taken instead, and XboxUnity is asked again another time if it was down.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use crate::details;
use crate::http;

/// The most a cover or a list of covers may weigh.
const LIMIT: usize = 4 << 20;
/// Wraps tried from one list before giving up on it.
const TRIES: usize = 3;
/// Games in a row that could not be reached before the run is given up.
const UNREACHABLE: u32 = 3;
/// How long the console's network may take to come up, in steps.
const START_TRIES: u32 = 4;
const START_WAIT: Duration = Duration::from_secs(4);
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
fn picture_type(bytes: &[u8]) -> Option<&'static str> {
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
pub(crate) fn objects(mut text: &str) -> Vec<Vec<(String, String)>> {
    let mut list = Vec::new();
    let mut fields = Vec::new();
    let mut key: Option<String> = None;
    let mut value_next = false;
    while let Some(c) = text.chars().next() {
        text = &text[c.len_utf8()..];
        match c {
            '{' => fields = Vec::new(),
            '}' => list.push(std::mem::take(&mut fields)),
            ':' => value_next = true,
            ',' => value_next = false,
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

/// The addresses of the wraps in XboxUnity's list, the best first: official
/// ones, then by rating.
fn wraps(list: &str) -> Vec<String> {
    let mut found: Vec<(bool, f32, String)> = objects(list)
        .into_iter()
        .filter_map(|fields| {
            let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
            let rating = field("rating").and_then(|v| v.parse().ok()).unwrap_or(0.0);
            Some((field("official") == Some("true"), rating, field("url")?.to_string()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.total_cmp(&a.1)));
    found.into_iter().map(|entry| entry.2).collect()
}

/// Looks for the cover of `title_id`.
pub fn fetch(sources: &Sources, title_id: u32) -> Found {
    let mut unity_down = None;
    match http::get(&format!("{}/api/Covers/{title_id:08X}", sources.unity), LIMIT) {
        Ok(list) if list.status == 200 => {
            for url in wraps(&String::from_utf8_lossy(&list.body)).iter().take(TRIES) {
                match http::get(url, LIMIT) {
                    Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => {
                        return Found::Picture { bytes: picture.body, again: false };
                    }
                    Ok(picture) => unity_down = Some(format!("XboxUnity gave status {}", picture.status)),
                    Err(error) => unity_down = Some(format!("XboxUnity: {error}")),
                }
            }
        }
        Ok(list) => unity_down = Some(format!("XboxUnity gave status {}", list.status)),
        Err(error) => unity_down = Some(format!("XboxUnity: {error}")),
    }

    let front = format!("{}/content/images/66acd000-77fe-1000-9115-d802{title_id:08x}/1033/boxartlg.jpg", sources.store);
    match http::get(&front, LIMIT) {
        Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => {
            Found::Picture { bytes: picture.body, again: unity_down.is_some() }
        }
        // With XboxUnity down, the store not having it settles nothing.
        Ok(picture) => match unity_down {
            Some(why) => Found::Unreachable(why),
            None if picture.status >= 500 => Found::Unreachable(format!("the store gave status {}", picture.status)),
            None => Found::Nothing,
        },
        Err(error) => Found::Unreachable(format!("the store: {error}")),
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
            let Some(kind) = picture_type(bytes) else { return Ok(None) };
            let path = dir.join(format!("{title_id:08X}.{kind}"));
            // Put in place whole: a game may be started while this runs.
            let part = dir.join(format!("{title_id:08X}.part"));
            fs::write(&part, bytes)?;
            fs::rename(&part, &path)?;
            if *again {
                fs::write(marker(dir, title_id, RETRY), b"")?;
            } else {
                let _ = fs::remove_file(marker(dir, title_id, RETRY));
            }
            Ok(Some(path))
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

fn run(sources: &Sources, folders: &Folders, wants: &[Want], wait: Duration, send: &dyn Fn(Event)) {
    let dir = &folders.covers;
    let _ = fs::create_dir_all(dir);
    let store = details::Sources { catalog: sources.catalog.clone(), store: sources.store.clone() };
    let mut got = Progress { total: wants.len(), ..Progress::default() };
    let (mut failures, mut start_tries) = (0, 0);
    let mut answered = false;
    send(Event::Progress(got));
    for &want in wants {
        let title_id = want.title_id;
        let mut unreached = false;
        if want.cover {
            let found = loop {
                let found = fetch(sources, title_id);
                // The console may still be getting onto the network.
                if matches!(found, Found::Unreachable(_)) && !answered && start_tries < START_TRIES {
                    start_tries += 1;
                    std::thread::sleep(wait);
                    continue;
                }
                break found;
            };
            match &found {
                Found::Unreachable(why) => {
                    unreached = true;
                    send(Event::Note(format!("cover {title_id:08X}: {why}")));
                }
                _ => answered = true,
            }
            match keep(dir, title_id, &found) {
                Ok(Some(path)) => {
                    got.covers += 1;
                    send(Event::Note(format!("cover {title_id:08X}: saved")));
                    send(Event::Saved { title_id, path });
                }
                Ok(None) if found == Found::Nothing => send(Event::Note(format!("cover {title_id:08X}: none to be had"))),
                Ok(None) => {}
                Err(error) => send(Event::Note(format!("cover {title_id:08X}: could not be saved: {error}"))),
            }
        }
        if want.details {
            let fetched = loop {
                let fetched = details::fetch(&store, &folders.details, title_id);
                if fetched.is_err() && !answered && start_tries < START_TRIES {
                    start_tries += 1;
                    std::thread::sleep(wait);
                    continue;
                }
                break fetched;
            };
            match fetched {
                Ok((info, name)) => {
                    answered = true;
                    got.screenshots += usize::from(info.picture.is_some());
                    send(Event::Described { title_id, info, name });
                }
                Err(why) => {
                    unreached = true;
                    send(Event::Note(format!("details {title_id:08X}: {why}")));
                }
            }
        }
        if unreached {
            failures += 1;
            if failures >= UNREACHABLE {
                send(Event::Done { got, offline: true });
                return;
            }
        } else {
            failures = 0;
        }
        got.done += 1;
        send(Event::Progress(got));
    }
    send(Event::Done { got, offline: false });
}

/// A run in the background.
pub struct Downloader {
    events: Receiver<Event>,
}

impl Downloader {
    /// Fetches what is in `wants` into `folders`, on a thread that runs
    /// `worker` first. `None` when no thread could be started.
    pub fn start(folders: Folders, wants: Vec<Want>, worker: fn()) -> Option<Self> {
        let (sender, events) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                worker();
                let send = |event| drop(sender.send(event));
                run(&Sources::default(), &folders, &wants, START_WAIT, &send);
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
    use std::cell::RefCell;
    use std::io::{Read, Write};
    use std::net::TcpListener;

    const JPEG: &[u8] = &[0xff, 0xd8, 0xff, 0xe0, 1, 2, 3];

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
    fn reads_the_list_and_prefers_official_wraps() {
        let list = r#"[{"titleid":"1","official":false,"url":"http:\/\/a\/1","rating":"5","filesize":10},
            {"official":true,"url":"http:\/\/a\/2","rating":"0"},
            {"official":false,"url":"http:\/\/a\/3","rating":"9"}]"#;
        assert_eq!(wraps(list), ["http://a/2", "http://a/3", "http://a/1"]);
        assert!(wraps("[]").is_empty());
        assert!(wraps("<html>\"oops").is_empty());
    }

    #[test]
    fn takes_the_wrap_then_the_store_front() {
        let base = serve(|path, own| match path {
            "/api/Covers/00000001" => (200, format!(r#"[{{"url":"{own}/wrap","official":true}}]"#).into_bytes()),
            "/wrap" => (200, JPEG.to_vec()),
            "/api/Covers/00000002" => (200, b"[]".to_vec()),
            "/content/images/66acd000-77fe-1000-9115-d80200000002/1033/boxartlg.jpg" => (200, JPEG.to_vec()),
            "/api/Covers/00000003" => (503, Vec::new()),
            "/content/images/66acd000-77fe-1000-9115-d80200000003/1033/boxartlg.jpg" => (200, JPEG.to_vec()),
            "/api/Covers/00000004" => (200, b"[]".to_vec()),
            _ => (404, Vec::new()),
        });
        let sources = Sources { unity: base.clone(), store: base.clone(), catalog: base };
        let picture = |again| Found::Picture { bytes: JPEG.to_vec(), again };
        assert_eq!(fetch(&sources, 1), picture(false));
        assert_eq!(fetch(&sources, 2), picture(false));
        // A front taken while XboxUnity is down is to be bettered later.
        assert_eq!(fetch(&sources, 3), picture(true));
        assert_eq!(fetch(&sources, 4), Found::Nothing);

        let dir = std::env::temp_dir().join(format!("flux-covers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let events = RefCell::new(Vec::new());
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        let wants = |ids: &[u32]| ids.iter().map(|&title_id| Want { title_id, cover: true, details: true }).collect::<Vec<_>>();
        run(&sources, &folders, &wants(&[1, 3, 4]), Duration::ZERO, &|event| events.borrow_mut().push(event));
        assert!(matches!(events.borrow().last(), Some(Event::Done { got: Progress { done: 3, total: 3, covers: 2, screenshots: 0 }, offline: false })));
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
    fn gives_up_when_nothing_answers() {
        // A port that nothing listens on.
        let closed = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let nothing = format!("http://{closed}");
        let sources = Sources { unity: nothing.clone(), store: nothing.clone(), catalog: nothing };
        let dir = std::env::temp_dir().join(format!("flux-offline-{}", std::process::id()));
        let events = RefCell::new(Vec::new());
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        let wants: Vec<Want> = (1..=5).map(|title_id| Want { title_id, cover: true, details: true }).collect();
        run(&sources, &folders, &wants, Duration::ZERO, &|event| events.borrow_mut().push(event));
        assert!(matches!(events.borrow().last(), Some(Event::Done { got: Progress { covers: 0, .. }, offline: true })));
        assert!(details::wanted(&folders.details, 1), "an unreachable game is asked about again");
        assert!(wanted(&dir, 1, false), "an unreachable game is not marked as missing");
        let _ = fs::remove_dir_all(&dir);
    }
}
