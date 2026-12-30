//! Games from the Internet Archive: what its collection holds, signing in to
//! it, and fetching one of its files, which is unpacked as it comes and put
//! where the console looks for its content.
//!
//! The archive wants HTTPS (`xbox360-tls`) and, for these files, an account.
//! Signing in sends the email and password once, to `xauthn`, which answers
//! with the cookies the site gives a browser. Only they are kept, so that the
//! password never is.

use std::borrow::Cow;
use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use crate::covers::objects;
use crate::discsets::{self, Sets};
use crate::homebrew;
use crate::shop::Shop;
use crate::http::{self, Credentials};
use crate::intake::{self, Intake, Journal, Kept, Sink, Way};
use crate::iso;
use crate::library::read_start;
use crate::parallel;

pub const SITE: &str = "archive.org";
/// The collection is split into items: this and the item's own ending.
const ITEM: &str = "microsoft_xbox360_";
/// How the items of the digital games end: this and a number. The others hold
/// disc images, by letter.
const DIGITAL: &str = "digital_part";
/// The most that comes out of a disc image, a dual layer disc's.
const DISC_BYTES: u64 = 8_800_000_000;
/// What every item holds, baked in by `tools/gen_games.py`: the collection is
/// of a dead console's games, so it does not change.
const CATALOGUE: &[u8] = include_bytes!("../assets/games.bin");
const LOGIN_URL: &str = "https://archive.org/services/xauthn/?op=login";
/// Where, on the drive, what is being downloaded is worked with.
pub(crate) const SCRATCH: &str = "Flux Downloads";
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
    /// A disc as it was, to be converted or unpacked.
    Image,
    App,
    AddOn,
    Update,
    Other,
    /// The kinds the homebrew store holds, besides apps.
    Homebrew,
    Emulator,
    Dashboard,
    /// A package for the console's own content folders.
    Live,
    /// Plugins and what else goes to a place of its own.
    Extra,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Arcade => "Arcade",
            Self::Indie => "Indie",
            Self::Disc => "Game on Demand",
            Self::Image => "Disc",
            Self::App => "App",
            Self::AddOn => "Add-on",
            Self::Update => "Update",
            Self::Other => "Game",
            Self::Homebrew => "Homebrew",
            Self::Emulator => "Emulator",
            Self::Dashboard => "Dashboard",
            Self::Live => "LIVE",
            Self::Extra => "Other",
        }
    }
}

/// What a download takes of a drive, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    /// What comes over the network.
    pub download: u64,
    /// What stays once it is installed.
    pub installed: u64,
    /// The most held at once on the way.
    pub peak: u64,
}

/// One file the collection holds.
///
/// Its words are borrowed from the list where they can be: the console's
/// memory is not for so many little pieces, and Xenia runs out of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Title {
    /// Its name on the archive.
    pub file: Cow<'static, str>,
    /// What it is called, without the tags.
    pub name: Cow<'static, str>,
    pub kind: Kind,
    /// Which item of the collection holds it: what follows [`ITEM`].
    pub item: Cow<'static, str>,
    /// The bytes it weighs.
    pub size: u64,
    /// The title id of the game, or of the one an add-on is for, if it is
    /// known. It is as good as its name was matched, until the download says.
    pub game: Option<u32>,
    /// What the homebrew store says of it, when it is one of its packages
    /// and not the Archive's.
    pub brew: Option<Arc<homebrew::Package>>,
}

impl Title {
    /// Whether every word of `query` is in the name.
    pub fn matches(&self, query: &str) -> bool {
        matches(&self.name, query)
    }

    /// What taking it asks of a drive, `extract` being a disc image going to a
    /// folder. What a disc comes to is not known before it is here, so the most
    /// it could is given.
    pub fn space(&self, extract: bool) -> Space {
        if self.brew.is_some() {
            // The archive and what comes out of it, which is more, side by
            // side. Few lists say a size at all.
            return Space { download: self.size, installed: self.size.saturating_mul(2), peak: self.size.saturating_mul(3) + (64 << 20) };
        }
        let installed = if self.kind == Kind::Image { DISC_BYTES } else { self.size };
        // The zip is never on the drive, but for a folder the disc is written
        // out first, to take the files from.
        let beside = if self.kind == Kind::Image && extract { installed } else { 0 };
        Space { download: self.size, installed, peak: installed.saturating_add(beside) + (64 << 20) }
    }

    /// Deletes what a download of it has on the drive at `root` so far.
    pub(crate) fn discard(&self, root: &Path) {
        let scratch = root.join(SCRATCH);
        let stem = short_name(&self.file);
        discard_zip(&scratch, &stem);
        Journal::new(&scratch, &stem, 0).remove();
        for folder in iso::working(&scratch, &stem) {
            let _ = fs::remove_dir_all(folder);
        }
        let _ = fs::remove_file(unpacked(&scratch, &stem));
    }

    /// The bytes of an earlier attempt still on the drive at `root`.
    pub fn on_drive(&self, root: &Path) -> u64 {
        if let Some(package) = &self.brew {
            return homebrew::on_drive(package, root);
        }
        let (scratch, stem) = (root.join(SCRATCH), short_name(&self.file));
        let length = |path: &Path| fs::metadata(path).map_or(0, |found| found.len());
        let folders = iso::working(&scratch, &stem).into_iter().filter_map(|folder| fs::read_dir(folder).ok());
        folders.flatten().flatten().map(|entry| length(&entry.path())).sum::<u64>() + length(&unpacked(&scratch, &stem)) + Journal::new(&scratch, &stem, 0).length()
    }

    /// The name without what the tags added, for the installed game.
    pub fn plain_name(&self) -> String {
        if self.kind != Kind::Image {
            return self.name.to_string();
        }
        // A disc image's tags are all in the one pair of brackets at its end.
        let Some((base, tags)) = self.name.rsplit_once(" (") else { return self.name.to_string() };
        let disc = tags.trim_end_matches(')').split(", ").find(|tag| tag.starts_with("Disc "));
        disc.map_or_else(|| base.to_string(), |disc| format!("{base} ({disc})"))
    }
}

/// Whether every word of `query` is in `name`.
pub fn matches(name: &str, query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    query.split_whitespace().all(|word| {
        // Without making a lower case copy of every name.
        let mut starts = name.char_indices().map(|(at, _)| &name[at..]);
        starts.any(|rest| {
            let mut rest = rest.chars().flat_map(char::to_lowercase);
            word.chars().flat_map(char::to_lowercase).all(|letter| rest.next() == Some(letter))
        })
    })
}

