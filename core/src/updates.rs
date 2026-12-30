//! Title updates: the ones on this console, which of them is in use, and more
//! from XboxUnity and the Internet Archive. The Archive's list is baked in by
//! `tools/gen_updates.py`, and `archive.rs` fetches from it.
//!
//! The console takes an update from one of two places, by how its file is
//! named: `TU_…` from the hard drive's `Cache` folder, anything else from the
//! title's `Content\…\000B0000`. One that is not in use waits in a
//! `TitleUpdates` folder, so that nothing is ever lost by choosing another: on
//! whichever drive was picked for downloads, or beside the dashboard.

use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};

use crate::covers::objects;
use crate::covers;
use crate::http;
use crate::library::read_start;

/// The Archive's updates: of the item, the bytes, the title ids and the file.
const ARCHIVE: &[u8] = include_bytes!("../assets/updates.bin");
const LIST_LIMIT: usize = 1 << 20;
/// The longest name a file on the console's drives can have.
const NAME_LIMIT: usize = 42;
/// How much of an update is copied at a time: the drives are slow at small
/// pieces.
const PIECE: usize = 256 << 10;

/// An update that can be had.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    pub file: String,
    pub name: String,
    pub version: u32,
    /// The pressing of the game it is for.
    pub media_id: u32,
    pub size: u64,
    /// Where XboxUnity has it.
    pub url: String,
    /// Which item of the Archive holds it, if it is one of the Archive's: then
    /// `file` is the zip it is in.
    pub item: Option<String>,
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
                item: None,
            };
            (safe(&offer.file) && offer.url.starts_with("http://")).then_some(offer)
        })
        .collect();
    found.sort_by(|a, b| b.version.cmp(&a.version).then(a.media_id.cmp(&b.media_id)));
    found
}

/// A game's name as the Archive's updates are matched by it.
fn key(name: &str) -> String {
    let parts = name.split(" - ").map(|part| [", The", ", A", ", An"].iter().find_map(|article| part.strip_suffix(article)).unwrap_or(part));
    let words = parts.collect::<Vec<_>>().join(" ").to_lowercase().replace('&', " and ");
    words
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !matches!(*word, "" | "the" | "a" | "an"))
        .map(|word| match word {
            "ii" => "2",
            "iii" => "3",
            "iv" => "4",
            "v" => "5",
            "vi" => "6",
            word => word,
        })
        .collect()
}

/// What a file of the Archive's says it is: `Name (Europe) (Fr,De) (v3)
/// (1B3DCDA5) (Title Update).zip`, or `Name - TU 3 (World) (Addon).zip`.
struct Named {
    game: String,
    version: Option<String>,
    media_id: u32,
    /// Which release it is for: regions, languages and the like.
    tags: Vec<String>,
}

fn read_name(file: &str) -> Named {
    let mut base = file.strip_suffix(".zip").unwrap_or(file).trim();
    let (mut version, mut media_id, mut tags) = (None, 0, Vec::new());
    while let Some((start, tag)) = base.strip_suffix(')').and_then(|base| base.rsplit_once(" (")) {
        base = start.trim_end();
        if tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit()) {
            media_id = u32::from_str_radix(tag, 16).unwrap_or(0);
        } else if let Some(number) = tag.strip_prefix('v').filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit())) {
            version = Some(number.to_string());
        } else if !(tag.starts_with("Title Update") || tag == "Addon") {
            tags.push(if tag.starts_with("Alt") { tag.to_lowercase() } else { tag.to_string() });
        }
    }
    tags.reverse();
    if let Some((start, number)) = base.rsplit_once(" - TU ").filter(|(_, number)| number.bytes().all(|b| b.is_ascii_digit())) {
        (base, version) = (start, Some(number.to_string()));
    }
    Named { game: base.replace("&amp;", "&"), version, media_id, tags }
}

/// The number a version starts with, to put the newest first.
fn number(version: &str) -> u32 {
    version.split(|c: char| !c.is_ascii_digit()).next().and_then(|digits| digits.parse().ok()).unwrap_or(0)
}

