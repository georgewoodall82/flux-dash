//! Title updates: the ones on this console, which of them is in use, and more
//! from XboxUnity.
//!
//! The console takes an update from one of two places, by how its file is
//! named: `TU_…` from the hard drive's `Cache` folder, anything else from the
//! title's `Content\…\000B0000`. One that is not in use waits in a
//! `TitleUpdates` folder, so that nothing is ever lost by choosing another: on
//! whichever drive was picked for downloads, or beside the dashboard.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use crate::covers::objects;
use crate::covers;
use crate::http;
use crate::library::read_start;

/// The most an update may weigh, and how long it may take to arrive.
const LIMIT: usize = 96 << 20;
const PATIENCE: Duration = Duration::from_secs(600);
const LIST_LIMIT: usize = 1 << 20;
/// The longest name a file on the console's drives can have.
const NAME_LIMIT: usize = 42;
/// How much of an update is copied at a time: the drives are slow at small
/// pieces.
const PIECE: usize = 256 << 10;

/// An update XboxUnity has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub file: String,
    pub name: String,
    pub version: u32,
    /// The pressing of the game it is for.
    pub media_id: u32,
    pub size: u64,
    pub url: String,
}

/// An update that is on the console.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub file: String,
    pub name: String,
    /// Whether the console takes it when the game starts.
    pub in_use: bool,
    pub at: PathBuf,
}

/// Where one title's updates are kept.
#[derive(Clone, Debug)]
pub struct Places {
    pub title_id: u32,
    /// Where those downloaded and those taken out of use wait.
    pub store: PathBuf,
    /// Where others may be waiting, from when another drive was picked.
    pub others: Vec<PathBuf>,
    pub cache: PathBuf,
    pub content: PathBuf,
}

impl Places {
    /// `drive` is the one the console takes updates from. `stores` are the
    /// folders updates may wait in, the first of them the one picked.
    pub fn new(stores: &[PathBuf], drive: &Path, title_id: u32) -> Self {
        let title = format!("{title_id:08X}");
        let mut waiting = stores.iter().map(|store| store.join(&title));
        Self {
            title_id,
            store: waiting.next().unwrap_or_default(),
            others: waiting.collect(),
            cache: drive.join("Cache"),
            content: drive.join("Content").join("0000000000000000").join(title).join("000B0000"),
        }
    }

    /// Where the console looks for the update in `file`.
    fn taken_from(&self, file: &str) -> PathBuf {
        if file.starts_with("TU_") { self.cache.join(file) } else { self.content.join(file) }
    }
}

/// Whether `name` is a plain file name the console can keep.
fn safe(name: &str) -> bool {
    !name.is_empty() && name.len() <= NAME_LIMIT && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || "._- ".contains(c))
}

/// The title a package is for, if the file is one.
fn package_title_id(path: &Path) -> Option<u32> {
    let start = read_start(path, 0x364)?;
    matches!(start.get(..4)?, b"CON " | b"LIVE" | b"PIRS").then_some(())?;
    Some(u32::from_be_bytes(start.get(0x360..0x364)?.try_into().ok()?))
}

/// What XboxUnity calls the updates downloaded to `store`, by file.
fn names(store: &Path) -> Vec<(String, String)> {
    let text = fs::read_to_string(store.join("names.txt")).unwrap_or_default();
    text.lines().filter_map(|line| line.split_once('=')).map(|(file, name)| (file.to_string(), name.to_string())).collect()
}

fn files(folder: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    fs::read_dir(folder)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        // What a power cut left half written is no update.
        .filter(|entry| !entry.file_name().to_string_lossy().ends_with(".part"))
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path()))
}

/// The updates on the console for one title.
pub fn held(places: &Places) -> Vec<Held> {
    let stores = || std::iter::once(&places.store).chain(&places.others);
    let names: Vec<_> = stores().flat_map(|store| names(store)).collect();
    let mut found = Vec::new();
    let mut add = |file: String, at: PathBuf, in_use: bool| {
        if found.iter().any(|held: &Held| held.file == file) {
            return;
        }
        let name = names.iter().find(|(known, _)| *known == file).map_or_else(|| file.clone(), |(_, name)| name.clone());
        found.push(Held { file, name, in_use, at });
    };
    // Every file there is an update of this title's.
    for (file, at) in files(&places.content) {
        add(file, at, true);
    }
    // The cache holds every title's, told apart by what is inside.
    for (file, at) in files(&places.cache) {
        if file.starts_with("TU_") && package_title_id(&at) == Some(places.title_id) {
            add(file, at, true);
        }
    }
    for (file, at) in stores().flat_map(|store| files(store)) {
        if package_title_id(&at).is_some() {
            add(file, at, false);
        }
    }
    found.sort_by(|a, b| a.name.cmp(&b.name));
    found
}

