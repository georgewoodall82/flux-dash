//! Games from the Internet Archive: what its collection holds, signing in to
//! it, and fetching one of its files. A file is downloaded to the drive, unpacked, and
//! put where the console looks for its content.
//!
//! The archive wants HTTPS (`xbox360-tls`) and, for these files, an account.
//! Signing in sends the email and password once, to `xauthn`, which answers
//! with the cookies the site gives a browser. Only they are kept, so that the
//! password never is.

use std::borrow::Cow;
use std::fs::{self, File};
use std::io::{self, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::covers::objects;
use crate::discsets::{self, Sets};
use crate::homebrew;
use crate::http::{self, Credentials};
use crate::iso;
use crate::pieces::{self, Pieces};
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
/// Where, on the drive, what is being downloaded waits.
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

/// A part of the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    /// Every game, which is all but what adds to one.
    All,
    Discs,
    Arcade,
    Indie,
    AddOns,
    Updates,
}

impl Section {
    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Discs => "Discs",
            Self::Arcade => "Arcade",
            Self::Indie => "Indie",
            Self::AddOns => "Add-ons",
            Self::Updates => "Title updates",
        }
    }

    pub fn holds(self, kind: Kind) -> bool {
        match self {
            Self::All => !matches!(kind, Kind::AddOn | Kind::Update),
            Self::Discs => kind == Kind::Image,
            Self::Arcade => kind == Kind::Arcade,
            Self::Indie => kind == Kind::Indie,
            Self::AddOns => kind == Kind::AddOn,
            Self::Updates => kind == Kind::Update,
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
    /// The game an add-on is for, if the file's name says.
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
        let image = self.kind == Kind::Image;
        let installed = if image { DISC_BYTES } else { self.size };
        // The zip and what comes out of it are side by side for a while. For a
        // folder, what is written out to take the files from stays until all
        // of them are copied, when the zip has gone.
        let beside = if image && extract { self.size.max(installed) } else { self.size };
        Space { download: self.size, installed, peak: installed.saturating_add(beside) + (64 << 20) }
    }

    /// Deletes what a download of it has on the drive at `root` so far.
    pub(crate) fn discard(&self, root: &Path) {
        let scratch = root.join(SCRATCH);
        let stem = short_name(&self.file);
        self.zip_pieces(&scratch).remove();
        if self.kind == Kind::Image {
            iso::forget(&scratch, &stem);
            for folder in iso::working(&scratch, &stem) {
                let _ = fs::remove_dir_all(folder);
            }
        } else {
            let _ = fs::remove_file(scratch.join(format!("{stem}.zip")));
            let _ = fs::remove_file(scratch.join(format!("{stem}.unpacked")));
        }
    }

    /// The bytes of an earlier attempt still on the drive at `root`.
    pub fn on_drive(&self, root: &Path) -> u64 {
        if let Some(package) = &self.brew {
            return homebrew::on_drive(package, root);
        }
        let scratch = root.join(SCRATCH);
        let zip = self.zip_pieces(&scratch).length();
        if self.kind == Kind::Image { zip + iso::written(&scratch, &short_name(&self.file)) } else { zip }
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

    /// Where its download waits: a disc image is bigger than the drive holds
    /// in one file.
    fn zip_pieces(&self, scratch: &Path) -> Pieces {
        let stem = short_name(&self.file);
        match self.kind {
            Kind::Image => Pieces::new(scratch.join(format!("{stem}.zip")), pieces::PIECE),
            _ => Pieces::whole(scratch.join(format!("{stem}.part"))),
        }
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
fn article_first(base: &str) -> Cow<'_, str> {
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
        let mut fields = line.splitn(3, '\t');
        let (item, size, file) = (fields.next()?, fields.next()?.parse().ok()?, fields.next()?);
        let (name, kind, game) = if item.starts_with(DIGITAL) { describe(file)? } else { describe_image(file)? };
        Some(Title { file: file.into(), name: kept(file, name), kind, item: item.into(), size, game, brew: None })
    }));
    found.sort_unstable_by(|a, b| sort_key(&a.name).cmp(sort_key(&b.name)).then_with(|| a.file.cmp(&b.file)));
    found
}

