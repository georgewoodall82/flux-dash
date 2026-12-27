//! Games from the Internet Archive: what an item holds, signing in to it, and
//! fetching one of its files. A file is downloaded to the drive, unpacked, and
//! put where the console looks for its content.
//!
//! The archive wants HTTPS (`xbox360-tls`) and, for these files, an account.
//! Signing in sends the email and password once, to `xauthn`, which answers
//! with the cookies the site gives a browser. Only they are kept, so that the
//! password never is.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use crate::covers::objects;
use crate::http::{self, Credentials};
use crate::library::read_start;
use crate::parallel;

pub const SITE: &str = "archive.org";
/// The item whose files are offered.
pub const ITEM: &str = "microsoft_xbox360_digital_part1";
const LIST_LIMIT: usize = 8 << 20;
const LIST_PATIENCE: Duration = Duration::from_secs(180);
/// How long the list that was saved is trusted.
const LIST_FRESH: Duration = Duration::from_secs(7 * 24 * 3600);
const LOGIN_URL: &str = "https://archive.org/services/xauthn/?op=login";
/// Where, on the drive, what is being downloaded waits.
const SCRATCH: &str = "Flux Downloads";
const LIST_FILE: &str = "archive-list.json";
const ACCOUNT_FILE: &str = "archive-account.txt";
const INSTALLED_FILE: &str = "archive-installed.txt";
/// The stack a thread doing TLS needs: the cryptography keeps big numbers.
pub const STACK: usize = 1 << 20;

/// What a file is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Arcade,
    Indie,
    /// A game from a disc, in the form the console installs.
    Disc,
    App,
    AddOn,
    Update,
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Arcade => "Arcade",
            Self::Indie => "Indie",
            Self::Disc => "Game on Demand",
            Self::App => "App",
            Self::AddOn => "Add-on",
            Self::Update => "Update",
            Self::Other => "Game",
        }
    }
}

/// A part of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Games,
    Arcade,
    Indie,
    AddOns,
    Everything,
}

impl Section {
    pub const ALL: [Self; 5] = [Self::Games, Self::Arcade, Self::Indie, Self::AddOns, Self::Everything];

    pub fn name(self) -> &'static str {
        match self {
            Self::Games => "Games",
            Self::Arcade => "Arcade",
            Self::Indie => "Indie",
            Self::AddOns => "Add-ons",
            Self::Everything => "Everything",
        }
    }

    pub fn holds(self, kind: Kind) -> bool {
        match self {
            Self::Games => !matches!(kind, Kind::AddOn | Kind::Update),
            Self::Arcade => kind == Kind::Arcade,
            Self::Indie => kind == Kind::Indie,
            Self::AddOns => matches!(kind, Kind::AddOn | Kind::Update),
            Self::Everything => true,
        }
    }

    /// The one `by` along, round the ends.
    pub fn step(self, by: isize) -> Self {
        let at = Self::ALL.iter().position(|&s| s == self).unwrap_or(0) as isize;
        Self::ALL[(at + by).rem_euclid(Self::ALL.len() as isize) as usize]
    }
}

/// One file the item holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Title {
    /// Its name on the archive.
    pub file: String,
    /// What it is called, without the tags.
    pub name: String,
    pub kind: Kind,
    /// The bytes it weighs.
    pub size: u64,
    /// The game an add-on is for, if the file's name says.
    pub game: Option<u32>,
}

impl Title {
    /// Whether every word of `query` is in the name.
    pub fn matches(&self, query: &str) -> bool {
        let name = self.name.to_lowercase();
        query.split_whitespace().all(|word| name.contains(&word.to_lowercase()))
    }

    /// What the console and the drive must have free to take it: the zip and
    /// what comes out of it, side by side for a while.
    pub fn space_needed(&self) -> u64 {
        self.size.saturating_mul(2) + (64 << 20)
    }
}