/// The updates in `list` for the game with `title_id`, the newest first. One the
/// list has no title id for is for a game of its name.
fn archived_in(list: &str, title_id: u32, game: &str) -> Vec<Offer> {
    let id = format!("{title_id:08X}");
    let game = key(game);
    let mut found: Vec<Offer> = list
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\t');
            let (item, size, ids, file) = (fields.next()?, fields.next()?.parse().ok()?, fields.next()?, fields.next()?);
            if !(ids.split(',').any(|of| of == id) || ids.is_empty() && key(&read_name(file).game) == game) {
                return None;
            }
            let named = read_name(file);
            // What has no version is told apart by its own name.
            let what = named.version.as_ref().map_or_else(|| named.game.clone(), |version| format!("Title Update {version}"));
            let name = if named.tags.is_empty() { what } else { format!("{what} · {}", named.tags.join(", ")) };
            let version = named.version.as_deref().map_or(0, number);
            Some(Offer { file: file.to_string(), name, version, media_id: named.media_id, size, url: String::new(), item: Some(item.to_string()) })
        })
        .collect();
    found.sort_by(|a, b| b.version.cmp(&a.version).then_with(|| a.name.cmp(&b.name)));
    found
}

/// What the Archive has for a title.
pub fn archived(title_id: u32, game: &str) -> Vec<Offer> {
    let list = miniz_oxide::inflate::decompress_to_vec(ARCHIVE).ok().and_then(|list| String::from_utf8(list).ok());
    archived_in(&list.unwrap_or_default(), title_id, game)
}

/// Keeps what an update in `store` is called.
pub(crate) fn call(store: &Path, file: &str, name: &str) -> io::Result<()> {
    let mut lines: Vec<String> = names(store).into_iter().filter(|(known, _)| known != file).map(|(known, name)| format!("{known}={name}")).collect();
    lines.push(format!("{file}={name}"));
    fs::write(store.join("names.txt"), lines.join("\n"))
}

/// What a download that was stopped says.
pub use crate::archive::STOPPED;