fn is_id(tag: &str) -> bool {
    tag.len() == 8 && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A name with its article put first again: "Zombie Game, The".
pub(crate) fn article_first(base: &str) -> Cow<'_, str> {
    for (article, ending) in [("The", ", The"), ("A", ", A"), ("An", ", An")] {
        if let Some(rest) = base.strip_suffix(ending) {
            return format!("{article} {rest}").into();
        }
    }
    base.into()
}

/// What a file's name says of it: what it is called, its kind, and the game an
/// add-on is for.
type Described<'a> = (Cow<'a, str>, Kind, Option<u32>);

/// `name`, borrowed from `file` if that starts with it.
fn kept(file: &'static str, name: Cow<'_, str>) -> Cow<'static, str> {
    match file.get(..name.len()) {
        Some(start) if start == name => start.into(),
        _ => name.into_owned().into(),
    }
}

/// What a file's name says it is: `Name, The (World) (584109C6) (Addon).zip`.
/// A list of languages, such as `En,Fr,Zh-Hant`.
pub(crate) fn is_languages(tag: &str) -> bool {
    tag.split(',').all(|part| part.split('-').next().is_some_and(|code| code.len() == 2 && code.starts_with(|c: char| c.is_ascii_uppercase()) && code.ends_with(|c: char| c.is_ascii_lowercase())))
}

/// A disc image's name, which says which release of the game it is: its region
/// matters, its languages hardly.
fn describe_image(file: &str) -> Option<Described<'_>> {
    // A couple of files have a twin without the ending, which is of no use.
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
    tags.retain(|tag| !is_languages(tag));
    let mut name = article_first(base);
    if !tags.is_empty() {
        name = format!("{name} ({})", tags.join(", ")).into();
    }
    Some((name, Kind::Image, None))
}

fn describe(file: &str) -> Option<Described<'_>> {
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
        name = format!("{name} ({})", extra.join(", ")).into();
    }
    Some((name, kind, tags.iter().find(|t| is_id(t)).and_then(|t| u32::from_str_radix(t, 16).ok())))
}

/// Letters first as people sort them: no regard for case, and none for
/// the marks a name starts with.
fn sort_key(name: &str) -> impl Iterator<Item = char> + '_ {
    name.trim_start_matches(|c: char| !c.is_alphanumeric()).chars().flat_map(char::to_lowercase)
}

/// The files a list names, one a line as its part, size and name, in the order
/// to show them.
fn titles(list: &'static str) -> Vec<Title> {
    let mut found = Vec::with_capacity(list.lines().count());
    found.extend(list.lines().filter_map(|line| {
        let mut fields = line.splitn(4, '\t');
        let (item, size, id, file) = (fields.next()?, fields.next()?.parse().ok()?, fields.next()?, fields.next()?);
        let (name, kind, game) = if item.starts_with(DIGITAL) { describe(file)? } else { describe_image(file)? };
        Some(Title { file: file.into(), name: kept(file, name), kind, item: item.into(), size, game: game.or(u32::from_str_radix(id, 16).ok()), brew: None })
    }));
    found.sort_unstable_by(|a, b| sort_key(&a.name).cmp(sort_key(&b.name)).then_with(|| a.file.cmp(&b.file)));
    found
}

/// Every file of every part. Unpacking and sorting so many takes the console a
/// moment, so it is not for the drawing loop.
pub fn catalogue() -> Vec<Title> {
    static LIST: OnceLock<String> = OnceLock::new();
    titles(LIST.get_or_init(|| {
        // It is part of the program: one that does not unpack is a broken
        // build, which the tests would have caught.
        miniz_oxide::inflate::decompress_to_vec(CATALOGUE).ok().and_then(|list| String::from_utf8(list).ok()).unwrap_or_default()
    }))
}

/// Reads the list on a thread of its own, and puts its discs together.
pub fn catalogue_later(worker: fn()) -> Option<Receiver<(Vec<Title>, Sets, Shop)>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            worker();
            let titles = catalogue();
            let sets = discsets::group(&titles);
            let shop = Shop::new(&titles, &sets);
            let _ = send.send((titles, sets, shop));
        })
        .ok()?;
    Some(answer)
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
        return Ok(Account { email: email.to_string(), name, credentials: Credentials { domain: SITE.to_string(), cookie, ..Credentials::default() } });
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
    (!cookie.is_empty()).then(|| Account { email, name, credentials: Credentials { domain: SITE.to_string(), cookie, ..Credentials::default() } })
}

pub fn save_account(home: &Path, account: &Account) -> io::Result<()> {
    let text = format!("email={}\nname={}\ncookie={}\n", account.email, account.name, account.credentials.cookie);
    fs::write(home.join(ACCOUNT_FILE), text)
}

pub fn forget_account(home: &Path) {
    let _ = fs::remove_file(home.join(ACCOUNT_FILE));
}

/// A name as it is compared: its letters and figures alone, since a package
/// says "Minecraft: Xbox 360 Edition" where its file has a dash.
fn plain(name: &str) -> String {
    name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// The files installed from here that are still on the console: where each was
/// put, or among `games`, the names in the game list, if it has been moved.
/// Each line of the record is a file's name, a tab and where it went; older
/// ones have the name alone.
pub fn installed(home: &Path, games: &[String]) -> Vec<String> {
    let games: Vec<String> = games.iter().map(|name| plain(name)).collect();
    fs::read_to_string(home.join(INSTALLED_FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (file, path) = line.split_once('\t').map_or((line, None), |(file, path)| (file, Some(path)));
            let there = path.is_some_and(|path| Path::new(path).exists()) || describe(file).is_some_and(|(name, ..)| games.contains(&plain(&name)));
            there.then(|| file.to_string())
        })
        .collect()
}

/// Looks on a thread of its own, as a drive can take its time.
pub fn installed_later(home: PathBuf, games: Vec<String>, worker: fn()) -> Option<Receiver<Vec<String>>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            worker();
            let _ = send.send(installed(&home, &games));
        })
        .ok()?;
    Some(answer)
}

pub fn mark_installed(home: &Path, file: &str, at: &Path) {
    let record = fs::read_to_string(home.join(INSTALLED_FILE)).unwrap_or_default();
    let mut lines: Vec<&str> = record.lines().filter(|line| line.split('\t').next() != Some(file)).collect();
    let line = format!("{file}\t{}", at.display());
    lines.push(&line);
    let _ = fs::write(home.join(INSTALLED_FILE), lines.join("\n"));
}