fn is_id(tag: &str) -> bool {
    tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A name with its article put first again: "Zombie Game, The".
fn article_first(base: &str) -> String {
    for article in ["The", "A", "An"] {
        if let Some(rest) = base.strip_suffix(&format!(", {article}")) {
            return format!("{article} {rest}");
        }
    }
    base.to_string()
}

/// What a file's name says it is: `Name, The (World) (584109C6) (Addon).zip`.
fn describe(file: &str) -> Option<Title> {
    let mut base = file.strip_suffix(".zip")?.trim();
    let mut tags = Vec::new();
    while base.ends_with(')') {
        let Some(open) = base.rfind(" (") else { break };
        tags.push(&base[open + 2..base.len() - 1]);
        base = base[..open].trim_end();
    }
    tags.reverse();
    if base.is_empty() {
        return None;
    }
    let has = |tag: &str| tags.iter().any(|t| t.eq_ignore_ascii_case(tag));
    let kind = if has("XBLA") {
        Kind::Arcade
    } else if has("XBLIG") {
        Kind::Indie
    } else if has("Title Update") {
        Kind::Update
    } else if tags.iter().any(|t| t.starts_with("Addon") || t.eq_ignore_ascii_case("DLC")) {
        Kind::AddOn
    } else if tags.iter().any(|t| t.contains("GOD")) {
        Kind::Disc
    } else if has("App") {
        Kind::App
    } else {
        Kind::Other
    };
    // What is left once the usual tags go says which one of several it is.
    let regions = ["World", "Japan", "USA", "Europe", "Mexico", "Asia", "Korea"];
    let kinds = ["XBLA", "XBLIG", "Addon", "Addon for XBLA", "DLC", "GOD", "APP & GOD", "App", "Title Update"];
    let extra: Vec<&str> = tags.iter().copied().filter(|t| !is_id(t) && !regions.contains(t) && !kinds.iter().any(|k| k.eq_ignore_ascii_case(t))).collect();
    let mut name = article_first(base);
    if !extra.is_empty() {
        name = format!("{name} ({})", extra.join(", "));
    }
    Some(Title { file: file.to_string(), name, kind, size: 0, game: tags.iter().find(|t| is_id(t)).and_then(|t| u32::from_str_radix(t, 16).ok()) })
}

/// Letters first as people sort them: no regard for case, and none for
/// the marks a name starts with.
fn sort_key(name: &str) -> String {
    name.trim_start_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// The zip files in an item's metadata, by name.
pub fn titles(json: &str) -> Vec<Title> {
    let mut found: Vec<Title> = objects(json)
        .into_iter()
        .filter_map(|fields| {
            let field = |name: &str| fields.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str());
            let mut title = describe(field("name")?)?;
            title.size = field("size")?.parse().ok()?;
            (title.size > 0).then_some(title)
        })
        .collect();
    found.sort_by_cached_key(|title| (sort_key(&title.name), title.file.clone()));
    found.dedup_by(|a, b| a.file == b.file);
    found
}

/// Says in plain words why a request failed.
pub fn explain(error: &io::Error) -> String {
    let text = error.to_string();
    if text.contains("NotValidYet") || text.contains("Expired") {
        return "The console's date looks wrong, so archive.org's certificate seems out of date".into();
    }
    if text.contains("UnknownIssuer") || text.contains("BadSignature") || text.contains("NotValidForName") {
        return "archive.org's certificate could not be trusted".into();
    }
    match error.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => "archive.org took too long to answer".into(),
        io::ErrorKind::ConnectionRefused | io::ErrorKind::ConnectionReset | io::ErrorKind::NotConnected => "The connection to archive.org failed".into(),
        _ if text.contains("no address") || text.contains("lookup") => "archive.org could not be found: is the console online?".into(),
        _ => text,
    }
}

/// An account that is signed in.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub email: String,
    pub name: String,
    pub credentials: Credentials,
}

/// What `xauthn` said, as an account or as the reason it is none.
fn read_account(email: &str, text: &str) -> Result<Account, String> {
    let objects = objects(text);
    let field = |object: &[(String, String)], name: &str| object.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());
    if let Some(cookies) = objects.iter().find(|o| field(o, "logged-in-user").is_some() && field(o, "logged-in-sig").is_some()) {
        let cookie = cookies.iter().filter(|(key, _)| key.starts_with("logged-in-")).map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join("; ");
        let name = objects.iter().find_map(|o| field(o, "screenname")).filter(|name| !name.is_empty()).unwrap_or_else(|| email.to_string());
        return Ok(Account { email: email.to_string(), name, credentials: Credentials { domain: SITE.to_string(), cookie } });
    }
    let why = objects.iter().find_map(|o| field(o, "error")).unwrap_or_default();
    let reason = objects.iter().find_map(|o| field(o, "reason")).unwrap_or_default();
    // What the archive said, without the cookies, for `boot.log`.
    http::remember(&format!("archive: sign-in refused: error={why:?} reason={reason:?}"));
    let said = format!("{why} {reason}").to_lowercase();
    Err(if said.contains("bad_password") || said.contains("bad_login") || said.contains("incorrect") {
        "The archive says that password is wrong".to_string()
    } else if said.contains("not_found") || said.contains("no such") || said.contains("no account") {
        "The archive has no account with that email".to_string()
    } else if said.contains("verif") {
        "The archive says that email has not been verified".to_string()
    } else if said.contains("unauthorized") || said.contains("invalid") {
        "The archive did not accept that email and password. Press RB on the keyboard to check what you typed".to_string()
    } else if why.is_empty() && reason.is_empty() {
        "The archive's answer was not understood".to_string()
    } else {
        format!("The archive said: {why} {reason}").trim().to_string()
    })
}