/// Moves a file, across drives too. The original goes only once the copy is
/// whole.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    let part = to.with_file_name("moving.part");
    let copied = (|| {
        let mut input = fs::File::open(from)?;
        let mut output = fs::File::create(&part)?;
        let mut piece = vec![0; PIECE];
        let mut written = 0;
        loop {
            let read = input.read(&mut piece)?;
            if read == 0 {
                break;
            }
            output.write_all(&piece[..read])?;
            written += read as u64;
        }
        output.sync_all()?;
        if written != fs::metadata(from)?.len() {
            return Err(io::Error::other("the copy came out short"));
        }
        fs::rename(&part, to)
    })();
    if let Err(error) = copied {
        let _ = fs::remove_file(part);
        return Err(error);
    }
    fs::remove_file(from)
}

/// Has the console take `file` and no other, or none at all.
pub fn choose(places: &Places, file: Option<&str>) -> io::Result<()> {
    let held = held(places);
    for other in held.iter().filter(|held| held.in_use && Some(held.file.as_str()) != file) {
        move_file(&other.at, &places.store.join(&other.file))?;
    }
    if let Some(chosen) = held.iter().find(|held| !held.in_use && Some(held.file.as_str()) == file) {
        move_file(&chosen.at, &places.taken_from(&chosen.file))?;
    }
    Ok(())
}

/// Removes the update in `file` from the console: every copy of it that is
/// listed, in use or waiting.
pub fn delete(places: &Places, file: &str) -> io::Result<()> {
    while let Some(found) = held(places).into_iter().find(|held| held.file == file) {
        fs::remove_file(found.at)?;
    }
    Ok(())
}

/// The updates in XboxUnity's list, the newest first.
pub fn offers(list: &str) -> Vec<Offer> {
    let mut found: Vec<Offer> = objects(list)
        .into_iter()
        .filter_map(|fields| {
            let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
            let offer = Offer {
                file: field("filename")?.to_string(),
                name: match field("version").and_then(|v| v.parse::<u32>().ok()) {
                    Some(version) => format!("Title Update {version}"),
                    None => "Title Update".to_string(),
                },
                version: field("version").and_then(|v| v.parse().ok()).unwrap_or(0),
                media_id: field("mediaid").and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0),
                size: field("filesize").and_then(|v| v.parse().ok()).unwrap_or(0),
                url: field("url")?.to_string(),
            };
            (safe(&offer.file) && offer.url.starts_with("http://")).then_some(offer)
        })
        .collect();
    found.sort_by(|a, b| b.version.cmp(&a.version).then(a.media_id.cmp(&b.media_id)));
    found
}

/// Saves an update that was offered among those waiting.
fn keep(places: &Places, offer: &Offer, body: &[u8]) -> Result<(), String> {
    let package = [b"CON ", b"LIVE", b"PIRS"].iter().any(|magic| body.starts_with(*magic));
    if !package || (offer.size != 0 && body.len() as u64 != offer.size) {
        return Err("what arrived is not the update".into());
    }
    let fail = |error: io::Error| format!("it could not be saved: {error}");
    fs::create_dir_all(&places.store).map_err(fail)?;
    let part = places.store.join("download.part");
    fs::write(&part, body).map_err(fail)?;
    fs::rename(&part, places.store.join(&offer.file)).map_err(fail)?;
    let mut lines: Vec<String> = names(&places.store).into_iter().filter(|(file, _)| *file != offer.file).map(|(file, name)| format!("{file}={name}")).collect();
    lines.push(format!("{}={}", offer.file, offer.name));
    fs::write(places.store.join("names.txt"), lines.join("\n")).map_err(fail)
}

#[derive(Debug)]
pub enum Answer {
    Offered(Result<Vec<Offer>, String>),
    /// How many bytes of a download have arrived.
    Arrived(u64),
    /// The file that was downloaded, or why it was not.
    Downloaded(Result<String, String>),
    /// What is on the console after a change of update, and whether it was
    /// made.
    Changed(Vec<Held>, Result<(), String>),
}

fn background(worker: fn(), work: impl FnOnce(&Sender<Answer>) -> Answer + Send + 'static) -> Option<Receiver<Answer>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            worker();
            let last = work(&send);
            let _ = send.send(last);
        })
        .ok()?;
    Some(answer)
}

/// Asks XboxUnity what it has for a title, on a thread of its own.
pub fn ask(title_id: u32, worker: fn()) -> Option<Receiver<Answer>> {
    background(worker, move |_| {
        let list = match covers::ask_unity(&format!("http://xboxunity.net/api/TU/{title_id:08X}"), LIST_LIMIT) {
            Ok(answer) if answer.status == 200 => Ok(offers(&String::from_utf8_lossy(&answer.body))),
            Ok(answer) => Err(format!("status {}", answer.status)),
            Err(error) => Err(error.to_string()),
        };
        Answer::Offered(list)
    })
}