/// How a download is going.
#[derive(Debug)]
pub enum Progress {
    Downloading { done: u64, total: u64 },
    Unpacking { done: u64, total: u64 },
    /// A disc image being turned into a package as it is unpacked.
    Converting { done: u64, total: u64 },
    /// A disc's files being copied into its folder or the drive's content.
    Extracting { done: u64, total: u64 },
    /// What downloads being unpacked, or converted, as it does: `done` is how
    /// far into the download that has got, of `total` bytes.
    Alongside { unpacking: bool, done: u64, total: u64 },
    /// The title id of what is coming, now that some of it is here to say.
    Title(u32),
    /// Something to say of the install.
    Note(&'static str),
    /// Where the file was put, or why it was not. A download that stopped
    /// part way is carried on from there next time.
    Finished(Result<PathBuf, String>),
}

/// What a disc is installed as.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Install {
    /// The game's name.
    pub name: String,
    /// Which disc it is, of a game played from more than one.
    pub disk: Option<u8>,
    /// What that disc is for, where its number does not say.
    pub what: &'static str,
    /// It is sold as a disc that installs or adds to the game.
    pub adds: bool,
}

fn io_text(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => "The drive is full".to_string(),
        _ => format!("The drive said: {error}"),
    }
}

/// A name for a file on the drive: the console's drives are FAT, and names
/// here can be long and have odd marks.
pub(crate) fn short_name(text: &str) -> String {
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

/// The title id in the path of a zip's entry. Indie games are all under one,
/// which is none of theirs.
fn title_in(name: &str) -> Option<u32> {
    let path = path_in_content(name)?;
    let id = u32::from_str_radix(path.iter().next()?.to_str()?, 16).ok()?;
    (id != 0 && id != crate::formats::INDIE_TITLE).then_some(id)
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

/// Several connections at once: a server, or the distance to it, holds one to a
/// speed, 50 to 600 KB/s. As many as would get 9.5 MB/s are wanted, just under
/// what the console's network port takes. More than that lose so much on the way
/// that hardly anything comes, so `parallel` finds how many that is as it goes.
/// The window is 80 MB, so that a late chunk can be had again, or the drive be
/// busy, before anything has to stop.
///
/// Where the unpacking is gets kept every 128 MB, about twelve seconds: what a
/// power cut loses.
const WAY: Way = Way {
    plan: parallel::Plan {
        connections: 24,
        at_most: 60,
        enough: 11_400_000,
        chunk: 512 << 10,
        most: 4,
        window: 160,
        patience: Duration::from_secs(2),
        silence: [Duration::from_secs(10), Duration::from_secs(4)],
        give_up: Duration::from_secs(180),
    },
    kept: 128 << 20,
    worth: 64 << 20,
};
/// Attempts at reading what a zip holds, over all the servers that have it.
const LOOKS: usize = 6;

/// Where a file of a zip is unpacked to before it is known where it goes.
fn unpacked(scratch: &Path, stem: &str) -> PathBuf {
    scratch.join(format!("{stem}.unpacked"))
}

/// Deletes what earlier versions left of a download, which kept the zip and
/// cannot be carried on from.
fn discard_zip(scratch: &Path, stem: &str) {
    for name in ["part", "zip", "vol-done"] {
        let _ = fs::remove_file(scratch.join(format!("{stem}.{name}")));
    }
    for kind in ["zip", "vol"] {
        for piece in 0.. {
            if fs::remove_file(scratch.join(format!("{stem}.{kind}.{piece:02}"))).is_err() {
                break;
            }
        }
    }
}

/// The strings in the answer to a question put to the Archive's metadata.
fn answers(text: &str) -> Vec<String> {
    text.split_once("\"result\"").map_or("", |(_, rest)| rest).split('"').skip(1).step_by(2).map(|word| word.replace("\\/", "/")).collect()
}

/// The addresses of a file at each of the servers that have its item: there
/// are mostly two, and they are not equally fast, nor always both there.
fn copies(origin: &str, title: &Title) -> Vec<String> {
    let ask = |what: &str| {
        let url = format!("{origin}/metadata/{ITEM}{}/{what}", title.item);
        let answer = http::get_within(&url, 64 << 10, Duration::from_secs(10)).ok().filter(|answer| answer.status == 200);
        answer.map(|answer| answers(&String::from_utf8_lossy(&answer.body))).unwrap_or_default()
    };
    // The sign-in goes to these, so they must be the Archive's own.
    let servers: Vec<_> = ask("workable_servers").into_iter().filter(|name| name.ends_with(&format!(".{SITE}")) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b))).collect();
    if servers.is_empty() {
        return Vec::new();
    }
    let Some(folder) = ask("dir").into_iter().find(|folder| folder.starts_with('/')) else { return Vec::new() };
    servers.into_iter().map(|server| format!("https://{server}{folder}/{}", http::encode(&title.file))).collect()
}

/// Whether two addresses are of the same server.
fn same_server(one: &str, other: &str) -> bool {
    let host = |url: &str| url.split('/').nth(2).map(str::to_string);
    host(one) == host(other)
}

/// Finds where the zip is and reads the list of what it holds, from its end.
/// Answers with its address at each server, the files, and where they end.
fn look(origin: &str, title: &Title, credentials: &Credentials, way: &Way, places: &[fn()], stop: &AtomicBool) -> Result<(Vec<String>, Vec<xbox360_zip::Entry>, u64), String> {
    let mut urls = vec![format!("{origin}/download/{ITEM}{}/{}", title.item, http::encode(&title.file))];
    // Asked meanwhile, since every question takes a connection of its own.
    let (origin, of, place) = (origin.to_string(), title.clone(), places.first().copied());
    let mut asking = std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            if let Some(place) = place {
                place();
            }
            copies(&origin, &of)
        })
        .ok();
    let mut take = |urls: &mut Vec<String>| {
        for url in asking.take().and_then(|asking| asking.join().ok()).unwrap_or_default() {
            if !urls.iter().any(|known| same_server(known, &url)) {
                urls.push(url);
            }
        }
    };
    let mut why = String::new();
    for attempt in 0..LOOKS {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_string());
        }
        let at = attempt % urls.len();
        let ranges = http::Ranges::new(&urls[at], credentials).impatient(way.plan.silence[0], way.plan.silence[1]);
        let mut zip = http::Remote::new(ranges, title.size);
        let read = xbox360_zip::listing(&mut zip);
        // Where it was sent on to, so that the connections go there at once.
        urls[at] = zip.url().to_string();
        take(&mut urls);
        match read {
            Ok((entries, end)) => return Ok((urls, entries, end)),
            Err(error) => {
                why = intake::network(&error);
                // Asking again will not make another zip of it.
                if error.kind() == io::ErrorKind::InvalidData {
                    break;
                }
            }
        }
        if attempt + 1 >= urls.len() {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    Err(why)
}