/// Signs in, which takes a while: TLS is slow on the console.
pub fn sign_in(email: &str, password: &str) -> Result<Account, String> {
    let form = http::form(&[("email", email), ("password", password)]);
    let answer = http::post(LOGIN_URL, &form, 64 << 10).map_err(|error| explain(&error))?;
    read_account(email, &String::from_utf8_lossy(&answer.body))
}

/// Signs in on a thread of its own.
pub fn sign_in_later(email: String, password: String, worker: fn()) -> Option<Receiver<Result<Account, String>>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            worker();
            let _ = send.send(sign_in(&email, &password));
        })
        .ok()?;
    Some(answer)
}

pub fn load_account(home: &Path) -> Option<Account> {
    let text = fs::read_to_string(home.join(ACCOUNT_FILE)).ok()?;
    let line = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix('=')).map(str::to_string);
    let (email, cookie) = (line("email")?, line("cookie")?);
    let name = line("name").unwrap_or_else(|| email.clone());
    (!cookie.is_empty()).then(|| Account { email, name, credentials: Credentials { domain: SITE.to_string(), cookie } })
}

pub fn save_account(home: &Path, account: &Account) -> io::Result<()> {
    let text = format!("email={}\nname={}\ncookie={}\n", account.email, account.name, account.credentials.cookie);
    fs::write(home.join(ACCOUNT_FILE), text)
}

pub fn forget_account(home: &Path) {
    let _ = fs::remove_file(home.join(ACCOUNT_FILE));
}

/// The titles saved last time, and whether they are fresh.
pub fn cached(home: &Path) -> Option<(Vec<Title>, bool)> {
    let path = home.join(LIST_FILE);
    let list = titles(&fs::read_to_string(&path).ok()?);
    let fresh = fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|at| SystemTime::now().duration_since(at).ok()).is_some_and(|age| age < LIST_FRESH);
    (!list.is_empty()).then_some((list, fresh))
}

/// Asks the archive for the list, and keeps it for next time.
pub fn fetch_list(home: &Path) -> Result<Vec<Title>, String> {
    let url = format!("https://{SITE}/metadata/{ITEM}");
    let answer = http::get_within(&url, LIST_LIMIT, LIST_PATIENCE).map_err(|error| explain(&error))?;
    if answer.status != 200 {
        return Err(format!("archive.org said {}", answer.status));
    }
    let text = String::from_utf8_lossy(&answer.body);
    let list = titles(&text);
    if list.is_empty() {
        return Err("The list had nothing in it".to_string());
    }
    let _ = fs::write(home.join(LIST_FILE), text.as_bytes());
    Ok(list)
}

/// Fetches the list on a thread of its own.
pub fn fetch_list_later(home: PathBuf, worker: fn()) -> Option<Receiver<Result<Vec<Title>, String>>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            worker();
            let _ = send.send(fetch_list(&home));
        })
        .ok()?;
    Some(answer)
}

/// The files that were installed from here before.
pub fn installed(home: &Path) -> Vec<String> {
    fs::read_to_string(home.join(INSTALLED_FILE)).unwrap_or_default().lines().map(str::to_string).collect()
}

pub fn mark_installed(home: &Path, file: &str) {
    let mut list = installed(home);
    if !list.iter().any(|known| known == file) {
        list.push(file.to_string());
        let _ = fs::write(home.join(INSTALLED_FILE), list.join("\n"));
    }
}

/// How a download is going.
#[derive(Debug)]
pub enum Progress {
    Downloading { done: u64, total: u64 },
    Unpacking { done: u64, total: u64 },
    /// Where the file was put, or why it was not. A download that stopped
    /// part way is carried on from there next time.
    Finished(Result<PathBuf, String>),
}

fn io_text(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => "The drive is full".to_string(),
        _ => format!("The drive said: {error}"),
    }
}