/// Downloads `offer`, on a thread of its own, saying as it goes how much has
/// arrived.
pub fn download(places: Places, offer: Offer, worker: fn()) -> Option<Receiver<Answer>> {
    background(worker, move |send| {
        // Told of each hundredth, not of every packet.
        let step = (offer.size / 100).max(16 << 10);
        let mut told = 0;
        let mut arrived = |bytes: usize| {
            let bytes = bytes as u64;
            if bytes >= told + step {
                told = bytes;
                let _ = send.send(Answer::Arrived(bytes));
            }
        };
        let got = match http::get_reporting(&offer.url, LIMIT, PATIENCE, &mut arrived) {
            Ok(answer) if answer.status == 200 => keep(&places, &offer, &answer.body).map(|()| offer.file.clone()),
            Ok(answer) => Err(format!("status {}", answer.status)),
            Err(error) => Err(error.to_string()),
        };
        Answer::Downloaded(got)
    })
}

/// Does what `choose` does, on a thread of its own: an update may have to be
/// copied from one drive to another.
pub fn change(places: Places, file: Option<String>, worker: fn()) -> Option<Receiver<Answer>> {
    background(worker, move |_| {
        let result = choose(&places, file.as_deref()).map_err(|error| error.to_string());
        Answer::Changed(held(&places), result)
    })
}

/// Does what `delete` does, on a thread of its own.
pub fn remove(places: Places, file: String, worker: fn()) -> Option<Receiver<Answer>> {
    background(worker, move |_| {
        let result = delete(&places, &file).map_err(|error| error.to_string());
        Answer::Changed(held(&places), result)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(title_id: u32) -> Vec<u8> {
        let mut bytes = vec![0; 0x400];
        bytes[..4].copy_from_slice(b"LIVE");
        bytes[0x360..0x364].copy_from_slice(&title_id.to_be_bytes());
        bytes
    }

    #[test]
    fn reads_the_list_newest_first_and_refuses_odd_names() {
        let list = r#"[{"mediaid":"543B3F61","version":2,"filesize":10,"filename":"TU_A","url":"http:\/\/a\/1","displayname":"Two"},
            {"mediaid":"1B3DCDA5","version":3,"filesize":12,"filename":"tu00000003_00000000","url":"http:\/\/a\/2","displayname":"Three"},
            {"mediaid":"1B3DCDA5","version":4,"filesize":12,"filename":"..\/flux.xex","url":"http:\/\/a\/3"}]"#;
        let found = offers(list);
        assert_eq!(found.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(), ["Title Update 3", "Title Update 2"]);
        assert_eq!((found[0].media_id, found[0].url.as_str()), (0x1B3D_CDA5, "http://a/2"));
    }

    #[test]
    fn choosing_moves_one_update_in_and_the_others_out_and_loses_none() {
        let root = std::env::temp_dir().join(format!("flux-updates-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let stores = [root.join("hdd/TitleUpdates"), root.join("home/TitleUpdates")];
        let places = Places::new(&stores, &root.join("hdd"), 7);
        let offer = |file: &str, name: &str| Offer { file: file.into(), name: name.into(), version: 1, media_id: 0, size: 0x400, url: String::new() };
        keep(&places, &offer("TU_ONE", "Update 1"), &package(7)).unwrap();
        keep(&places, &offer("tu00000002_00000000", "Update 2"), &package(7)).unwrap();
        assert!(keep(&places, &offer("TU_BAD", "Bad"), b"<html>").is_err());
        // Another title's in the cache is none of this one's business.
        fs::create_dir_all(&places.cache).unwrap();
        fs::write(places.cache.join("TU_OTHER"), package(8)).unwrap();
        let state = || held(&places).into_iter().map(|held| (held.name, held.in_use)).collect::<Vec<_>>();
        let both = |one, two| vec![("Update 1".to_string(), one), ("Update 2".to_string(), two)];
        assert_eq!(state(), both(false, false));
        choose(&places, Some("TU_ONE")).unwrap();
        assert_eq!(state(), both(true, false));
        assert!(places.cache.join("TU_ONE").is_file());
        choose(&places, Some("tu00000002_00000000")).unwrap();
        assert_eq!(state(), both(false, true));
        assert!(places.content.join("tu00000002_00000000").is_file());
        choose(&places, None).unwrap();
        assert_eq!(state(), both(false, false));
        // With another drive picked, those on the first are still listed and
        // can be chosen.
        let moved = Places::new(&[stores[1].clone(), stores[0].clone()], &root.join("hdd"), 7);
        assert_eq!(held(&moved).len(), 2);
        choose(&moved, Some("TU_ONE")).unwrap();
        assert!(held(&moved).iter().any(|held| held.name == "Update 1" && held.in_use));
        choose(&moved, None).unwrap();
        assert!(moved.store.join("TU_ONE").is_file());
        // Deleting takes the one asked for and no other, in use or not.
        choose(&moved, Some("TU_ONE")).unwrap();
        delete(&moved, "TU_ONE").unwrap();
        assert_eq!(held(&moved).len(), 1);
        assert!(!moved.cache.join("TU_ONE").exists() && moved.cache.join("TU_OTHER").is_file());
        assert!(places.cache.join("TU_OTHER").is_file());
        let _ = fs::remove_dir_all(root);
    }
}