/// The content type of a title update's package.
const UPDATE_CONTENT: u32 = 0x000B_0000;
/// An update is mostly a few megabytes, and may come while a game does: fewer
/// connections, and much less held in memory.
const UPDATE_WAY: Way = Way { plan: parallel::Plan { connections: 8, at_most: 16, window: 32, ..WAY.plan }, ..WAY };

/// An update to be had from the Archive.
#[derive(Clone, Debug)]
pub struct Update {
    /// The item and the zip in it, and what that weighs.
    pub item: String,
    pub file: String,
    pub size: u64,
    /// What it is called in the list of updates.
    pub name: String,
    pub title_id: u32,
    /// The folder it waits in until it is taken into use.
    pub into: PathBuf,
}

/// Takes the files of a zip that are content of the console's, and puts each
/// in its place. Of an update's zip it takes the updates for one title.
struct Files {
    root: PathBuf,
    temp: PathBuf,
    names: Vec<String>,
    /// The file being unpacked, which of them it is, and what there is of it.
    file: Option<BufWriter<File>>,
    at: usize,
    length: u64,
    /// Where the last one went.
    placed: Option<PathBuf>,
    /// For an update: whose it has to be, what was taken, and why the last
    /// that was not was left. `root` is then the folder they go in.
    update: Option<u32>,
    taken: Vec<String>,
    left: Option<&'static str>,
}

impl Files {
    fn new(root: &Path, temp: PathBuf, names: Vec<String>) -> Files {
        Files { root: root.to_path_buf(), temp, names, file: None, at: 0, length: 0, placed: None, update: None, taken: Vec::new(), left: None }
    }

    /// Puts the file just unpacked among the waiting updates, if it is one of
    /// this title's.
    fn take_update(&mut self, title_id: u32) -> io::Result<()> {
        let name = self.names.get(self.at).map_or("", String::as_str);
        let header = path_by_header(&self.temp, name);
        // The header's path: the title, the kind of content and the file.
        let parts: Vec<String> = header.iter().flatten().map(|part| part.to_string_lossy().into_owned()).collect();
        match parts.as_slice() {
            [title, kind, file] if *kind == format!("{UPDATE_CONTENT:08X}") => {
                if *title != format!("{title_id:08X}") {
                    self.left = Some("That update is for another release of the game");
                } else {
                    let to = self.root.join(file);
                    if to.exists() {
                        fs::remove_file(&to)?;
                    }
                    fs::rename(&self.temp, &to)?;
                    self.taken.push(file.clone());
                    return Ok(());
                }
            }
            _ => {}
        }
        fs::remove_file(&self.temp)
    }

    /// Carries on from what [`Sink::save`] gave.
    fn resume(mut self, state: &[u8]) -> Option<Files> {
        let text = std::str::from_utf8(state).ok()?;
        let mut lines = text.splitn(4, '\n');
        let open = lines.next()? == "1";
        self.at = lines.next()?.parse().ok()?;
        self.length = lines.next()?.parse().ok()?;
        self.placed = lines.next().filter(|path| !path.is_empty()).map(PathBuf::from);
        if open {
            let mut file = OpenOptions::new().write(true).open(&self.temp).ok()?;
            if file.metadata().ok()?.len() < self.length {
                return None;
            }
            file.set_len(self.length).ok()?;
            file.seek(SeekFrom::End(0)).ok()?;
            self.file = Some(BufWriter::with_capacity(1 << 20, file));
        }
        Some(self)
    }
}

impl Sink for Files {
    fn start(&mut self, file: usize) -> io::Result<()> {
        (self.at, self.length) = (file, 0);
        self.file = Some(BufWriter::with_capacity(1 << 20, File::create(&self.temp)?));
        Ok(())
    }

    fn take(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.length += bytes.len() as u64;
        self.file.as_mut().map_or(Ok(()), |file| file.write_all(bytes))
    }

    fn end(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.into_inner().map_err(|error| error.into_error())?.sync_all()?;
            if let Some(title_id) = self.update {
                return self.take_update(title_id);
            }
            let name = self.names.get(self.at).map_or("", String::as_str);
            self.placed = Some(place(&self.temp, name, &self.root).map_err(|why| io::Error::new(io::ErrorKind::InvalidData, why))?);
        }
        Ok(())
    }

    fn save(&mut self) -> io::Result<Option<Vec<u8>>> {
        if let Some(file) = &mut self.file {
            file.flush()?;
            file.get_ref().sync_all()?;
        }
        let placed = self.placed.as_ref().map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
        Ok(Some(format!("{}\n{}\n{}\n{placed}", u8::from(self.file.is_some()), self.at, self.length).into_bytes()))
    }
}