/// A name for a file on the drive: the console's drives are FAT, and names
/// here can be long and have odd marks.
fn short_name(text: &str) -> String {
    let hash = text.bytes().fold(0x811c_9dc5u32, |hash, byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193));
    format!("{hash:08X}")
}

fn is_hex_name(segment: &str) -> bool {
    is_id(segment)
}

/// Where inside `Content\0000000000000000` an entry of a zip goes, if its name
/// says: it was zipped with the folders above it, or from `Content` itself.
fn path_in_content(name: &str) -> Option<PathBuf> {
    let name = name.replace('\\', "/");
    let parts: Vec<&str> = name.split('/').filter(|part| !part.is_empty()).collect();
    if parts.iter().any(|part| matches!(*part, "." | "..") || part.contains(':')) {
        return None;
    }
    let from = match parts.iter().position(|part| part.eq_ignore_ascii_case("Content")) {
        Some(at) if parts.get(at + 1) == Some(&"0000000000000000") => at + 2,
        _ if parts.len() >= 3 && is_hex_name(parts[0]) && is_hex_name(parts[1]) => 0,
        _ => return None,
    };
    let rest = &parts[from..];
    (rest.len() >= 3).then(|| rest.iter().collect())
}

/// Where a package goes, by what its own header says: the title and the kind
/// of content.
fn path_by_header(file: &Path, name: &str) -> Option<PathBuf> {
    let start = read_start(file, 0x364)?;
    matches!(start.get(..4)?, b"CON " | b"LIVE" | b"PIRS").then_some(())?;
    let kind = u32::from_be_bytes(start.get(0x344..0x348)?.try_into().ok()?);
    let title = u32::from_be_bytes(start.get(0x360..0x364)?.try_into().ok()?);
    let last = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let plain = !last.is_empty() && last.len() <= 42 && !last.starts_with('.') && last.chars().all(|c| c.is_ascii_alphanumeric() || "._- ".contains(c));
    let file_name = if plain { last.to_string() } else { short_name(name) };
    Some(PathBuf::from(format!("{title:08X}")).join(format!("{kind:08X}")).join(file_name))
}

/// Puts an unpacked file where the console looks for it, and says where that
/// is.
fn place(unpacked: &Path, name: &str, root: &Path) -> Result<PathBuf, String> {
    let inside = path_in_content(name).or_else(|| path_by_header(unpacked, name)).ok_or_else(|| format!("{name} is not something Flux knows how to install"))?;
    let destination = root.join("Content").join("0000000000000000").join(inside);
    if let Some(folder) = destination.parent() {
        fs::create_dir_all(folder).map_err(io_text)?;
    }
    if destination.exists() {
        fs::remove_file(&destination).map_err(io_text)?;
    }
    fs::rename(unpacked, &destination).map_err(io_text)?;
    Ok(destination)
}

/// What a download that was stopped says.
pub const STOPPED: &str = "Stopped";

/// Several connections at once, each asking for a chunk at a time: a server
/// holds one connection to a speed.
const PLAN: parallel::Plan = parallel::Plan { connections: 16, chunk: 1 << 20, window: 24, patience: Duration::from_secs(3) };
/// How often the screen is told how much has come. By time, not by the share
/// of the file: a share of a big game takes long enough for the speed shown to
/// fall between one and the next.
const TELL: Duration = Duration::from_millis(400);

/// What an answer that is not the file means.
fn refusal(status: u16) -> String {
    match status {
        401 | 403 => "The archive turned the sign-in down: sign in again".to_string(),
        404 => "The archive does not have that file".to_string(),
        429 | 503 => "The archive is busy: try again in a minute".to_string(),
        status => format!("The archive said {status}"),
    }
}

