//! Fetches what games are missing, in the background: covers into the
//! `Covers` folder beside the dashboard, and what each is about, with a
//! picture from it, into `Details`.
//!
//! First every game with no cover gets Microsoft's small store picture of its
//! front, which one request brings. Then each title has its whole wrap (back,
//! spine and front) from XboxUnity, its details and its screenshot. Where
//! XboxUnity has no wrap or does not answer, the front stays, and XboxUnity is
//! asked again another time if it was down. A few titles are fetched at once.
//!
//! The store's picture is kept too, in `Covers/Fronts`. A title id is shared by
//! a game's editions, so it says which wrap to take: the first whose front
//! looks like it. A wrap taken before that, of other art, is changed for one.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::details;
use crate::drive;
use crate::http;
use crate::launchbox;
use crate::theme::WRAP_SPINE;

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
/// Where, under the covers, the store's pictures of the fronts are kept.
pub const FRONTS: &str = "Fronts";
/// The share of a store picture's height that the banner at its top takes.
pub const STORE_BANNER: f32 = 38.0 / 300.0;

/// How long the store's picture of nothing is, a box that says Xbox LIVE, and
/// its sum: it comes where an id is known and has no picture.
pub const BLANK_LENGTH: usize = 7095;
const BLANK_SUM: u64 = 0x27af_342d_59d7_2428;

/// Whether this is that box.
pub fn blank(picture: &[u8]) -> bool {
    picture.len() == BLANK_LENGTH && picture.iter().fold(0xcbf2_9ce4_8422_2325u64, |sum, &byte| (sum ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3)) == BLANK_SUM
}
/// Wraps whose fronts are looked at for one like the store's.
const LOOKED_AT: usize = 8;
/// How alike two fronts are, at least, when they are of the same art. Scans of
/// it give 0.8 and more, other art 0.5 and less.
const ALIKE: f32 = 0.7;
/// Cells across and down that a front is compared by.
const CELLS: [usize; 2] = [12, 16];

/// Where the sources are, apart so that tests can stand in for them.
pub struct Sources {
    pub unity: String,
    pub store: String,
    pub catalog: String,
    /// Where LaunchBox keeps its pictures.
    pub scans: String,
}