/// Every file of every part. Unpacking and sorting so many takes the console a
/// moment, so it is not for the drawing loop.
pub fn catalogue() -> Vec<Title> {
    static LIST: OnceLock<String> = OnceLock::new();
    titles(LIST.get_or_init(|| {
        let mut list = String::new();
        // It is part of the program: one that does not unpack is a broken
        // build, which the tests would have caught.
        let _ = flate2::read::DeflateDecoder::new(CATALOGUE).read_to_string(&mut list);
        list
    }))
}

/// Reads the list on a thread of its own, and puts its discs together.
pub fn catalogue_later(worker: fn()) -> Option<Receiver<(Vec<Title>, Sets)>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .spawn(move || {
            worker();
            let titles = catalogue();
            let sets = discsets::group(&titles);
            let _ = send.send((titles, sets));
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
/// holds one connection to a speed, to as little as 50 KB/s, so there are many
/// and their chunks are small enough not to take long at that.
const PLAN: parallel::Plan = parallel::Plan { connections: 32, chunk: 512 << 10, window: 128, patience: Duration::from_secs(2) };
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

/// Parts of a download that may wait to be converted: past that, downloading
/// waits for the converting.
const FED: usize = 32;

/// Where a download passes what comes of it, to be converted as it does.
type Feed = Option<mpsc::SyncSender<Option<Vec<u8>>>>;

/// The file a download goes to, what is written also going to its `feed`.
struct Fed<'a> {
    file: BufWriter<pieces::Writer>,
    feed: &'a mut Feed,
}

impl<'a> Fed<'a> {
    fn new(pieces: &Pieces, feed: &'a mut Feed) -> Fed<'a> {
        // With a converter writing to the same drive, it moves between the two
        // less often for being given more at a time.
        let held = if feed.is_some() { 4 << 20 } else { 0 };
        Fed { file: BufWriter::with_capacity(held, pieces.append()), feed }
    }

    /// Sees that all of it is on the drive.
    fn sync(&mut self) -> io::Result<()> {
        self.file.flush()?;
        self.file.get_mut().sync()
    }
}

impl Write for Fed<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let taken = self.file.write(bytes)?;
        // A converter that has given up is not waited for.
        if let Some(feed) = self.feed
            && feed.send(Some(bytes[..taken].to_vec())).is_err()
        {
            *self.feed = None;
        }
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[allow(clippy::too_many_arguments)]
fn download(origin: &str, title: &Title, credentials: &Credentials, pieces: &Pieces, plan: parallel::Plan, places: &[fn()], stop: &AtomicBool, feed: &mut Feed, send: &Sender<Progress>) -> Result<(), String> {
    let url = format!("{origin}/download/{ITEM}{}/{}", title.item, http::encode(&title.file));
    let mut have = pieces.length();
    if have > title.size {
        pieces.remove();
        have = 0;
    }
    let total = title.size;
    // What is left of a small file goes over one connection.
    if total - have > plan.chunk {
        let mut file = Fed::new(pieces, feed);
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
            Ok(()) => return file.sync().map_err(io_text),
            Err(failure) => {
                let _ = file.sync();
                match failure {
                    parallel::Failure::Stopped => return Err(STOPPED.to_string()),
                    parallel::Failure::Refused(status) => return Err(refusal(status)),
                    parallel::Failure::Network(error) => return Err(explain(&error)),
                    parallel::Failure::Write(error) => return Err(io_text(error)),
                    parallel::Failure::Unranged => have = pieces.length(),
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
    if have == 0 {
        // What a converter was given is coming again: that is off.
        if pieces.length() > 0 {
            *feed = None;
        }
        pieces.remove();
    }
    let mut file = Fed::new(pieces, feed);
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
    file.sync().map_err(io_text)?;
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

/// Gets `title` onto the drive at `root`. What fails is kept, to carry on
/// from; what was stopped is deleted.
#[allow(clippy::too_many_arguments)]
fn run(origin: &str, title: &Title, root: &Path, extract: bool, install: &Install, credentials: &Credentials, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let result = attempt(origin, title, root, extract, install, credentials, places, stop, send);
    if stop.load(Ordering::Relaxed) && result.is_err() {
        title.discard(root);
        return Err(STOPPED.to_string());
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn attempt(origin: &str, title: &Title, root: &Path, extract: bool, install: &Install, credentials: &Credentials, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let scratch = root.join(SCRATCH);
    fs::create_dir_all(&scratch).map_err(io_text)?;
    let stem = short_name(&title.file);
    let pieces = title.zip_pieces(&scratch);
    if title.kind == Kind::Image {
        // What an attempt at a folder left behind is in a package's way.
        if !extract {
            iso::forget(&scratch, &stem);
        }
        // Written out for a folder already, the zip is not needed again.
        let unpacked = extract && iso::unpacked(&scratch, &stem);
        if !unpacked && pieces.length() != title.size {
            // A package can be made of a disc as it comes, from its start.
            if !extract && pieces.length() == 0 {
                return fetch_and_convert(origin, title, root, &scratch, &stem, &pieces, install, credentials, places, stop, send);
            }
            download(origin, title, credentials, &pieces, PLAN, connections(places), stop, &mut None, send)?;
        }
        return install_image(install, root, &scratch, &stem, &pieces, extract, places, stop, send);
    }
    let zip = scratch.join(format!("{stem}.zip"));
    if !zip.is_file() {
        download(origin, title, credentials, &pieces, PLAN, connections(places), stop, &mut None, send)?;
        fs::rename(scratch.join(format!("{stem}.part")), &zip).map_err(io_text)?;
    }
    let _ = send.send(Progress::Unpacking { done: 0, total: title.size });
    let placed = unpack(&zip, root, &scratch, &stem, stop, send)?;
    let _ = fs::remove_file(&zip);
    Ok(placed)
}

/// The places the connections' threads go, of those there are for a download.
fn connections(places: &[fn()]) -> &[fn()] {
    &places[..places.len().min(2)]
}

/// Makes a game of the downloaded disc image, and lets the download go.
#[allow(clippy::too_many_arguments)]
fn install_image(install: &Install, root: &Path, scratch: &Path, stem: &str, zip: &Pieces, extract: bool, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let job = iso::Job { zip, root, scratch, stem, name: &install.name, disk: install.disk, what: install.what, adds: install.adds, stop, place: places.get(2).copied(), read_place: places.get(1).copied() };
    let placed = if extract {
        iso::to_folder(
            &job,
            &mut |done, total| drop(send.send(Progress::Unpacking { done, total })),
            &mut |done, total| drop(send.send(Progress::Extracting { done, total })),
        )?
    } else {
        convert(&job, None, send)?
    };
    Ok(finished(placed, zip, send))
}

/// Makes a package of the disc of `job`, from the zip as it comes if `live`
/// gives it, saying how far it is.
fn convert(job: &iso::Job, live: Option<iso::Live>, send: &Sender<Progress>) -> Result<iso::Installed, String> {
    // A disc that installs is unpacked, not converted.
    let adds = job.adds;
    let told = &mut |done, total| drop(send.send(if adds { Progress::Unpacking { done, total } } else { Progress::Converting { done, total } }));
    let copying = &mut |done, total| drop(send.send(Progress::Extracting { done, total }));
    match live {
        Some(live) => iso::to_package_live(job, live, true, told, copying),
        None => iso::to_package(job, true, told, copying),
    }
}

/// Lets go of the download of a disc now installed, and gives where it went.
fn finished(placed: iso::Installed, zip: &Pieces, send: &Sender<Progress>) -> PathBuf {
    zip.remove();
    if placed.run_once {
        let _ = send.send(Progress::Note(iso::RUN_ONCE));
    }
    placed.path
}

/// Downloads a disc and makes a package of it at the same time, so that the
/// converting takes little time of its own. The zip is kept on the drive all
/// the same: if the converting fails, or the zip cannot be followed, it is
/// done again from there.
#[allow(clippy::too_many_arguments)]
fn fetch_and_convert(origin: &str, title: &Title, root: &Path, scratch: &Path, stem: &str, zip: &Pieces, install: &Install, credentials: &Credentials, places: &[fn()], stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let (feed, chunks) = mpsc::sync_channel(FED);
    let fetched = Arc::new(AtomicBool::new(false));
    let live = iso::Live::new(chunks, fetched.clone());
    // The disc is unpacked on the processor that otherwise writes it, away from
    // the connections' decrypting, and written beside them.
    let job = iso::Job { zip, root, scratch, stem, name: &install.name, disk: install.disk, what: install.what, adds: install.adds, stop, place: places.first().copied(), read_place: places.get(1).copied() };
    let (unpacking, told) = (places.get(2).copied(), send.clone());
    std::thread::scope(|scope| {
        let job = &job;
        let converter = std::thread::Builder::new().stack_size(STACK).spawn_scoped(scope, move || {
            if let Some(place) = unpacking {
                place();
            }
            convert(job, Some(live), &told)
        });
        let mut feed = Some(feed);
        let downloaded = download(origin, title, credentials, zip, PLAN, connections(places), stop, &mut feed, send);
        if downloaded.is_ok() {
            fetched.store(true, Ordering::Relaxed);
            if let Some(feed) = &feed {
                let _ = feed.send(None);
            }
        }
        drop(feed);
        let converted = converter.map_err(|_| "A thread could not be started".to_string()).and_then(|thread| thread.join().map_err(|_| "Converting the disc failed".to_string())?);
        downloaded?;
        match converted {
            Ok(placed) => Ok(finished(placed, zip, send)),
            // All of it is there to be converted the usual way.
            Err(why) if !stop.load(Ordering::Relaxed) && zip.length() == title.size => {
                http::remember(&format!("archive: not converted as it came ({why}): converting it now"));
                install_image(install, root, scratch, stem, zip, false, places, stop, send)
            }
            Err(why) => Err(why),
        }
    })
}

/// Downloads `title` to `root`, a drive, on a thread of its own, saying how it
/// goes. Setting `stop` ends it and deletes what it has. The thread, and each
/// connection's, first runs one of the first two `places`, which puts it on a
/// processor; the thread writing a converted disc runs the third.
pub fn start(title: Title, root: PathBuf, extract: bool, install: Option<Install>, credentials: Credentials, places: [fn(); 3], stop: Arc<AtomicBool>) -> Option<Receiver<Progress>> {
    let (send, progress) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            places[0]();
            let install = install.unwrap_or_else(|| Install { name: title.plain_name(), ..Install::default() });
            let result = run(&format!("https://{SITE}"), &title, &root, extract, &install, &credentials, &places, &stop, &send);
            let _ = send.send(Progress::Finished(result));
        })
        .ok()?;
    Some(progress)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = "digital_part1\t48048592\t$1 Zombie Game, The (World) (XBLIG).zip
digital_part1\t351476363\t'Splosion Man (World) (XBLA).zip
digital_part6\t287829\tAngry Panda Gold (World) (444D07FF) (Addon).zip
digital_part2\t900\tBad Wolf (World) (Alt 2) (XBLA).zip
digital_part2\t5\t__ia_thumb.jpg
digital_part7\t70\tZeta Update (World) (Title Update).zip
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
        let list = titles("a_part1\t7\tAlone - The Dark, The (USA, Europe) (En,Fr,De) (Disc 2) (Rev 1).zip\nl\t9\tLeft 4 Dead 2 (World) (En,Ja,Zh-Hant).zip\nl\t9\tLeft 4 Dead 2 (World) (En,Ja,Zh-Hant)\n");
        let names: Vec<_> = list.iter().map(|t| (t.name.as_ref(), t.plain_name())).collect();
        assert_eq!(names, [("Left 4 Dead 2 (World)", "Left 4 Dead 2".to_string()), ("The Alone - The Dark (USA, Europe, Disc 2, Rev 1)", "The Alone - The Dark (Disc 2)".to_string())]);
        assert!(list.iter().all(|t| t.kind == Kind::Image && Section::Discs.holds(t.kind) && Section::All.holds(t.kind)));
        assert_eq!(list[1].item, "a_part1");
        // A folder takes more on the way than a package does.
        let (package, folder) = (list[1].space(false), list[1].space(true));
        assert!(package.peak > 8_800_000_000 && package.installed == 8_800_000_000);
        assert!(folder.peak > 2 * 8_800_000_000);
    }

    #[test]
    fn sections_and_search() {
        let list = titles(LIST);
        let count = |section: Section| list.iter().filter(|t| section.holds(t.kind)).count();
        assert_eq!((count(Section::All), count(Section::Arcade), count(Section::Indie), count(Section::AddOns), count(Section::Updates)), (3, 2, 1, 1, 1));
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
        let account = Account { email: "me@x.org".into(), name: "Me".into(), credentials: Credentials { domain: SITE.into(), cookie: "a=b; c=d".into() } };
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
        let title = Title { file: "Big (World) (XBLA).zip".into(), name: "Big".into(), kind: Kind::Arcade, item: "digital_part1".into(), size: body.len() as u64, game: None, brew: None };
        let part = dir.join("big.part");
        let pieces = Pieces::whole(part.clone());
        let (send, _progress) = mpsc::channel();
        let plan = parallel::Plan { connections: 2, chunk: 10_000, window: 4, patience: Duration::from_secs(3) };
        download(&origin, &title, &Credentials::default(), &pieces, plan, &[], &AtomicBool::new(false), &mut None, &send).unwrap();
        assert_eq!(fs::read(&part).unwrap(), body);
        assert_eq!(asked.lock().unwrap().last().unwrap(), "None");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn downloads_unpacks_installs_and_carries_on_where_it_left_off() {
        let root = std::env::temp_dir().join(format!("flux-archive-run-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let mut data = package(0x4D53_07E6, 0x000D_0000);
        data.extend((0..300_000u32).map(|i| (i * 7 % 251) as u8));
        let zip = zip_of(b"A5B3C1D2", &data);
        let (origin, asked) = serve(zip.clone());
        let title = Title { file: "Some Game (World) (XBLA).zip".into(), name: "Some Game".into(), kind: Kind::Arcade, item: "digital_part1".into(), size: zip.len() as u64, game: None, brew: None };
        let none = Credentials::default();

        // A download cut off half way left its part behind.
        let scratch = root.join(SCRATCH);
        fs::create_dir_all(&scratch).unwrap();
        let part = scratch.join(format!("{}.part", short_name(&title.file)));
        fs::write(&part, &zip[..100_000]).unwrap();

        let (send, progress) = mpsc::channel();
        let stop = AtomicBool::new(false);
        let placed = run(&origin, &title, &root, false, &Install::default(), &none, &[], &stop, &send).unwrap();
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
        let placed = run(&plain, &title, &root, false, &Install::default(), &none, &[], &stop, &send).unwrap();
        assert_eq!(fs::read(&placed).unwrap(), data);

        // A stopped download leaves nothing behind.
        let _ = fs::remove_dir_all(root.join("Content"));
        fs::write(&part, &zip[..50_000]).unwrap();
        stop.store(true, Ordering::Relaxed);
        let (send, _progress) = mpsc::channel();
        assert_eq!(run(&origin, &title, &root, false, &Install::default(), &none, &[], &stop, &send).unwrap_err(), STOPPED);
        assert!(!root.join("Content").exists());
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn stopping_a_disc_deletes_all_it_had() {
        let root = std::env::temp_dir().join(format!("flux-archive-stop-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let title = Title { file: "Big Disc (USA).zip".into(), name: "Big Disc (USA)".into(), kind: Kind::Image, item: "s_part1".into(), size: 3 << 30, game: None, brew: None };
        let scratch = root.join(SCRATCH);
        let stem = short_name(&title.file);
        fs::create_dir_all(scratch.join(format!("{stem}.god"))).unwrap();
        // Pieces of the download, what was written out, and parts converted.
        for name in [".zip.00", ".zip.01", ".vol.00", ".vol-done", ".god/Data0000"] {
            fs::write(scratch.join(format!("{stem}{name}")), b"half").unwrap();
        }
        let (send, _progress) = mpsc::channel();
        let stop = AtomicBool::new(true);
        // No server is there: it is stopped before one is needed, or fails.
        assert_eq!(run("http://127.0.0.1:9", &title, &root, false, &Install::default(), &Credentials::default(), &[], &stop, &send).unwrap_err(), STOPPED);
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn converts_a_disc_as_it_downloads() {
        let root = std::env::temp_dir().join(format!("flux-archive-live-{}", std::process::id()));
        let (partition, _) = crate::iso::tests::disc(3_000_000);
        let title = |zip: &[u8]| Title { file: "Some Disc (USA).zip".into(), name: "Some Disc (USA)".into(), kind: Kind::Image, item: "s_part1".into(), size: zip.len() as u64, game: None, brew: None };
        let package = root.join("Content/0000000000000000/4D5307E6/00007000/1234ABCD");
        let mut parts = Vec::new();
        // Deflated, as the archive's are, it is followed; stored, it cannot
        // be, and is converted from the drive once it is all there.
        for (zip, followed) in [(crate::iso::tests::deflated_zip(&partition), true), (zip_of(b"Game.iso", &partition), false)] {
            let _ = fs::remove_dir_all(&root);
            let (origin, _) = serve(zip.clone());
            let title = title(&zip);
            let (send, progress) = mpsc::channel();
            let install = Install { name: title.plain_name(), ..Install::default() };
            let placed = run(&origin, &title, &root, false, &install, &Credentials::default(), &[], &AtomicBool::new(false), &send).unwrap();
            assert_eq!(placed, package);
            assert_eq!(fs::read_dir(root.join(SCRATCH)).unwrap().count(), 0, "followed: {followed}");
            parts.push(fs::read(package.with_file_name("1234ABCD.data").join("Data0000")).unwrap());
            drop(send);
            assert!(progress.try_iter().any(|p| matches!(p, Progress::Downloading { done, total } if done == total)));
        }
        assert!(parts[0] == parts[1]);

        // A zip that does not hold what it says is not installed.
        let _ = fs::remove_dir_all(&root);
        let mut zip = crate::iso::tests::deflated_zip(&partition);
        let middle = zip.len() - 100_000;
        zip[middle] ^= 1;
        let (origin, _) = serve(zip.clone());
        let (send, _progress) = mpsc::channel();
        let why = run(&origin, &title(&zip), &root, false, &Install::default(), &Credentials::default(), &[], &AtomicBool::new(false), &send).unwrap_err();
        assert!(why.contains("checksum"), "{why}");
        assert!(!root.join("Content").exists());

        // An install disc's content goes to its place in the same way.
        let _ = fs::remove_dir_all(&root);
        let (partition, pack) = crate::iso::tests::installing_disc(2_000_000);
        let zip = crate::iso::tests::deflated_zip(&partition);
        let (origin, _) = serve(zip.clone());
        let install = Install { name: "Some Disc".to_string(), adds: true, ..Install::default() };
        let (send, _progress) = mpsc::channel();
        let placed = run(&origin, &title(&zip), &root, false, &install, &Credentials::default(), &[], &AtomicBool::new(false), &send).unwrap();
        assert!(fs::read(placed).unwrap() == pack);
        assert_eq!(fs::read_dir(root.join(SCRATCH)).unwrap().count(), 0);

        // Cut off, what came is kept and nothing is installed.
        let _ = fs::remove_dir_all(&root);
        let (origin, _) = serve(zip[..zip.len() / 2].to_vec());
        let (send, _progress) = mpsc::channel();
        assert!(run(&origin, &title(&zip), &root, false, &install, &Credentials::default(), &[], &AtomicBool::new(false), &send).is_err());
        assert!(!root.join("Content").exists());
        assert_eq!(title(&zip).on_drive(&root), zip.len() as u64 / 2);
        assert!(!iso::working(&root.join(SCRATCH), &short_name(&title(&zip).file)).iter().any(|folder| folder.exists()));

        // Stopped, nothing is left at all.
        let _ = fs::remove_dir_all(&root);
        let (send, _progress) = mpsc::channel();
        assert_eq!(run(&origin, &title(&zip), &root, false, &install, &Credentials::default(), &[], &AtomicBool::new(true), &send).unwrap_err(), STOPPED);
        assert_eq!(fs::read_dir(root.join(SCRATCH)).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn downloads_a_disc_in_pieces_and_extracts_it() {
        let root = std::env::temp_dir().join(format!("flux-archive-disc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (partition, contents) = crate::iso::tests::disc(200_000);
        let zip = zip_of(b"Game.iso", &partition);
        let (origin, asked) = serve(zip.clone());
        let title = Title { file: "Some Disc (USA).zip".into(), name: "Some Disc (USA)".into(), kind: Kind::Image, item: "s_part1".into(), size: zip.len() as u64, game: None, brew: None };
        // A download cut off part way left its first piece behind.
        let scratch = root.join(SCRATCH);
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join(format!("{}.zip.00", short_name(&title.file))), &zip[..90_000]).unwrap();
        assert_eq!(title.on_drive(&root), 90_000);

        let (send, progress) = mpsc::channel();
        let placed = run(&origin, &title, &root, true, &Install { name: title.plain_name(), ..Install::default() }, &Credentials::default(), &[], &AtomicBool::new(false), &send).unwrap();
        assert_eq!(placed, root.join("Games/Some Disc/default.xex"));
        assert!(fs::read(root.join("Games/Some Disc/data/big.bin")).unwrap() == contents);
        assert_eq!(*asked.lock().unwrap(), ["Some(90000)"]);
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);
        drop(send);
        assert!(progress.try_iter().any(|p| matches!(p, Progress::Extracting { done, total } if done == total)));
        let _ = fs::remove_dir_all(&root);
    }
}