#[allow(clippy::too_many_arguments)]
fn download(origin: &str, title: &Title, credentials: &Credentials, part: &Path, plan: parallel::Plan, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<(), String> {
    let url = format!("{origin}/download/{ITEM}/{}", http::encode(&title.file));
    let mut have = fs::metadata(part).map_or(0, |m| m.len());
    if have > title.size {
        let _ = fs::remove_file(part);
        have = 0;
    }
    let total = title.size;
    // What is left of a small file goes over one connection.
    if total - have > plan.chunk {
        let mut file = OpenOptions::new().create(true).append(true).open(part).map_err(io_text)?;
        let _ = send.send(Progress::Downloading { done: have, total });
        let (mut told, mut when) = (have, Instant::now());
        let fetched = parallel::fetch(&url, credentials, have, total, plan, places, stop, &mut |chunk| file.write_all(chunk), &mut |done| {
            // It can go back, when part of a chunk has to be fetched again.
            if done != told && (when.elapsed() >= TELL || done == total) {
                (told, when) = (done, Instant::now());
                return send.send(Progress::Downloading { done, total }).is_ok();
            }
            true
        });
        match fetched {
            Ok(()) => return file.sync_all().map_err(io_text),
            Err(failure) => {
                let _ = file.sync_all();
                match failure {
                    parallel::Failure::Stopped => return Err(STOPPED.to_string()),
                    parallel::Failure::Refused(status) => return Err(refusal(status)),
                    parallel::Failure::Network(error) => return Err(explain(&error)),
                    parallel::Failure::Write(error) => return Err(io_text(error)),
                    parallel::Failure::Unranged => have = fs::metadata(part).map_or(0, |m| m.len()),
                }
            }
        }
    }
    let mut body = http::open(&url, credentials, have).map_err(|error| explain(&error))?;
    match body.status {
        200 | 206 => {}
        status => return Err(refusal(status)),
    }
    if !body.resumed {
        have = 0;
    }
    let mut file = if have == 0 { File::create(part) } else { OpenOptions::new().append(true).open(part) }.map_err(io_text)?;
    let mut done = have;
    let mut when = Instant::now();
    let _ = send.send(Progress::Downloading { done, total });
    let mut buffer = vec![0; 256 << 10];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_string());
        }
        let read = body.read(&mut buffer).map_err(|error| explain(&error))?;
        if read == 0 {
            break;
        }
        file.write_all(&buffer[..read]).map_err(io_text)?;
        done += read as u64;
        if when.elapsed() >= TELL || done == total {
            when = Instant::now();
            if send.send(Progress::Downloading { done, total }).is_err() {
                return Err(STOPPED.to_string());
            }
        }
    }
    file.sync_all().map_err(io_text)?;
    if done != total {
        return Err("The download stopped short: try again to carry on".to_string());
    }
    Ok(())
}

fn unpack(zip: &Path, root: &Path, scratch: &Path, stem: &str, stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let mut file = File::open(zip).map_err(io_text)?;
    let list = xbox360_zip::entries(&mut file).map_err(|error| format!("The zip is damaged: {error}"))?;
    let files: Vec<_> = list.iter().filter(|entry| !entry.is_dir()).collect();
    let total: u64 = files.iter().map(|entry| entry.size).sum();
    let mut before = 0;
    let mut placed = None;
    for entry in files {
        let temp = scratch.join(format!("{stem}.unpacked"));
        let result = (|| {
            let mut out = BufWriter::with_capacity(256 << 10, File::create(&temp)?);
            let step = (total / 200).max(256 << 10);
            let mut told = 0;
            xbox360_zip::extract(&mut file, entry, &mut out, &mut |done| {
                if done >= told + step {
                    told = done;
                    let _ = send.send(Progress::Unpacking { done: before + done, total });
                }
                !stop.load(Ordering::Relaxed)
            })?;
            out.flush()?;
            out.into_inner().map_err(|error| error.into_error())?.sync_all()
        })();
        if let Err(error) = result {
            let _ = fs::remove_file(&temp);
            return Err(if error.kind() == io::ErrorKind::Interrupted { STOPPED.to_string() } else { io_text(error) });
        }
        placed = Some(place(&temp, &entry.name, root)?);
        before += entry.size;
    }
    placed.ok_or_else(|| "The zip held no files".to_string())
}

fn run(origin: &str, title: &Title, root: &Path, credentials: &Credentials, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let scratch = root.join(SCRATCH);
    fs::create_dir_all(&scratch).map_err(io_text)?;
    let stem = short_name(&title.file);
    let (part, zip) = (scratch.join(format!("{stem}.part")), scratch.join(format!("{stem}.zip")));
    if !zip.is_file() {
        download(origin, title, credentials, &part, PLAN, places, stop, send)?;
        fs::rename(&part, &zip).map_err(io_text)?;
    }
    let _ = send.send(Progress::Unpacking { done: 0, total: title.size });
    let placed = unpack(&zip, root, &scratch, &stem, stop, send)?;
    let _ = fs::remove_file(&zip);
    Ok(placed)
}