impl Default for Sources {
    fn default() -> Self {
        let details = details::Sources::default();
        Self { unity: "http://xboxunity.net".into(), store: details.store, catalog: details.catalog,
            scans: launchbox::SERVER.to_string(),
        }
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
    /// What LaunchBox has of the game, for where the others have nothing.
    pub theirs: Option<&'static launchbox::Game>,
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
    /// The store's picture of a front has been saved.
    Front { path: PathBuf },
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
pub(crate) fn front_address(store: &str, title_id: u32) -> String {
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
        Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() && !blank(&picture.body) => Ok(Some(picture.body)),
        Ok(picture) if picture.status >= 500 => Err(format!("the store gave status {}", picture.status)),
        Ok(_) => Ok(None),
        Err(error) => Err(format!("the store: {error}")),
    }
}

/// The front of a cover, a whole wrap or the front alone, without its banner:
/// a few cells of colour, their average taken off and their length made one.
/// Two of these multiplied say how alike the pictures are, however bright each
/// scan is.
fn sketch(bytes: &[u8]) -> Option<Vec<f32>> {
    let image = xbox360_image::decode(bytes).ok()?;
    let (width, height) = (image.width().get() as usize, image.height().get() as usize);
    let pixels = image.pixels();
    sketch_of(width, height, |x, y| {
        let pixel = pixels[y * width + x];
        [pixel.red(), pixel.green(), pixel.blue()]
    })
}

fn sketch_of(width: usize, height: usize, pixel: impl Fn(usize, usize) -> [u8; 3]) -> Option<Vec<f32>> {
    let left = if width > height { (width as f32 * WRAP_SPINE[1]) as usize } else { 0 };
    let top = (height as f32 * STORE_BANNER) as usize;
    let (across, down) = (width - left, height - top);
    if across < CELLS[0] || down < CELLS[1] {
        return None;
    }
    let mut cells = Vec::with_capacity(CELLS[0] * CELLS[1] * 3);
    for row in 0..CELLS[1] {
        let rows = top + down * row / CELLS[1]..top + down * (row + 1) / CELLS[1];
        for column in 0..CELLS[0] {
            let columns = left + across * column / CELLS[0]..left + across * (column + 1) / CELLS[0];
            let mut sum = [0u32; 3];
            for y in rows.clone() {
                for x in columns.clone() {
                    for (total, channel) in sum.iter_mut().zip(pixel(x, y)) {
                        *total += u32::from(channel);
                    }
                }
            }
            let count = (rows.len() * columns.len()) as f32;
            cells.extend(sum.map(|total| total as f32 / count));
        }
    }
    let mean = cells.iter().sum::<f32>() / cells.len() as f32;
    cells.iter_mut().for_each(|cell| *cell -= mean);
    let length = cells.iter().map(|cell| cell * cell).sum::<f32>().sqrt();
    if length < 1.0 {
        return None;
    }
    cells.iter_mut().for_each(|cell| *cell /= length);
    Some(cells)
}

/// A [`sketch`] small enough to be kept with a picture that is loaded.
pub(crate) type Look = [i8; CELLS[0] * CELLS[1] * 3];

/// The [`Look`] of a picture `width` by `height`, its pixels given.
pub(crate) fn look_of(width: usize, height: usize, pixel: impl Fn(usize, usize) -> [u8; 3]) -> Option<Look> {
    let cells = sketch_of(width, height, pixel)?;
    // Few are past a fifth, so this spends the byte on the small ones.
    Some(std::array::from_fn(|at| (cells[at] * 600.0).round() as i8))
}

/// As [`ALIKE`], for two that can be swapped without it being seen: the same
/// printing, with no sticker or rating box of another country's.
const SAME_PRINTING: f32 = 0.85;

pub(crate) fn same_printing(a: &Look, b: &Look) -> bool {
    let product = |a: &Look, b: &Look| a.iter().zip(b).map(|(&a, &b)| i32::from(a) * i32::from(b)).sum::<i32>() as f32;
    product(a, b) >= SAME_PRINTING * (product(a, a) * product(b, b)).sqrt()
}

fn alike(a: &[f32], b: &[f32]) -> bool {
    a.iter().zip(b).map(|(a, b)| a * b).sum::<f32>() >= ALIKE
}

/// Which of `wraps` has a front like `official`, the store's picture.
fn matching(wraps: &[Wrap], official: &[u8]) -> Option<usize> {
    let official = sketch(official)?;
    wraps.iter().take(LOOKED_AT).position(|wrap| {
        http::get(&wrap.front, LIMIT).is_ok_and(|front| front.status == 200 && sketch(&front.body).is_some_and(|front| alike(&official, &front)))
    })
}

/// XboxUnity's best wrap: the first that looks like `official`, and else the
/// first of all. `None` when it has none.
fn best_wrap(sources: &Sources, title_id: u32, official: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
    let mut wraps = list(&sources.unity, title_id)?;
    if let Some(at) = official.and_then(|official| matching(&wraps, official)) {
        let wrap = wraps.remove(at);
        wraps.insert(0, wrap);
    }
    let mut failed = None;
    for wrap in wraps.iter().take(TRIES) {
        match http::get(&wrap.url, LIMIT) {
            Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => return Ok(Some(picture.body)),
            Ok(picture) => failed = Some(format!("XboxUnity gave status {}", picture.status)),
            Err(error) => failed = Some(format!("XboxUnity: {error}")),
        }
    }
    failed.map_or(Ok(None), Err)
}

/// What a cover that is here already is, beside the store's picture.
#[derive(Debug, PartialEq, Eq)]
enum Standing {
    /// One fetched earlier, of that art or with nothing closer to be had.
    Right,
    /// One fetched earlier, of other art: this instead.
    Instead(Vec<u8>),
    /// One the user put there.
    Theirs,
}

fn standing(sources: &Sources, title_id: u32, cover: &[u8], official: &[u8]) -> Result<Standing, String> {
    if cover == official {
        return Ok(Standing::Right);
    }
    let wraps = list(&sources.unity, title_id)?;
    // Only one that came from XboxUnity, going by its size, is to be changed.
    if !wraps.iter().any(|wrap| wrap.size == cover.len() as u64) {
        return Ok(Standing::Theirs);
    }
    let Some(wanted) = sketch(official) else { return Ok(Standing::Right) };
    if sketch(cover).is_some_and(|cover| alike(&wanted, &cover)) {
        return Ok(Standing::Right);
    }
    let Some(at) = matching(&wraps, official) else { return Ok(Standing::Right) };
    match http::get(&wraps[at].url, LIMIT) {
        Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => Ok(Standing::Instead(picture.body)),
        Ok(picture) => Err(format!("XboxUnity gave status {}", picture.status)),
        Err(error) => Err(format!("XboxUnity: {error}")),
    }
}

/// Looks for the cover of `title_id`. With `have_front` there is a front here
/// already, so only a wrap will do. `official` is the store's picture, where
/// it has been fetched.
pub fn fetch(sources: &Sources, title_id: u32, have_front: bool, official: Option<&[u8]>) -> Found {
    let unity_down = match best_wrap(sources, title_id, official) {
        Ok(Some(bytes)) => return Found::Picture { bytes, again: false },
        Ok(None) => None,
        Err(why) => Some(why),
    };
    if have_front {
        return Found::Front { settled: unity_down.is_none() };
    }
    match official.map_or_else(|| store_front(sources, title_id), |bytes| Ok(Some(bytes.to_vec()))) {
        Ok(Some(bytes)) => Found::Picture { bytes, again: unity_down.is_some() },
        // With XboxUnity down, the store not having it settles nothing.
        Ok(None) => unity_down.map_or(Found::Nothing, Found::Unreachable),
        Err(why) => Found::Unreachable(unity_down.unwrap_or(why)),
    }
}

/// Where one of LaunchBox's pictures of a game is.
fn scan(sources: &Sources, number: Option<u32>) -> Option<String> {
    number.and_then(launchbox::file).map(|file| format!("{}/{file}", sources.scans))
}

/// The front of the box as LaunchBox has it, for a game no one else has one of.
fn scanned(url: &str) -> Found {
    match http::get(url, LIMIT) {
        Ok(picture) if picture.status == 200 && picture_type(&picture.body).is_some() => Found::Picture { bytes: picture.body, again: false },
        Ok(picture) if picture.status >= 500 => Found::Unreachable(format!("LaunchBox gave status {}", picture.status)),
        Ok(_) => Found::Nothing,
        Err(error) => Found::Unreachable(format!("LaunchBox: {error}")),
    }
}

fn marker(dir: &Path, title_id: u32, kind: &str) -> PathBuf {
    dir.join(format!("{title_id:08X}.{kind}"))
}

/// The store's picture kept for the game whose downloaded cover is at `cover`;
/// `None` for a cover from anywhere else, which is shown as it is.
pub fn front_of(cover: &Path, title_id: u32) -> Option<PathBuf> {
    let folder = cover.parent()?;
    let stem = format!("{title_id:08X}");
    let fetched = folder.file_name()?.eq_ignore_ascii_case("Covers") && cover.file_stem()?.eq_ignore_ascii_case(&stem);
    fetched.then(|| marker(&folder.join(FRONTS), title_id, "jpg"))
}

/// Whether the store's picture is here, or is known not to be wanted: there is
/// none, or the cover is the user's own.
fn front_settled(dir: &Path, title_id: u32) -> bool {
    let fronts = dir.join(FRONTS);
    ["jpg", NONE].iter().any(|kind| drive::exists(&marker(&fronts, title_id, kind)))
}

/// Whether `title_id` should be looked for, given whether it has a cover that
/// was downloaded earlier or none at all.
pub fn wanted(dir: &Path, title_id: u32, has_cover: bool) -> bool {
    if has_cover {
        marker(dir, title_id, RETRY).exists() || !front_settled(dir, title_id)
    } else {
        !marker(dir, title_id, NONE).exists()
    }
}

/// Forgets which covers could not be found, so that they are looked for
/// again.
pub fn forget_misses(dir: &Path) {
    for folder in [dir.to_path_buf(), dir.join(FRONTS)] {
        let Ok(entries) = fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            if entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case(NONE)) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

/// Keeps the store's picture, in its turn, and says where it will be.
fn keep_front(dir: &Path, title_id: u32, bytes: &[u8]) -> Option<PathBuf> {
    let folder = dir.join(FRONTS);
    // Looked for by this name, so only the store's usual kind of picture is kept.
    if picture_type(bytes) != Some("jpg") {
        return None;
    }
    let path = marker(&folder, title_id, "jpg");
    drive::file(path.clone(), bytes.to_vec(), move |bytes| put(&folder, &format!("{title_id:08X}"), bytes).map(drop));
    Some(path)
}

/// Notes that no store picture is to be looked for.
fn no_front(dir: &Path, title_id: u32) {
    let fronts = dir.join(FRONTS);
    drive::later(move || {
        let _ = fs::create_dir_all(&fronts);
        let _ = fs::write(marker(&fronts, title_id, NONE), b"");
    });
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
                Ok(Some(bytes)) => {
                    if let Some(path) = keep_front(dir, title_id, &bytes) {
                        send(Event::Front { path });
                    }
                    covers = usize::from(kept(title_id, Found::Picture { bytes, again: true }, fetching.elapsed()));
                }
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
            // The store's picture says which of the title's editions this is.
            let held = drive::read(&marker(&dir.join(FRONTS), title_id, "jpg")).ok();
            let mut new_front = None;
            if held.is_none() && !front_settled(dir, title_id) {
                let answer = Mutex::new(Ok(None));
                patiently(&|| {
                    let new = store_front(sources, title_id);
                    let unreached = new.is_err();
                    *answer.lock().unwrap_or_else(PoisonError::into_inner) = new;
                    unreached
                });
                match answer.into_inner().unwrap_or_else(PoisonError::into_inner) {
                    Ok(Some(bytes)) => new_front = Some(bytes),
                    Ok(None) => no_front(dir, title_id),
                    Err(why) => send(Event::Note(format!("front {title_id:08X}: {why}"))),
                }
            }
            let official = held.as_ref().map(|bytes| bytes.as_slice()).or(new_front.as_deref());
            let mut theirs = false;
            // A front kept just now is to be bettered, though the drive may
            // not have its mark yet.
            if !have_front || fronts.contains(&title_id) || drive::exists(&marker(dir, title_id, RETRY)) {
                let found = Mutex::new(Found::Nothing);
                patiently(&|| {
                    let new = fetch(sources, title_id, have_front, official);
                    let unreached = matches!(new, Found::Unreachable(_));
                    *found.lock().unwrap_or_else(PoisonError::into_inner) = new;
                    unreached
                });
                let mut found = found.into_inner().unwrap_or_else(PoisonError::into_inner);
                if found == Found::Nothing
                    && let Some(url) = scan(sources, want.theirs.and_then(|theirs| theirs.front))
                {
                    found = scanned(&url);
                }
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
            } else if let Some(official) = new_front.as_deref() {
                // A cover from before the store's picture was kept.
                let cover = ["jpg", "png"].iter().find_map(|kind| drive::read(&marker(dir, title_id, kind)).ok());
                match cover.map(|cover| standing(sources, title_id, &cover, official)) {
                    Some(Ok(Standing::Instead(bytes))) => {
                        send(Event::Note(format!("cover {title_id:08X}: changed for one like the store's")));
                        kept(title_id, Found::Picture { bytes, again: false }, fetching.elapsed());
                    }
                    Some(Ok(Standing::Theirs)) => {
                        theirs = true;
                        no_front(dir, title_id);
                    }
                    Some(Ok(Standing::Right)) | None => {}
                    // To be looked at again another time.
                    Some(Err(why)) => {
                        theirs = true;
                        reached = false;
                        send(Event::Note(format!("cover {title_id:08X}: {why}")));
                    }
                }
            }
            if !theirs
                && let Some(path) = new_front.and_then(|bytes| keep_front(dir, title_id, &bytes))
            {
                send(Event::Front { path });
            }
        }
        let mut screenshots = 0;
        if want.details {
            let fetching = Instant::now();
            let fetched = Mutex::new(Err(String::new()));
            let spare = scan(sources, want.theirs.and_then(|theirs| theirs.back.or_else(|| theirs.shots().first().copied())));
            patiently(&|| {
                let new = details::fetch(&store, &folders.details, title_id, spare.as_deref());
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

    /// A game no one else has a cover or a picture of has LaunchBox's.
    #[test]
    fn a_game_the_others_lack_has_launchbox_s_pictures() {
        let base = serve(|path, _| {
            let theirs = launchbox::game(None, "Halo 3").expect("in the table");
            let is = |number: Option<u32>| number.and_then(launchbox::file).is_some_and(|file| path.trim_start_matches('/') == file);
            match path {
                "/api/Covers/00000009" => (200, b"[]".to_vec()),
                _ if is(theirs.front) => (200, JPEG.to_vec()),
                _ if is(theirs.back) => (200, SMALL.to_vec()),
                _ => (404, Vec::new()),
            }
        });
        let theirs = launchbox::game(None, "Halo 3").expect("in the table");
        let sources = Sources { unity: base.clone(), store: base.clone(), scans: base.clone(), catalog: base };
        let dir = std::env::temp_dir().join(format!("flux-scans-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        run(&sources, &folders, &[Want { title_id: 9, cover: true, details: true, theirs: Some(theirs) }], Duration::ZERO, || {}, &|_| {});
        drive::settle();
        assert_eq!(fs::read(dir.join("00000009.jpg")).unwrap(), JPEG);
        assert_eq!(fs::read(details::picture(&folders.details, 9).unwrap()).unwrap(), SMALL);
        let _ = fs::remove_dir_all(&dir);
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
        let sources = Sources { unity: base.clone(), store: base.clone(), scans: base.clone(), catalog: base };
        let picture = |again| Found::Picture { bytes: JPEG.to_vec(), again };
        assert_eq!(fetch(&sources, 1, false, None), picture(false));
        assert_eq!(fetch(&sources, 2, false, None), picture(false));
        // A front taken while XboxUnity is down is to be bettered later.
        assert_eq!(fetch(&sources, 3, false, None), picture(true));
        assert_eq!(fetch(&sources, 4, false, None), Found::Nothing);
        // With a front here, only a wrap is wanted.
        assert_eq!(fetch(&sources, 1, true, None), picture(false));
        assert_eq!(fetch(&sources, 3, true, None), Found::Front { settled: false });
        assert_eq!(fetch(&sources, 4, true, None), Found::Front { settled: true });

        let dir = std::env::temp_dir().join(format!("flux-covers-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let events = Mutex::new(Vec::new());
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        let wants = |ids: &[u32]| ids.iter().map(|&title_id| Want { title_id, cover: true, details: true, theirs: None }).collect::<Vec<_>>();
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
        // The store's picture is kept beside the wrap that bettered it.
        assert_eq!(fs::read(dir.join(FRONTS).join("00000001.jpg")).unwrap(), SMALL);
        assert!(!wanted(&dir, 4, false));
        forget_misses(&dir);
        assert!(wanted(&dir, 4, false));
        let _ = fs::remove_dir_all(&dir);
    }

    /// A PNG of the colour `of` gives for each place, from 0 to 1 each way.
    fn png(width: u32, height: u32, of: impl Fn(f32, f32) -> [u8; 3]) -> Vec<u8> {
        let mut rows = Vec::new();
        for y in 0..height {
            rows.push(0);
            for x in 0..width {
                rows.extend(of(x as f32 / width as f32, y as f32 / height as f32));
            }
        }
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let header = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 2, 0, 0, 0]].concat();
        for (name, data) in [(b"IHDR", header), (b"IDAT", miniz_oxide::deflate::compress_to_vec_zlib(&rows, 1)), (b"IEND", Vec::new())] {
            out.extend((data.len() as u32).to_be_bytes());
            let body = [&name[..], &data].concat();
            let crc = !body.iter().fold(!0u32, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |c, _| (c >> 1) ^ (0xedb8_8320 & 0u32.wrapping_sub(c & 1))));
            out.extend(body);
            out.extend(crc.to_be_bytes());
        }
        out
    }

    /// The art of an edition: two of them look nothing alike.
    fn art(edition: u32, x: f32, y: f32) -> [u8; 3] {
        let lit = if edition == 0 { (x * 3.0) as u32 % 2 == 0 && y < 0.6 } else { y > 0.5 || x > 0.7 };
        if lit { [200, 40, 30] } else { [20, 20, 25] }
    }

    fn banner(y: f32) -> bool {
        y < STORE_BANNER
    }

    /// The front alone, and a whole wrap with it on the right.
    fn front(edition: u32, width: u32) -> Vec<u8> {
        png(width, 300, |x, y| if banner(y) { [240, 240, 240] } else { art(edition, x, (y - STORE_BANNER) / (1.0 - STORE_BANNER)) })
    }

    fn wrap(edition: u32) -> Vec<u8> {
        png(450, 300, |x, y| match (x - WRAP_SPINE[1]) / (1.0 - WRAP_SPINE[1]) {
            x if x < 0.0 => [90, 90, 90],
            _ if banner(y) => [240, 240, 240],
            x => art(edition, x, (y - STORE_BANNER) / (1.0 - STORE_BANNER)),
        })
    }

    #[test]
    fn takes_the_edition_the_store_shows() {
        // The other edition is listed first, as Red Dead Redemption's is.
        let base = serve(|path, own| match path {
            "/api/Covers/00000001" => {
                let one = |edition: u32| format!(r#"{{"url":"{own}/wrap{edition}","front":"{own}/front{edition}","official":true,"filesize":{}}}"#, wrap(edition).len());
                (200, format!("[{},{}]", one(1), one(0)).into_bytes())
            }
            "/wrap0" => (200, wrap(0)),
            "/wrap1" => (200, wrap(1)),
            "/front0" => (200, front(0, 220)),
            "/front1" => (200, front(1, 220)),
            _ => (404, Vec::new()),
        });
        let sources = Sources { unity: base.clone(), store: base.clone(), scans: base.clone(), catalog: base };
        let official = front(0, 219);
        assert_eq!(fetch(&sources, 1, false, Some(&official)), Found::Picture { bytes: wrap(0), again: false });
        assert_eq!(fetch(&sources, 1, false, None), Found::Picture { bytes: wrap(1), again: false });
        // A cover fetched before is changed if it is the other edition's.
        assert_eq!(standing(&sources, 1, &wrap(1), &official), Ok(Standing::Instead(wrap(0))));
        assert_eq!(standing(&sources, 1, &wrap(0), &official), Ok(Standing::Right));
        assert_eq!(standing(&sources, 1, &official, &official), Ok(Standing::Right));
        // One that did not come from XboxUnity is the user's.
        assert_eq!(standing(&sources, 1, &front(1, 200), &official), Ok(Standing::Theirs));
    }

    #[test]
    fn only_downloaded_covers_have_a_store_picture() {
        let home = Path::new("flux");
        let kept = home.join("Covers").join(FRONTS).join("545408A7.jpg");
        assert_eq!(front_of(&home.join("Covers").join("545408A7.png"), 0x5454_08a7), Some(kept));
        // One picked by hand, one named for its game, one in the game's folder.
        assert_eq!(front_of(&home.join("Covers").join("Chosen").join("545408A7.jpg"), 0x5454_08a7), None);
        assert_eq!(front_of(&home.join("Covers").join("Cinder Run.jpg"), 0x5454_08a7), None);
        assert_eq!(front_of(&home.join("Games").join("cover.jpg"), 0x5454_08a7), None);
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
        let sources = Sources { unity: nothing.clone(), store: nothing.clone(), scans: nothing.clone(), catalog: nothing };
        let dir = std::env::temp_dir().join(format!("flux-offline-{}", std::process::id()));
        let events = Mutex::new(Vec::new());
        let folders = Folders { covers: dir.clone(), details: dir.join("details") };
        let wants: Vec<Want> = (1..=5).map(|title_id| Want { title_id, cover: true, details: true, theirs: None }).collect();
        run(&sources, &folders, &wants, Duration::ZERO, || {}, &|event| events.lock().unwrap().push(event));
        assert!(matches!(events.lock().unwrap().last(), Some(Event::Done { got: Progress { covers: 0, .. }, offline: true })));
        assert!(details::wanted(&folders.details, 1), "an unreachable game is asked about again");
        assert!(wanted(&dir, 1, false), "an unreachable game is not marked as missing");
        let _ = fs::remove_dir_all(&dir);
    }
}