/// Saves an update as it comes among those waiting, telling `arrived` how much
/// has. Straight to the drive: some weigh more than the console has memory.
fn keep(places: &Places, offer: &Offer, body: &mut impl Read, stop: &AtomicBool, arrived: &mut dyn FnMut(u64)) -> Result<(), String> {
    let fail = |error: io::Error| match error.kind() {
        io::ErrorKind::StorageFull => "The drive is full".to_string(),
        _ => format!("It could not be saved: {error}"),
    };
    fs::create_dir_all(&places.store).map_err(fail)?;
    let part = places.store.join("download.part");
    let result = (|| {
        let mut file = fs::File::create(&part).map_err(fail)?;
        let mut piece = vec![0; PIECE];
        let mut written = 0u64;
        loop {
            // Filled before it is written: the drives are slow at small pieces.
            let mut have = 0;
            while have < piece.len() {
                if stop.load(Ordering::Relaxed) {
                    return Err(STOPPED.to_string());
                }
                let read = body.read(&mut piece[have..]).map_err(|error| format!("The download failed: {error}"))?;
                if read == 0 {
                    break;
                }
                have += read;
                arrived(written + have as u64);
            }
            // A server's apology is no update: not to be saved for minutes.
            if written == 0 && ![b"CON ", b"LIVE", b"PIRS"].iter().any(|magic| piece[..have].starts_with(*magic)) {
                return Err("What arrived is not the update".to_string());
            }
            file.write_all(&piece[..have]).map_err(fail)?;
            written += have as u64;
            if have < piece.len() {
                break;
            }
        }
        if offer.size != 0 && written != offer.size {
            return Err("The download stopped short".to_string());
        }
        file.sync_all().map_err(fail)?;
        fs::rename(&part, places.store.join(&offer.file)).map_err(fail)?;
        call(&places.store, &offer.file, &offer.name).map_err(fail)
    })();
    if result.is_err() {
        let _ = fs::remove_file(part);
    }
    result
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
/// arrived. Setting `stop` ends it.
pub fn download(places: Places, offer: Offer, stop: Arc<AtomicBool>, worker: fn()) -> Option<Receiver<Answer>> {
    background(worker, move |send| {
        // Told of each hundredth, not of every packet.
        let step = (offer.size / 100).max(16 << 10);
        let mut told = 0;
        let mut arrived = |bytes: u64| {
            if bytes >= told + step {
                told = bytes;
                let _ = send.send(Answer::Arrived(bytes));
            }
        };
        let got = match http::open(&offer.url, &http::Credentials::default(), 0) {
            Ok(mut body) if body.status == 200 => keep(&places, &offer, &mut body, &stop, &mut arrived).map(|()| offer.file.clone()),
            Ok(body) => Err(format!("XboxUnity said {}", body.status)),
            Err(error) => Err(format!("The download failed: {error}")),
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
    fn finds_the_archives_updates_by_title_id_or_name() {
        let list = "title-updates\t10\t545407F2\tGrand Theft Auto IV (USA) (v6).zip
title-updates\t11\t545407F2,11111111\tGrand Theft Auto IV (Europe) (Fr,De) (v7) (1B3DCDA5) (Title Update).zip
digital_part1\t12\t545407F2\tGrand Theft Auto IV - TU 8 (World) (Addon).zip
digital_part3\t13\t545407F2\tGTA IV Extra (World) (Title Update).zip
title-updates\t14\t\tKane &amp; Lynch, The (World) (v1) (Alt).zip
title-updates\t15\t22222222\tAnother (World) (v2).zip";
        let found = archived_in(list, 0x545407F2, "Grand Theft Auto IV");
        let names: Vec<_> = found.iter().map(|offer| offer.name.as_str()).collect();
        assert_eq!(names, ["Title Update 8 · World", "Title Update 7 · Europe, Fr,De", "Title Update 6 · USA", "GTA IV Extra · World"]);
        assert_eq!((found[1].media_id, found[1].size, found[1].item.as_deref()), (0x1B3D_CDA5, 11, Some("title-updates")));
        let by_name = archived_in(list, 0x33333333, "The Kane and Lynch");
        assert_eq!(by_name.iter().map(|offer| offer.name.as_str()).collect::<Vec<_>>(), ["Title Update 1 · World, alt"]);
        // The baked list reads, and has what both sources hold.
        let halo = archived(0x4D5307E6, "Halo 3");
        assert!(halo.iter().any(|offer| offer.item.as_deref() == Some("title-updates")), "{halo:?}");
        let minecraft = archived(0x584111F7, "Minecraft - Xbox 360 Edition");
        assert!(minecraft.iter().any(|offer| offer.item.as_deref().is_some_and(|item| item.starts_with("digital"))));
        assert!(minecraft.len() > 10);
    }

    /// Some are over a gigabyte: they go to the drive as they come.
    #[test]
    fn keeps_an_update_too_big_to_hold_as_it_comes() {
        let root = std::env::temp_dir().join(format!("flux-big-update-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let places = Places::new(&[root.join("TitleUpdates")], &root, 7);
        let size = 100u64 << 20;
        let offer = Offer { file: "tu00000001_00000000".into(), name: "Title Update 80".into(), version: 80, media_id: 0, size, url: String::new(), item: None };
        let start = package(7);
        let body = || (&start[..]).chain(io::repeat(1).take(size - start.len() as u64));
        let mut last = 0;
        keep(&places, &offer, &mut body(), &AtomicBool::new(false), &mut |bytes| last = bytes).unwrap();
        assert_eq!((last, fs::metadata(places.store.join(&offer.file)).unwrap().len()), (size, size));
        fs::remove_file(places.store.join(&offer.file)).unwrap();
        // Stopped part way, it leaves nothing.
        let stop = AtomicBool::new(false);
        let why = keep(&places, &offer, &mut body(), &stop, &mut |bytes| stop.store(bytes > 1 << 20, Ordering::Relaxed)).unwrap_err();
        assert_eq!(why, STOPPED);
        assert!(!places.store.join(&offer.file).exists() && !places.store.join("download.part").exists());
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn choosing_moves_one_update_in_and_the_others_out_and_loses_none() {
        let root = std::env::temp_dir().join(format!("flux-updates-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let stores = [root.join("hdd/TitleUpdates"), root.join("home/TitleUpdates")];
        let places = Places::new(&stores, &root.join("hdd"), 7);
        let offer = |file: &str, name: &str| Offer { file: file.into(), name: name.into(), version: 1, media_id: 0, size: 0x400, url: String::new(), item: None };
        let save = |offer: Offer, bytes: &[u8]| keep(&places, &offer, &mut &bytes[..], &AtomicBool::new(false), &mut |_| {});
        save(offer("TU_ONE", "Update 1"), &package(7)).unwrap();
        save(offer("tu00000002_00000000", "Update 2"), &package(7)).unwrap();
        assert!(save(offer("TU_BAD", "Bad"), b"<html>").is_err());
        assert_eq!(save(offer("TU_SHORT", "Short"), &package(7)[..0x200]).unwrap_err(), "The download stopped short");
        assert!(!places.store.join("download.part").exists());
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