/// Downloads `title` to `root`, a drive, on a thread of its own, saying how it
/// goes. Setting `stop` ends it. The thread, and each connection's, first runs
/// one of `places`, which puts it on a processor.
pub fn start(title: Title, root: PathBuf, credentials: Credentials, places: [fn(); 2], stop: Arc<AtomicBool>) -> Option<Receiver<Progress>> {
    let (send, progress) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            places[0]();
            let result = run(&format!("https://{SITE}"), &title, &root, &credentials, &places, &stop, &send);
            let _ = send.send(Progress::Finished(result));
        })
        .ok()?;
    Some(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r#"{"files":[
        {"name":"$1 Zombie Game, The (World) (XBLIG).zip","size":"48048592","format":"ZIP"},
        {"name":"'Splosion Man (World) (XBLA).zip","size":"351476363"},
        {"name":"Angry Panda Gold (World) (444D07FF) (Addon).zip","size":"287829"},
        {"name":"Bad Wolf (World) (XBLIG).zip","size":"0"},
        {"name":"Bad Wolf (World) (Alt 2) (XBLA).zip","size":"900"},
        {"name":"__ia_thumb.jpg","size":"5"},
        {"name":"Zeta Update (World) (Title Update).zip","size":"70"}
    ],"metadata":{"title":"Part 1"}}"#;

    #[test]
    fn reads_the_list_and_what_each_file_is() {
        let list = titles(LIST);
        let seen: Vec<_> = list.iter().map(|t| (t.name.as_str(), t.kind)).collect();
        let wanted = [
            ("Angry Panda Gold", Kind::AddOn),
            ("Bad Wolf (Alt 2)", Kind::Arcade),
            ("'Splosion Man", Kind::Arcade),
            ("The $1 Zombie Game", Kind::Indie),
            ("Zeta Update", Kind::Update),
        ];
        assert_eq!(seen, wanted);
        assert_eq!(list[0].game, Some(0x444D_07FF));
        assert_eq!(list[2].size, 351_476_363);
    }

    #[test]
    fn sections_and_search() {
        let list = titles(LIST);
        let count = |section: Section| list.iter().filter(|t| section.holds(t.kind)).count();
        assert_eq!((count(Section::Games), count(Section::Arcade), count(Section::Indie), count(Section::AddOns), count(Section::Everything)), (3, 2, 1, 2, 5));
        assert!(list.iter().any(|t| t.matches("zombie GAME")));
        assert!(!list.iter().any(|t| t.matches("zombie plant")));
        assert_eq!(Section::Games.step(-1), Section::Everything);
    }

    #[test]
    fn reads_what_xauthn_says() {
        let good = r#"{"success":true,"values":{"cookies":{"logged-in-user":"me%40x.org","logged-in-sig":"abc123"},"email":"me@x.org","screenname":"Me"},"version":1}"#;
        let account = read_account("me@x.org", good).unwrap();
        assert_eq!((account.name.as_str(), account.credentials.cookie.as_str()), ("Me", "logged-in-user=me%40x.org; logged-in-sig=abc123"));
        assert_eq!(account.credentials.domain, "archive.org");
        // `op=authenticate` answers every refusal like this and says nothing why.
        let bad = r#"{"error":"Unauthorized","success":false,"version":1}"#;
        assert!(read_account("me@x.org", bad).unwrap_err().starts_with("The archive did not accept that email and password"));
        let wrong = r#"{"success":false,"values":{"reason":"account_bad_password"},"error":"Unauthorized"}"#;
        assert_eq!(read_account("me@x.org", wrong).unwrap_err(), "The archive says that password is wrong");
        let none = r#"{"success":false,"values":{"reason":"account_not_found"}}"#;
        assert_eq!(read_account("me@x.org", none).unwrap_err(), "The archive has no account with that email");
        assert!(read_account("me@x.org", "<html>").is_err());
    }

    #[test]
    fn keeps_the_sign_in_and_not_the_password() {
        let home = std::env::temp_dir().join(format!("flux-archive-account-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let account = Account { email: "me@x.org".into(), name: "Me".into(), credentials: Credentials { domain: SITE.into(), cookie: "a=b; c=d".into() } };
        save_account(&home, &account).unwrap();
        assert_eq!(load_account(&home), Some(account));
        forget_account(&home);
        assert_eq!(load_account(&home), None);
        mark_installed(&home, "A.zip");
        mark_installed(&home, "A.zip");
        mark_installed(&home, "B.zip");
        assert_eq!(installed(&home), ["A.zip", "B.zip"]);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn finds_where_an_entry_goes() {
        let go = |name: &str| path_in_content(name).map(|p| p.to_string_lossy().replace('\\', "/"));
        assert_eq!(go("Content/0000000000000000/584109C6/000D0000/ABCD"), Some("584109C6/000D0000/ABCD".into()));
        assert_eq!(go("584109C6\\00007000\\FILE.data\\Data0000"), Some("584109C6/00007000/FILE.data/Data0000".into()));
        assert_eq!(go("ABCD"), None);
        assert_eq!(go("Content/0000000000000000/../../x/y/z"), None);
        assert_eq!(go("584109C6/00007000"), None);
    }

    /// A package header: a title and a kind of content.
    fn package(title: u32, kind: u32) -> Vec<u8> {
        let mut bytes = vec![0; 0x400];
        bytes[..4].copy_from_slice(b"LIVE");
        bytes[0x344..0x348].copy_from_slice(&kind.to_be_bytes());
        bytes[0x360..0x364].copy_from_slice(&title.to_be_bytes());
        bytes
    }

    #[test]
    fn unpacks_into_the_content_folder_by_the_packages_own_header() {
        use std::io::Cursor;
        let root = std::env::temp_dir().join(format!("flux-archive-unpack-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let scratch = root.join(SCRATCH);
        fs::create_dir_all(&scratch).unwrap();
        // A zip of one package, stored.
        let data = package(0x5841_09C6, 0x000D_0000);
        let mut zip = Vec::new();
        let crc = crc32fast::hash(&data);
        let name = b"ABCDEF0123";
        let offset = 0u32;
        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        zip.extend_from_slice(name);
        zip.extend_from_slice(&data);
        let list_at = zip.len() as u32;
        let mut list = Vec::new();
        list.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        list.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        list.extend_from_slice(&crc.to_le_bytes());
        list.extend_from_slice(&(data.len() as u32).to_le_bytes());
        list.extend_from_slice(&(data.len() as u32).to_le_bytes());
        list.extend_from_slice(&(name.len() as u16).to_le_bytes());
        list.extend_from_slice(&[0; 12]);
        list.extend_from_slice(&offset.to_le_bytes());
        list.extend_from_slice(name);
        zip.extend_from_slice(&list);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        zip.extend_from_slice(&(list.len() as u32).to_le_bytes());
        zip.extend_from_slice(&list_at.to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        assert_eq!(xbox360_zip::entries(&mut Cursor::new(zip.clone())).unwrap().len(), 1);
        let zip_path = scratch.join("one.zip");
        fs::write(&zip_path, &zip).unwrap();

        let (send, progress) = mpsc::channel();
        let stop = AtomicBool::new(false);
        let placed = unpack(&zip_path, &root, &scratch, "one", &stop, &send).unwrap();
        assert_eq!(placed, root.join("Content/0000000000000000/584109C6/000D0000/ABCDEF0123"));
        assert_eq!(fs::read(&placed).unwrap(), data);
        assert!(!scratch.join("one.unpacked").exists());
        drop(send);
        let _ = progress.try_iter().count();

        // Stopped, it leaves nothing half done.
        stop.store(true, Ordering::Relaxed);
        let (send, _progress) = mpsc::channel();
        assert_eq!(unpack(&zip_path, &root, &scratch, "one", &stop, &send).unwrap_err(), STOPPED);
        assert!(!scratch.join("one.unpacked").exists());
        let _ = fs::remove_dir_all(&root);
    }

    /// Serves `body` for any path, honouring `Range`, and says what ranges
    /// were asked for.
    fn serve(body: Vec<u8>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = asked.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read(&mut byte).unwrap_or(0) == 0 {
                        break;
                    }
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let from = text.lines().find_map(|l| l.strip_prefix("Range: bytes=")).and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                record.lock().unwrap().push(format!("{from:?}"));
                let reply = match from {
                    Some(from) => format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n", body.len() - from, body.len() - 1, body.len()),
                    None => format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()),
                };
                let _ = stream.write_all(reply.as_bytes());
                let _ = stream.write_all(&body[from.unwrap_or(0)..]);
            }
        });
        (address, asked)
    }

    /// A zip of one stored package, as bytes.
    fn zip_of(name: &[u8], data: &[u8]) -> Vec<u8> {
        let crc = crc32fast::hash(data);
        let mut zip = Vec::new();
        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        zip.extend_from_slice(name);
        zip.extend_from_slice(data);
        let list_at = zip.len() as u32;
        let mut list = Vec::new();
        list.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        list.extend_from_slice(&[20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        list.extend_from_slice(&crc.to_le_bytes());
        list.extend_from_slice(&(data.len() as u32).to_le_bytes());
        list.extend_from_slice(&(data.len() as u32).to_le_bytes());
        list.extend_from_slice(&(name.len() as u16).to_le_bytes());
        list.extend_from_slice(&[0; 12]);
        list.extend_from_slice(&0u32.to_le_bytes());
        list.extend_from_slice(name);
        zip.extend_from_slice(&list);
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&[0, 0, 0, 0, 1, 0, 1, 0]);
        zip.extend_from_slice(&(list.len() as u32).to_le_bytes());
        zip.extend_from_slice(&list_at.to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        zip
    }

    /// A download big enough for several connections still goes over one when
    /// the server will not give parts of the file.
    #[test]
    fn falls_back_to_one_connection() {
        let dir = std::env::temp_dir().join(format!("flux-archive-one-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let body: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
        // It honours only a range with no end, as a resume sends.
        let (origin, asked) = serve(body.clone());
        let title = Title { file: "Big (World) (XBLA).zip".into(), name: "Big".into(), kind: Kind::Arcade, size: body.len() as u64, game: None };
        let part = dir.join("big.part");
        let (send, _progress) = mpsc::channel();
        let plan = parallel::Plan { connections: 2, chunk: 10_000, window: 4, patience: Duration::from_secs(3) };
        download(&origin, &title, &Credentials::default(), &part, plan, &[], &AtomicBool::new(false), &send).unwrap();
        assert_eq!(fs::read(&part).unwrap(), body);
        assert_eq!(asked.lock().unwrap().last().unwrap(), "None");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn downloads_unpacks_installs_and_carries_on_after_a_stop() {
        let root = std::env::temp_dir().join(format!("flux-archive-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut data = package(0x4D53_07E6, 0x000D_0000);
        data.extend((0..300_000u32).map(|i| (i * 7 % 251) as u8));
        let zip = zip_of(b"A5B3C1D2", &data);
        let (origin, asked) = serve(zip.clone());
        let title = Title { file: "Some Game (World) (XBLA).zip".into(), name: "Some Game".into(), kind: Kind::Arcade, size: zip.len() as u64, game: None };
        let none = Credentials::default();

        // A download cut off half way left its part behind.
        let scratch = root.join(SCRATCH);
        fs::create_dir_all(&scratch).unwrap();
        let part = scratch.join(format!("{}.part", short_name(&title.file)));
        fs::write(&part, &zip[..100_000]).unwrap();

        let (send, progress) = mpsc::channel();
        let stop = AtomicBool::new(false);
        let placed = run(&origin, &title, &root, &none, &[], &stop, &send).unwrap();
        assert_eq!(placed, root.join("Content/0000000000000000/4D5307E6/000D0000/A5B3C1D2"));
        assert_eq!(fs::read(&placed).unwrap(), data);
        // It asked only for the rest, and nothing is left behind.
        assert_eq!(*asked.lock().unwrap(), ["Some(100000)"]);
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
        drop(send);
        let seen: Vec<_> = progress.try_iter().collect();
        assert!(seen.iter().any(|p| matches!(p, Progress::Downloading { done, .. } if *done == 100_000)));
        assert!(seen.iter().any(|p| matches!(p, Progress::Unpacking { .. })));

        // A server that ignores the range sends it all again.
        let _ = fs::remove_dir_all(root.join("Content"));
        fs::write(&part, &zip[..50_000]).unwrap();
        let (send, _progress) = mpsc::channel();
        let (plain, _) = {
            use std::net::TcpListener;
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let address = format!("http://{}", listener.local_addr().unwrap());
            let whole = zip.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { return };
                    let mut byte = [0u8; 1];
                    let mut head = Vec::new();
                    while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                        head.push(byte[0]);
                    }
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", whole.len()).as_bytes());
                    let _ = stream.write_all(&whole);
                }
            });
            (address, ())
        };
        let placed = run(&plain, &title, &root, &none, &[], &stop, &send).unwrap();
        assert_eq!(fs::read(&placed).unwrap(), data);

        // A stopped download keeps what it has to be carried on.
        let _ = fs::remove_dir_all(root.join("Content"));
        stop.store(true, Ordering::Relaxed);
        let (send, _progress) = mpsc::channel();
        assert_eq!(run(&origin, &title, &root, &none, &[], &stop, &send).unwrap_err(), STOPPED);
        assert!(!root.join("Content").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