/// Gets `title` onto the drive at `root`. What fails is kept, to carry on
/// from; what was stopped is deleted.
#[allow(clippy::too_many_arguments)]
fn run(origin: &str, title: &Title, root: &Path, extract: bool, install: &Install, credentials: &Credentials, way: Way, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let result = attempt(origin, title, root, extract, install, credentials, way, places, stop, send);
    if stop.load(Ordering::Relaxed) && result.is_err() {
        title.discard(root);
        return Err(STOPPED.to_string());
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn attempt(origin: &str, title: &Title, root: &Path, extract: bool, install: &Install, credentials: &Credentials, way: Way, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let scratch = root.join(SCRATCH);
    fs::create_dir_all(&scratch).map_err(intake::text)?;
    let stem = short_name(&title.file);
    discard_zip(&scratch, &stem);
    let image = title.kind == Kind::Image;
    // A download carries on only if it is to be installed the same way.
    let of = (title.size as u32 ^ (title.size >> 32) as u32) << 2 | u32::from(image && install.adds) << 1 | u32::from(image && extract);
    let mut journal = Journal::new(&scratch, &stem, of);
    let kept = journal.read();

    // All of it may be here, and only the last step not have been possible.
    let done = kept.as_ref().is_some_and(|kept| kept.mark.is_none());
    let (urls, mut entries, end) = if done { (Vec::new(), Vec::new(), 0) } else { look(origin, title, credentials, &way, places, stop)? };
    entries.retain(|entry| !entry.is_dir());
    entries.sort_by_key(|entry| entry.offset);
    if entries.is_empty() && !done {
        return Err("The zip held no files".to_string());
    }
    let mut until = end;
    if image && !done {
        // The disc is the biggest file, and what follows it is not wanted.
        let disc = entries.iter().enumerate().max_by_key(|(_, entry)| entry.size).map_or(0, |(number, _)| number);
        until = entries.get(disc + 1).map_or(end, |next| next.offset);
        entries = vec![entries.swap_remove(disc)];
    }
    let names: Vec<String> = entries.iter().map(|entry| entry.name.clone()).collect();
    if let Some(id) = names.iter().find_map(|name| title_in(name)) {
        let _ = send.send(Progress::Title(id));
    }
    let intake = Intake { urls: &urls, credentials, total: title.size, until, entries, way, connections: &places[..places.len().min(2)], writer: places.get(2).copied(), unpacking: !image || install.adds || extract, stop };

    if !image {
        let files = |names| Files::new(root, unpacked(&scratch, &stem), names);
        let (files, mark) = match kept.and_then(|Kept { mark, state }| Some((files(Vec::clone(&names)).resume(&state)?, mark))) {
            Some(kept) => kept,
            None => (files(names), None),
        };
        let (files, journal) = if done && files.placed.is_some() { (files, journal) } else { intake::run(intake, files, mark, journal, send)? };
        journal.remove();
        return files.placed.ok_or_else(|| "The zip held no files".to_string());
    }

    let spent = Cell::new(false);
    let job = iso::Job { root, scratch: &scratch, stem: &stem, name: &install.name, disk: install.disk, what: install.what, adds: install.adds, extract, stop, spent: &spent };
    let kept = kept.and_then(|Kept { mark, state }| Some((iso::Incoming::resume(&job, &state).ok()?, mark)));
    if done && kept.is_none() {
        // What the journal is of has gone: from the start, then.
        journal.remove();
        return attempt(origin, title, root, extract, install, credentials, way, places, stop, send);
    }
    let (incoming, mark) = match kept {
        Some(kept) => kept,
        None => (iso::Incoming::new(&job).map_err(intake::text)?, None),
    };
    let (incoming, journal) = if done { (incoming, journal) } else { intake::run(intake, incoming, mark, journal, send)? };
    let installed = iso::install(
        &job,
        incoming,
        !cfg!(test),
        &mut |done, total| drop(send.send(Progress::Converting { done, total })),
        &mut |done, total| drop(send.send(Progress::Extracting { done, total })),
    );
    // What is left is of no use without what has gone from it.
    if installed.is_ok() || spent.get() {
        title.discard(root);
        journal.remove();
    }
    let installed = installed?;
    if installed.run_once {
        let _ = send.send(Progress::Note(iso::RUN_ONCE));
    }
    Ok(installed.path)
}

/// Gets an update's zip and keeps the updates in it. Nothing is carried on from:
/// they are small, and what is left of a failure would be in the way.
fn update(origin: &str, wanted: &Update, credentials: &Credentials, way: Way, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let title = Title { file: wanted.file.clone().into(), name: wanted.name.clone().into(), kind: Kind::Update, item: wanted.item.clone().into(), size: wanted.size, game: Some(wanted.title_id), brew: None };
    let scratch = wanted.into.join("download");
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(&scratch).map_err(intake::text)?;
    let result = (|| {
        let (urls, mut entries, end) = look(origin, &title, credentials, &way, places, stop)?;
        entries.retain(|entry| !entry.is_dir());
        entries.sort_by_key(|entry| entry.offset);
        let names = entries.iter().map(|entry| entry.name.clone()).collect();
        let mut files = Files::new(&wanted.into, scratch.join("unpacked"), names);
        files.update = Some(wanted.title_id);
        let intake = Intake { urls: &urls, credentials, total: title.size, until: end, entries, way, connections: &places[..places.len().min(2)], writer: places.get(2).copied(), unpacking: true, stop };
        let journal = Journal::new(&scratch, &short_name(&title.file), title.size as u32);
        let (files, _) = intake::run(intake, files, None, journal, send)?;
        for file in &files.taken {
            crate::updates::call(&wanted.into, file, &wanted.name).map_err(io_text)?;
        }
        match files.taken.first() {
            Some(file) => Ok(wanted.into.join(file)),
            None => Err(files.left.unwrap_or("What arrived is not a title update").to_string()),
        }
    })();
    let _ = fs::remove_dir_all(&scratch);
    if stop.load(Ordering::Relaxed) && result.is_err() {
        return Err(STOPPED.to_string());
    }
    result
}

/// Downloads an update on a thread of its own, saying how it goes, as
/// [`start`] does a game.
pub fn start_update(wanted: Update, credentials: Credentials, places: [fn(); 3], stop: Arc<AtomicBool>) -> Option<Receiver<Progress>> {
    let (send, progress) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            places[2]();
            let result = update(&format!("https://{SITE}"), &wanted, &credentials, UPDATE_WAY, &places, &stop, &send);
            let _ = send.send(Progress::Finished(result));
        })
        .ok()?;
    Some(progress)
}

/// Downloads `title` to `root`, a drive, on a thread of its own, saying how it
/// goes. Setting `stop` ends it and deletes what it has. The connections'
/// threads each first run one of the first two `places`, which puts them on a
/// processor; the thread that unpacks what they bring and the one that writes
/// it run the third, out of the way of their decrypting.
pub fn start(title: Title, root: PathBuf, extract: bool, install: Option<Install>, credentials: Credentials, places: [fn(); 3], stop: Arc<AtomicBool>) -> Option<Receiver<Progress>> {
    let (send, progress) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            places[2]();
            let install = install.unwrap_or_else(|| Install { name: title.plain_name(), ..Install::default() });
            let result = run(&format!("https://{SITE}"), &title, &root, extract, &install, &credentials, WAY, &places, &stop, &send);
            let _ = send.send(Progress::Finished(result));
        })
        .ok()?;
    Some(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "digital_part1\t48048592\t\t$1 Zombie Game, The (World) (XBLIG).zip
digital_part1\t351476363\t\t'Splosion Man (World) (XBLA).zip
digital_part6\t287829\t\tAngry Panda Gold (World) (444D07FF) (Addon).zip
digital_part2\t900\t\tBad Wolf (World) (Alt 2) (XBLA).zip
digital_part2\t5\t\t__ia_thumb.jpg
digital_part7\t70\t\tZeta Update (World) (Title Update).zip
";

    #[test]
    fn reads_the_list_and_what_each_file_is() {
        let list = titles(LIST);
        let seen: Vec<_> = list.iter().map(|t| (t.name.as_ref(), t.kind, t.item.strip_prefix(DIGITAL).unwrap())).collect();
        let wanted = [
            ("Angry Panda Gold", Kind::AddOn, "6"),
            ("Bad Wolf (Alt 2)", Kind::Arcade, "2"),
            ("'Splosion Man", Kind::Arcade, "1"),
            ("The $1 Zombie Game", Kind::Indie, "1"),
            ("Zeta Update", Kind::Update, "7"),
        ];
        assert_eq!(seen, wanted);
        assert_eq!(list[0].game, Some(0x444D_07FF));
        assert_eq!(list[2].size, 351_476_363);
    }

    #[test]
    fn the_baked_list_holds_all_seven_parts_and_the_discs() {
        let list = catalogue();
        assert!(list.len() > 17_000, "{}", list.len());
        for part in 1..=7 {
            assert!(list.iter().any(|title| title.item == format!("digital_part{part}")), "part {part}");
        }
        let discs = list.iter().filter(|title| title.kind == Kind::Image).count();
        assert!(discs > 3_300, "{discs}");
    }

    #[test]
    fn a_disc_is_named_for_its_release() {
        let list = titles("a_part1\t7\t\tAlone - The Dark, The (USA, Europe) (En,Fr,De) (Disc 2) (Rev 1).zip\nl\t9\t45410830\tLeft 4 Dead 2 (World) (En,Ja,Zh-Hant).zip\nl\t9\t45410830\tLeft 4 Dead 2 (World) (En,Ja,Zh-Hant)\n");
        let names: Vec<_> = list.iter().map(|t| (t.name.as_ref(), t.plain_name())).collect();
        assert_eq!(names, [("Left 4 Dead 2 (World)", "Left 4 Dead 2".to_string()), ("The Alone - The Dark (USA, Europe, Disc 2, Rev 1)", "The Alone - The Dark (Disc 2)".to_string())]);
        assert!(list.iter().all(|t| t.kind == Kind::Image));
        assert_eq!(list[1].item, "a_part1");
        assert_eq!((list[0].game, list[1].game), (Some(0x4541_0830), None));
        // A folder takes more on the way than a package does.
        let (package, folder) = (list[1].space(false), list[1].space(true));
        assert!(package.peak > 8_800_000_000 && package.installed == 8_800_000_000);
        assert!(folder.peak > 2 * 8_800_000_000);
    }

    #[test]
    fn kinds_and_search() {
        let list = titles(LIST);
        let count = |kind: Kind| list.iter().filter(|t| t.kind == kind).count();
        assert_eq!((count(Kind::Arcade), count(Kind::Indie), count(Kind::AddOn), count(Kind::Update)), (2, 1, 1, 1));
        assert!(list.iter().any(|t| t.matches("zombie GAME")));
        assert!(!list.iter().any(|t| t.matches("zombie plant")));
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
        let account = Account { email: "me@x.org".into(), name: "Me".into(), credentials: Credentials { domain: SITE.into(), cookie: "a=b; c=d".into(), ..Credentials::default() } };
        save_account(&home, &account).unwrap();
        assert_eq!(load_account(&home), Some(account));
        forget_account(&home);
        assert_eq!(load_account(&home), None);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn a_game_deleted_is_no_longer_marked_installed() {
        let home = std::env::temp_dir().join(format!("flux-archive-installed-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        let (a, b) = (home.join("a"), home.join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        let (first, second) = ("First (World) (XBLA).zip", "Second - The Sequel (World) (XBLA).zip");
        mark_installed(&home, first, &a);
        mark_installed(&home, first, &a);
        mark_installed(&home, second, &b);
        assert_eq!(installed(&home, &[]), [first, second]);
        fs::remove_file(&b).unwrap();
        assert_eq!(installed(&home, &[]), [first]);
        // Moved, or recorded without a place: its name in the game list will do.
        assert_eq!(installed(&home, &["Second: The Sequel".to_string()]), [first, second]);
        fs::write(home.join(INSTALLED_FILE), second).unwrap();
        assert!(installed(&home, &[]).is_empty());
        assert_eq!(installed(&home, &["second the sequel".to_string()]), [second]);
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

    use crate::parallel::tests::{Manner, Server, noise, serve};

    /// The console's way, small enough for the discs here.
    const SMALL: Way = Way {
        plan: parallel::Plan { connections: 6, at_most: 6, enough: 0, chunk: 20_000, most: 2, window: 24, patience: Duration::from_millis(300), silence: [Duration::from_millis(1500), Duration::from_millis(500)], give_up: Duration::from_millis(1200) },
        kept: 200_000,
        worth: 300_000,
    };

    fn title(file: &str, kind: Kind, zip: &[u8]) -> Title {
        Title { file: file.to_string().into(), name: file.trim_end_matches(".zip").to_string().into(), kind, item: "digital_part1".into(), size: zip.len() as u64, game: None, brew: None }
    }

    /// A folder to install to, empty and removed after.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Root {
            let root = std::env::temp_dir().join(format!("flux-archive-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            Root(root)
        }

        /// What is left where downloads are worked with.
        fn left(&self) -> usize {
            fs::read_dir(self.0.join(SCRATCH)).map_or(0, Iterator::count)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Installs `title` from `server`, answering also with what was said.
    fn get(server: &Server, title: &Title, root: &Root, extract: bool, adds: bool, stop: bool) -> (Result<PathBuf, String>, Vec<Progress>) {
        let (send, progress) = mpsc::channel();
        let install = Install { name: "Some Disc".to_string(), adds, ..Install::default() };
        let result = run(&server.origin, title, &root.0, extract, &install, &Credentials::default(), SMALL, &[], &AtomicBool::new(stop), &send);
        drop(send);
        (result, progress.try_iter().collect())
    }

    #[test]
    fn unpacks_packages_into_the_content_folder_by_their_own_headers() {
        let root = Root::new("content");
        let mut first = package(0x4D53_07E6, 0x000D_0000);
        first.extend(noise(900_000));
        let second = package(0x5841_09C6, 0x0000_0002);
        let zip = zip_files(&[("A5B3C1D2", &first, false), ("empty/", b"", false), ("ABCDEF0123", &second, true)]);
        let title = title("Some Game (World) (XBLA).zip", Kind::Arcade, &zip);
        let server = serve(zip, Manner::Good);
        let (placed, seen) = get(&server, &title, &root, false, false, false);
        assert_eq!(placed.unwrap(), root.0.join("Content/0000000000000000/584109C6/00000002/ABCDEF0123"));
        assert!(fs::read(root.0.join("Content/0000000000000000/4D5307E6/000D0000/A5B3C1D2")).unwrap() == first);
        assert_eq!(root.left(), 0);
        assert!(seen.iter().any(|p| matches!(p, Progress::Downloading { done, total } if done == total)));
        assert!(seen.iter().any(|p| matches!(p, Progress::Alongside { unpacking: true, done, total } if done == total)));

        // Stopped, it leaves nothing.
        let _ = fs::remove_dir_all(root.0.join("Content"));
        assert_eq!(get(&server, &title, &root, false, false, true).0.unwrap_err(), STOPPED);
        assert!(!root.0.join("Content").exists());
        assert_eq!(root.left(), 0);
    }

    /// Downloads cut off at several places, each carried on from where it was.
    #[test]
    fn carries_on_where_it_left_off() {
        let mut data = package(0x4D53_07E6, 0x000D_0000);
        data.extend(noise(2_500_000));
        let (partition, pack) = crate::iso::tests::installing_disc(2_500_000);
        let (game, big) = crate::iso::tests::disc(2_500_000);
        let cases: [(&str, Kind, Vec<u8>, bool, bool, &str, &[u8]); 4] = [
            ("Arcade.zip", Kind::Arcade, zip_files(&[("A5B3C1D2", &data, true)]), false, false, "Content/0000000000000000/4D5307E6/000D0000/A5B3C1D2", &data),
            ("Installs.zip", Kind::Image, zip_files(&[("Game.iso", &partition, false)]), false, true, "Content/0000000000000000/4D5307E6/00000002/PACK", &pack),
            ("Folder.zip", Kind::Image, zip_files(&[("Game.iso", &game, true)]), true, false, "Games/Some Disc/data/big.bin", &big),
            ("Package.zip", Kind::Image, zip_files(&[("Game.iso", &game, false)]), false, false, "Content/0000000000000000/4D5307E6/00007000/1234ABCD.data/Data0000", &[]),
        ];
        for (file, kind, zip, extract, adds, at, holds) in cases {
            let (root, whole) = (Root::new("again"), Root::new("whole"));
            let title = title(file, kind, &zip);
            get(&serve(zip.clone(), Manner::Good), &title, &whole, extract, adds, false).0.unwrap();
            let wanted = fs::read(whole.0.join(at)).unwrap();
            assert!(holds.is_empty() || wanted == holds, "{file}");

            let mut from = 0;
            for reached in [200_000, 600_000] {
                let server = serve(zip.clone(), Manner::GoneAfter(900_000));
                assert!(get(&server, &title, &root, extract, adds, false).0.is_err(), "{file}");
                assert!(!root.0.join(at).exists());
                assert!(title.on_drive(&root.0) > 0);
                if from > 0 {
                    // Nothing far before where it had got to was asked for.
                    assert!(server.least_asked() >= from, "{file}: {} < {from}", server.least_asked());
                }
                from = reached;
            }
            let server = serve(zip.clone(), Manner::Good);
            get(&server, &title, &root, extract, adds, false).0.unwrap();
            assert!(server.least_asked() >= from, "{file}: {} < {from}", server.least_asked());
            assert!(fs::read(root.0.join(at)).unwrap() == wanted, "{file}");
            assert_eq!(root.left(), 0, "{file}");
        }
    }

    #[test]
    fn what_an_earlier_version_left_is_cleared_away() {
        let root = Root::new("earlier");
        let (partition, _) = crate::iso::tests::disc(200_000);
        let zip = zip_files(&[("Game.iso", &partition, true)]);
        let title = title("Some Disc (USA).zip", Kind::Image, &zip);
        let (scratch, stem) = (root.0.join(SCRATCH), short_name(&title.file));
        fs::create_dir_all(&scratch).unwrap();
        for name in ["zip.00", "zip.01", "vol.00", "vol-done"] {
            fs::write(scratch.join(format!("{stem}.{name}")), b"half").unwrap();
        }
        get(&serve(zip, Manner::Good), &title, &root, false, false, false).0.unwrap();
        assert_eq!(root.left(), 0);
    }

    #[test]
    fn stopping_a_disc_deletes_all_it_had() {
        let root = Root::new("stop");
        let title = title("Big Disc (USA).zip", Kind::Image, b"");
        let (scratch, stem) = (root.0.join(SCRATCH), short_name(&title.file));
        fs::create_dir_all(scratch.join(format!("{stem}.god"))).unwrap();
        for name in [".zip.00", ".vol.00", ".vol-done", ".god/Data0000", ".log0", ".log1"] {
            fs::write(scratch.join(format!("{stem}{name}")), b"half").unwrap();
        }
        assert_eq!(get(&serve(Vec::new(), Manner::Good), &title, &root, false, false, true).0.unwrap_err(), STOPPED);
        assert_eq!(root.left(), 0);
    }

    #[test]
    fn a_disc_becomes_a_package_however_it_was_zipped() {
        let root = Root::new("package");
        let (partition, _) = crate::iso::tests::disc(1_500_000);
        let at = root.0.join("Content/0000000000000000/4D5307E6/00007000/1234ABCD");
        let mut parts = Vec::new();
        // The disc is not always the first in the zip, nor the last.
        for packed in [true, false] {
            let _ = fs::remove_dir_all(&root.0);
            let zip = zip_files(&[("read me.txt", b"hello", true), ("Game.iso", &partition, packed), ("Game.dvd", b"LayerBreak", false)]);
            let title = title("Some Disc (USA).zip", Kind::Image, &zip);
            assert_eq!(get(&serve(zip, Manner::Good), &title, &root, false, false, false).0.unwrap(), at);
            assert_eq!(root.left(), 0);
            parts.push(fs::read(at.with_file_name("1234ABCD.data").join("Data0000")).unwrap());
        }
        assert!(parts[0] == parts[1]);

        // A zip that does not hold what it says is not installed.
        let _ = fs::remove_dir_all(&root.0);
        let mut zip = zip_files(&[("Game.iso", &partition, false)]);
        let middle = zip.len() / 2;
        zip[middle] ^= 1;
        let title = title("Some Disc (USA).zip", Kind::Image, &zip);
        let why = get(&serve(zip, Manner::Good), &title, &root, false, false, false).0.unwrap_err();
        assert!(why.contains("checksum"), "{why}");
        assert!(!root.0.join("Content").exists());
    }

    #[test]
    fn what_only_fills_a_disc_up_is_not_downloaded() {
        let (mut partition, big) = crate::iso::tests::disc(1_000_000);
        partition.extend(noise(6_000_000));
        let zip = zip_files(&[("Game.iso", &partition, true)]);
        let title = title("Small Game (USA).zip", Kind::Image, &zip);
        for (extract, at) in [(false, "Content/0000000000000000/4D5307E6/00007000/1234ABCD"), (true, "Games/Some Disc/default.xex")] {
            let root = Root::new("filler");
            let server = serve(zip.clone(), Manner::Good);
            let (placed, seen) = get(&server, &title, &root, extract, false, false);
            assert_eq!(placed.unwrap(), root.0.join(at));
            assert!(server.sent() < zip.len() as u64 * 2 / 3, "{} of {}", server.sent(), zip.len());
            // The screen is told of less to come, once that is known.
            assert!(seen.iter().any(|p| matches!(p, Progress::Downloading { done, total } if done == total)));
            if extract {
                assert!(fs::read(root.0.join("Games/Some Disc/data/big.bin")).unwrap() == big);
            } else {
                let part = fs::metadata(root.0.join(at).with_file_name("1234ABCD.data").join("Data0000")).unwrap().len();
                assert!(part.is_multiple_of(4096) && part < 5_000_000, "{part}");
            }
            assert_eq!(root.left(), 0);
        }
    }

    #[test]
    fn an_update_keeps_only_this_titles_updates_and_names_them() {
        let root = Root::new("update");
        let into = root.0.join("TitleUpdates/4D5307E6");
        let mut ours = package(0x4D53_07E6, 0x000B_0000);
        ours.extend(noise(400_000));
        let add_on = package(0x4D53_07E6, 0x0000_0002);
        let zip = zip_files(&[("readme.txt", b"hello", false), ("Cache/TU_OURS", &ours, true), ("NOT_AN_UPDATE", &add_on, true)]);
        let server = serve(zip.clone(), Manner::Good);
        let wanted = |title_id| Update { item: "title-updates".into(), file: "Halo 3 (World) (v3).zip".into(), size: zip.len() as u64, name: "Title Update 3 · World".into(), title_id, into: into.clone() };
        let get = |title_id, stop| update(&server.origin, &wanted(title_id), &Credentials::default(), SMALL, &[], &AtomicBool::new(stop), &mpsc::channel().0);
        let files = || {
            let mut files: Vec<_> = fs::read_dir(&into).unwrap().map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect();
            files.sort();
            files
        };
        assert_eq!(get(0x4D53_07E6, false).unwrap(), into.join("TU_OURS"));
        assert!(fs::read(into.join("TU_OURS")).unwrap() == ours);
        // Nothing else is left, and it goes by the name it was offered under.
        assert_eq!(files(), ["TU_OURS", "names.txt"]);
        assert_eq!(fs::read_to_string(into.join("names.txt")).unwrap(), "TU_OURS=Title Update 3 · World");

        let _ = fs::remove_dir_all(&into);
        assert!(get(0x1111_1111, false).unwrap_err().contains("another release"));
        assert!(files().is_empty());
        assert_eq!(get(0x4D53_07E6, true).unwrap_err(), STOPPED);
        assert!(files().is_empty());
    }

    #[test]
    fn a_server_that_refuses_is_believed() {
        let root = Root::new("refused");
        let title = title("Some Game (World) (XBLA).zip", Kind::Arcade, &[0; 100_000]);
        let why = get(&serve(vec![0; 100_000], Manner::Refusing), &title, &root, false, false, false).0.unwrap_err();
        assert!(why.contains("sign in again"), "{why}");
    }

    #[test]
    fn reads_what_the_metadata_answers() {
        assert_eq!(answers(r#"{"result":["ia800406.us.archive.org","ia600406.us.archive.org"]}"#), ["ia800406.us.archive.org", "ia600406.us.archive.org"]);
        assert_eq!(answers(r#"{"result":"\/33\/items\/some_item"}"#), ["/33/items/some_item"]);
        assert!(answers(r#"{"error":"no such item"}"#).is_empty());
        assert!(same_server("https://a.archive.org/1/x", "https://a.archive.org/2/y"));
        assert!(!same_server("https://a.archive.org/1/x", "https://b.archive.org/1/x"));
    }

    /// A zip of these files, each deflated or stored.
    fn zip_files(files: &[(&str, &[u8], bool)]) -> Vec<u8> {
        let (mut zip, mut list) = (Vec::new(), Vec::new());
        for (name, data, deflate) in files {
            let packed = if *deflate { miniz_oxide::deflate::compress_to_vec(data, 1) } else { data.to_vec() };
            let offset = zip.len() as u32;
            let mut shared = vec![20, 0, 0, 0, if *deflate { 8 } else { 0 }, 0, 0, 0, 0, 0];
            for number in [crc32fast::hash(data), packed.len() as u32, data.len() as u32] {
                shared.extend_from_slice(&number.to_le_bytes());
            }
            shared.extend_from_slice(&(name.len() as u16).to_le_bytes());
            shared.extend_from_slice(&[0, 0]);
            zip.extend_from_slice(b"PK\x03\x04");
            zip.extend_from_slice(&shared);
            zip.extend_from_slice(name.as_bytes());
            zip.extend_from_slice(&packed);
            list.extend_from_slice(b"PK\x01\x02\x14\x00");
            list.extend_from_slice(&shared);
            list.extend_from_slice(&[0; 10]);
            list.extend_from_slice(&offset.to_le_bytes());
            list.extend_from_slice(name.as_bytes());
        }
        let at = zip.len() as u32;
        zip.extend_from_slice(&list);
        zip.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        for count in [files.len() as u16; 2] {
            zip.extend_from_slice(&count.to_le_bytes());
        }
        zip.extend_from_slice(&(list.len() as u32).to_le_bytes());
        zip.extend_from_slice(&at.to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        zip
    }
}
