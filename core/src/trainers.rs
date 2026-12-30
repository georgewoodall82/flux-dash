//! Trainers: cheats for a game, from the community's pack for Aurora.
//!
//! A trainer is a small DLL XEX made with XYZEngine. The console loads it as
//! a system module just before the game, and calls its second export with a
//! bit for each cheat wanted; it then watches for its game, and unloads itself
//! once the game has ended. It says what it is in a block of JSON in its
//! image, which [`read`] takes out of the file, so that nothing is ever loaded
//! only to be asked.
//!
//! What the pack holds is baked in by `tools/gen_trainers.py`: each trainer's
//! game, cheats and the title updates it works with, and the checksum of the
//! very file that was read. A download that is not that file is thrown away.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver};

use sha1::{Digest, Sha1};

use crate::http;

/// The pack, at the commit the list was made from.
const PACK: &str = include_str!("../assets/trainers.url");
const LIST: &[u8] = include_bytes!("../assets/trainers.bin");
/// The pack's largest is under 200 KB.
const LIMIT: usize = 1 << 20;
/// What one unpacks to is well under this.
const IMAGE_LIMIT: usize = 2 << 20;
/// The longest name a file on the console's drives can have.
const NAME_LIMIT: usize = 42;
/// A cheat is one bit of what a trainer is started with.
pub const CHEATS: usize = 32;

/// Two games under one title id, and words from the name of the one that the
/// trainers are not for: a trainer checks the id alone, and would patch the
/// wrong game.
const SHARED: [(u32, &str); 1] = [(0x545407F2, "episodes from liberty city")];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trainer {
    pub title_id: u32,
    /// The game, as the trainer names it.
    pub name: String,
    pub author: String,
    /// How to work it, where its maker says: most say only who released it.
    pub about: String,
    /// The one pressing of the game it is for, if it is for one.
    pub media_id: Option<u32>,
    /// The title updates it works with, 0 being none. Empty for any.
    pub updates: Vec<u32>,
    pub cheats: Vec<String>,
    /// What it is kept as, in the title's folder.
    pub file: String,
    pub size: u32,
    /// Where in the pack it is and its git checksum: none of a file that was
    /// put there by hand.
    pub source: Option<(String, [u8; 20])>,
}

impl Trainer {
    /// "update 0, 4", for saying which it works with.
    pub fn updates_named(&self) -> String {
        match self.updates.as_slice() {
            [] => "any update".to_string(),
            [0] => "no title update".to_string(),
            several => {
                let names: Vec<String> = several.iter().map(|&n| if n == 0 { "none".to_string() } else { n.to_string() }).collect();
                let last = names.len() - 1;
                let listed = if last == 0 { names[0].clone() } else { format!("{} or {}", names[..last].join(", "), names[last]) };
                format!("title update {listed}")
            }
        }
    }

    /// The names of the cheats whose bits are set, as one line.
    pub fn chosen(&self, bits: u32) -> String {
        let on: Vec<&str> = self.cheats.iter().enumerate().filter(|&(n, _)| n < CHEATS && bits & (1 << n) != 0).map(|(_, name)| name.as_str()).collect();
        on.join(", ")
    }

    /// Whether it may be offered for the game called `game`.
    pub fn suits(&self, game: &str) -> bool {
        suits(self.title_id, game)
    }
}

pub fn suits(title_id: u32, game: &str) -> bool {
    let game = game.to_lowercase();
    !SHARED.iter().any(|&(id, other)| id == title_id && game.contains(other))
}

/// What keeps a trainer from working with the game as it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It is for another pressing of the game.
    OtherCopy,
    /// It is for another title update than the one in use.
    Update(u32),
}

/// Whether `trainer` can be expected to work: `media_id` is the game's and
/// `update` the number of the title update in use, 0 for none; `None` of
/// either where that cannot be told.
pub fn trouble(trainer: &Trainer, media_id: Option<u32>, update: Option<u32>) -> Option<Trouble> {
    if let (Some(wanted), Some(has)) = (trainer.media_id, media_id)
        && wanted != has
    {
        return Some(Trouble::OtherCopy);
    }
    update.filter(|n| !trainer.updates.is_empty() && !trainer.updates.contains(n)).map(Trouble::Update)
}

/// The number of a title update, from a name such as "Red Dead Redemption
/// Title Update #6" or "Title Update 6".
pub fn update_number(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let after = lower.rsplit_once('#').or_else(|| lower.rsplit_once("update")).or_else(|| lower.rsplit_once(" tu"))?.1;
    let digits: String = after.trim_start().chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// What a title update's package calls itself: its display name, in UTF-16.
pub fn package_name(start: &[u8]) -> Option<String> {
    matches!(start.get(..4)?, b"CON " | b"LIVE" | b"PIRS").then_some(())?;
    let field = start.get(0x411..0x511)?;
    let units = field.chunks_exact(2).map(|pair| u16::from_be_bytes([pair[0], pair[1]])).take_while(|&unit| unit != 0);
    Some(char::decode_utf16(units).map(|c| c.unwrap_or('?')).collect())
}

/// A checksum as git names a file by it.
fn blob_sha1(data: &[u8]) -> [u8; 20] {
    let mut hash = Sha1::new();
    hash.update(format!("blob {}\0", data.len()).as_bytes());
    hash.update(data);
    hash.finalize().into()
}

/// The name a trainer of the pack is kept under: its own, and enough of its
/// checksum to tell it from others of that name.
pub fn kept_name(path: &str, sha1: &[u8; 20]) -> String {
    let own = path.rsplit('/').next().unwrap_or(path);
    let stem = own.len().checked_sub(4).and_then(|end| own.get(..end)).unwrap_or(own);
    let stem: String = stem.chars().filter(|&c| c.is_ascii_alphanumeric() || "()._- ".contains(c)).take(NAME_LIMIT - 13).collect();
    let tag: String = sha1[..4].iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{} {tag}.xex", stem.trim())
}

// ---- Reading the file ----

enum Json {
    Text(String),
    Number(f64),
    Truth,
    List(Vec<Json>),
    Object(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Object(fields) => fields.iter().find(|(name, _)| name == key).map(|(_, value)| value),
            _ => None,
        }
    }

    fn text(&self, key: &str) -> String {
        match self.get(key) {
            Some(Json::Text(text)) => text.split_whitespace().collect::<Vec<_>>().join(" "),
            _ => String::new(),
        }
    }

    fn number(&self) -> Option<i64> {
        match self {
            Self::Number(number) => Some(*number as i64),
            _ => None,
        }
    }

    fn list(&self) -> &[Json] {
        match self {
            Self::List(items) => items,
            _ => &[],
        }
    }
}

/// One value from the start of `text`, and what follows it.
fn value(text: &str, depth: u8) -> Option<(Json, &str)> {
    let text = text.trim_start();
    let first = text.chars().next()?;
    match first {
        '"' => quoted(&text[1..]).map(|(found, rest)| (Json::Text(found), rest)),
        '{' | '[' if depth < 8 => {
            let close = if first == '{' { '}' } else { ']' };
            let (mut fields, mut items) = (Vec::new(), Vec::new());
            let mut rest = text[1..].trim_start();
            loop {
                if let Some(after) = rest.strip_prefix(close) {
                    let whole = if first == '{' { Json::Object(fields) } else { Json::List(items) };
                    return Some((whole, after));
                }
                if first == '{' {
                    let (key, after) = quoted(rest.strip_prefix('"')?)?;
                    let (found, after) = value(after.trim_start().strip_prefix(':')?, depth + 1)?;
                    fields.push((key, found));
                    rest = after;
                } else {
                    let (found, after) = value(rest, depth + 1)?;
                    items.push(found);
                    rest = after;
                }
                rest = rest.trim_start();
                rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
            }
        }
        _ => {
            let end = text.find(|c: char| !(c.is_ascii_alphanumeric() || "+-.".contains(c))).unwrap_or(text.len());
            let (word, rest) = text.split_at(end);
            let found = match word {
                "true" => Json::Truth,
                "false" | "null" => Json::Number(0.0),
                _ => Json::Number(word.parse().ok()?),
            };
            Some((found, rest))
        }
    }
}

/// A string's contents, its opening quote already passed.
fn quoted(text: &str) -> Option<(String, &str)> {
    let mut out = String::new();
    let mut characters = text.char_indices();
    while let Some((at, c)) = characters.next() {
        match c {
            '"' => return Some((out, &text[at + 1..])),
            '\\' => match characters.next()?.1 {
                'n' | 'r' | 't' => out.push(' '),
                'u' => {
                    let code = (0..4).try_fold(0, |code, _| Some(code * 16 + characters.next()?.1.to_digit(16)?))?;
                    out.push(char::from_u32(code).unwrap_or('?'));
                }
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|window| window == what)
}

/// What the block of JSON in a trainer's image says.
fn described(image: &[u8]) -> Option<Trainer> {
    let at = find(image, b"\"framework\"")?;
    // Back to the brace that opens it all: { "header": { "framework" ...
    let start = (at.saturating_sub(64)..at).rev().filter(|&i| image[i] == b'{').nth(1)?;
    let end = image[start..].iter().position(|&byte| byte == 0).map_or(image.len(), |length| start + length);
    let text = String::from_utf8_lossy(&image[start..end]);
    let (root, _) = value(&text, 0)?;
    let (about_game, about) = (root.get("execinfo")?, root.get("metadata")?);
    let number = |key: &str| about_game.get(key).and_then(Json::number).filter(|&n| n != -1).map(|n| n as u32);
    let said = about.text("description");
    let released = said.to_ascii_lowercase();
    let cheats: Vec<String> = about.get("cheats")?.list().iter().take(CHEATS).map(|cheat| cheat.text("text")).collect();
    Some(Trainer {
        title_id: number("titleid")?,
        name: about.text("displayname"),
        author: about.text("author"),
        about: if released.contains("press") || released.contains("start") { said } else { String::new() },
        media_id: number("mediaid").filter(|&id| id != 0),
        updates: about_game.get("tuver").map_or(&[][..], Json::list).iter().filter_map(Json::number).filter(|&n| n >= 0).map(|n| n as u32).collect(),
        cheats,
        ..Trainer::default()
    })
}

/// What the trainer in `data` says of itself. `None` if it is not a trainer.
pub fn read(data: &[u8]) -> Option<Trainer> {
    // A DLL: a game's or a program's own executable would be loaded as if it
    // were a trainer.
    let flags = u32::from_be_bytes(data.get(4..8)?.try_into().ok()?);
    if !data.starts_with(b"XEX2") || flags & 0x08 == 0 || data.len() > LIMIT {
        return None;
    }
    // Trainers are sealed with a development kit's key, or not at all.
    let image = xbox360_unxex::unpack(data, IMAGE_LIMIT).ok().filter(|image| image.starts_with(b"MZ"))?;
    let mut trainer = described(&image)?;
    trainer.size = data.len() as u32;
    Some(trainer)
}

// ---- The list baked in ----

/// One line of the list: the fields between tabs, the cheats between unit
/// separators.
fn line(line: &str) -> Option<Trainer> {
    let mut fields = line.split('\t');
    let title_id = u32::from_str_radix(fields.next()?, 16).ok()?;
    let hex = fields.next()?;
    let mut sha1 = [0; 20];
    for (n, byte) in sha1.iter_mut().enumerate() {
        *byte = u8::from_str_radix(hex.get(n * 2..n * 2 + 2)?, 16).ok()?;
    }
    let size = fields.next()?.parse().ok()?;
    let media_id = u32::from_str_radix(fields.next()?, 16).ok();
    let updates = fields.next()?.split(',').filter_map(|n| n.parse().ok()).collect();
    let (author, name, about) = (fields.next()?.to_string(), fields.next()?.to_string(), fields.next()?.to_string());
    let path = fields.next()?;
    let cheats = fields.next()?.split('\u{1f}').filter(|cheat| !cheat.is_empty()).map(str::to_string).collect();
    Some(Trainer { title_id, name, author, about, media_id, updates, cheats, file: kept_name(path, &sha1), size, source: Some((path.to_string(), sha1)) })
}

/// A trainer as a line of the list, for the tool that makes it.
pub fn listed(trainer: &Trainer, path: &str, sha1: &str) -> String {
    let clean = |text: &str| text.replace(['\t', '\n', '\r', '\u{1f}'], " ").trim().to_string();
    let updates: Vec<String> = trainer.updates.iter().map(u32::to_string).collect();
    let cheats: Vec<String> = trainer.cheats.iter().map(|cheat| clean(cheat)).collect();
    let media = trainer.media_id.map_or_else(String::new, |id| format!("{id:08X}"));
    let fields = [format!("{:08X}", trainer.title_id), sha1.to_string(), trainer.size.to_string(), media, updates.join(","), clean(&trainer.author), clean(&trainer.name), clean(&trainer.about), path.to_string(), cheats.join("\u{1f}")];
    fields.join("\t")
}

/// Every trainer of the pack, in the order of their title ids.
pub fn pack() -> &'static [Trainer] {
    static PACKED: OnceLock<Vec<Trainer>> = OnceLock::new();
    PACKED.get_or_init(|| {
        let text = miniz_oxide::inflate::decompress_to_vec(LIST).unwrap_or_default();
        let mut found: Vec<Trainer> = String::from_utf8_lossy(&text).lines().filter_map(line).collect();
        found.sort_by_key(|trainer| trainer.title_id);
        found
    })
}

/// The pack's trainers for a title, the newest title update first.
pub fn of(title_id: u32) -> &'static [Trainer] {
    let pack = pack();
    let from = pack.partition_point(|trainer| trainer.title_id < title_id);
    let count = pack[from..].partition_point(|trainer| trainer.title_id == title_id);
    &pack[from..from + count]
}

// ---- On the console ----

/// Where a title's trainers are kept.
pub fn folder(home: &Path, title_id: u32) -> PathBuf {
    home.join("Trainers").join(format!("{title_id:08X}"))
}

/// The title ids there are files of, which may not all be the pack's.
pub fn kept_titles(home: &Path) -> Vec<u32> {
    let folders = fs::read_dir(home.join("Trainers")).into_iter().flatten().filter_map(Result::ok);
    let has_one = |path: PathBuf| fs::read_dir(path).is_ok_and(|mut files| files.any(|file| file.is_ok_and(|file| is_xex(&file.file_name().to_string_lossy()))));
    folders.filter(|entry| has_one(entry.path())).filter_map(|entry| u32::from_str_radix(&entry.file_name().to_string_lossy(), 16).ok()).collect()
}

fn is_xex(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".xex")
}

/// One trainer of a title: of the pack, on the console, or both.
#[derive(Clone, Debug)]
pub struct Entry {
    pub trainer: Trainer,
    /// The file, if it is here.
    pub held: Option<PathBuf>,
}

/// The trainers there are for a title: those on the console, those the pack
/// has besides, and any put in the title's folder by hand.
pub fn entries(home: &Path, title_id: u32) -> Vec<Entry> {
    let mut found: Vec<Entry> = of(title_id).iter().map(|trainer| Entry { trainer: trainer.clone(), held: None }).collect();
    let files = fs::read_dir(folder(home, title_id)).into_iter().flatten().filter_map(Result::ok);
    let mut files: Vec<(String, PathBuf)> = files.map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path())).filter(|(name, _)| is_xex(name)).collect();
    files.sort();
    for (name, path) in files {
        if let Some(entry) = found.iter_mut().find(|entry| entry.trainer.file.eq_ignore_ascii_case(&name)) {
            entry.held = Some(path);
            continue;
        }
        let Some(mut trainer) = fs::metadata(&path).ok().filter(|file| file.len() <= LIMIT as u64).and_then(|_| read(&fs::read(&path).ok()?)) else { continue };
        if trainer.title_id == title_id {
            trainer.file = name;
            found.push(Entry { trainer, held: Some(path) });
        }
    }
    // The newest title update first, which is what a game mostly has.
    found.sort_by_key(|entry| (entry.held.is_none(), std::cmp::Reverse(entry.trainer.updates.iter().max().copied())));
    found
}

/// The address of a trainer in the pack.
fn address(path: &str) -> String {
    let mut url = PACK.trim().to_string();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~/".contains(&byte) {
            url.push(char::from(byte));
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}

/// Keeps `data` as the trainer it should be, if it is that very file.
fn keep(folder: &Path, trainer: &Trainer, data: &[u8]) -> Result<PathBuf, String> {
    let (_, sha1) = trainer.source.as_ref().ok_or("This trainer is not from the pack")?;
    if blob_sha1(data) != *sha1 {
        return Err("What came is not the trainer that is listed".to_string());
    }
    let to = folder.join(&trainer.file);
    let part = folder.join("new.part");
    fs::create_dir_all(folder).and_then(|()| fs::write(&part, data)).and_then(|()| {
        let _ = fs::remove_file(&to);
        fs::rename(&part, &to)
    })
    .map_err(|error| format!("It could not be saved: {error}"))?;
    Ok(to)
}

/// Downloads a trainer of the pack into its title's folder.
pub fn download(home: &Path, trainer: &Trainer) -> Result<PathBuf, String> {
    let (path, _) = trainer.source.as_ref().ok_or("This trainer is not from the pack")?;
    let answer = http::get(&address(path), LIMIT).map_err(|error| format!("The download failed: {error}"))?;
    if answer.status != 200 {
        return Err(format!("GitHub said {}", answer.status));
    }
    keep(&folder(home, trainer.title_id), trainer, &answer.body)
}

/// Does what [`download`] does, on a thread of its own.
pub fn fetch(home: PathBuf, trainer: Trainer, worker: fn()) -> Option<Receiver<Result<PathBuf, String>>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .name("trainer".into())
        .spawn(move || {
            worker();
            let _ = send.send(download(&home, &trainer));
        })
        .ok()?;
    Some(answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_is_read_whole() {
        let pack = pack();
        assert!(pack.len() > 580, "{}", pack.len());
        assert!(pack.iter().all(|t| t.title_id != 0 && !t.cheats.is_empty() && t.cheats.len() <= CHEATS && t.source.is_some()));
        assert!(pack.iter().all(|t| t.file.len() <= NAME_LIMIT && t.file.ends_with(".xex")));
        let gta = of(0x545407F2);
        assert_eq!(gta.len(), 1);
        assert_eq!(gta[0].updates, [0, 8]);
        assert!(gta[0].suits("Grand Theft Auto IV"));
        assert!(!gta[0].suits("Grand Theft Auto: Episodes from Liberty City"));
        assert!(of(0x12345678).is_empty());
    }

    #[test]
    fn two_files_of_a_title_do_not_share_a_name() {
        for trainer in pack() {
            let same = of(trainer.title_id).iter().filter(|other| other.file == trainer.file).count();
            assert_eq!(same, 1, "{}", trainer.file);
        }
    }

    #[test]
    fn a_trainer_says_what_it_is() {
        let json = br#"junk{ "header": { "framework": 1.0, "engine": "XYZEngine" },
            "execinfo": { "titleid": 1414793202, "mediaid": -1, "basever": -1, "discnum": -1, "tuver": [0, 8] },
            "metadata": { "displayname": "GTA 4 ", "description": "XYZMods release from RETROBYTE", "author": "AxR",
              "cheats": [ { "text": "Inf Money", "type": "toggle", "default": false }, { "text": "No \"Wanted\"", "type": "button" } ] } }"#;
        let mut image = json.to_vec();
        image.extend_from_slice(b"\0more");
        let trainer = described(&image).unwrap();
        assert_eq!((trainer.title_id, trainer.media_id, trainer.name.as_str()), (0x545407F2, None, "GTA 4"));
        assert_eq!(trainer.cheats, ["Inf Money", "No \"Wanted\""]);
        assert_eq!(trainer.updates_named(), "title update none or 8");
        assert_eq!(trainer.about, "");
        assert_eq!(trainer.chosen(0b10), "No \"Wanted\"");
        assert!(read(b"XEX2 not one").is_none());
    }

    #[test]
    fn a_trainer_that_will_not_work_is_told() {
        let trainer = Trainer { updates: vec![0, 4], media_id: Some(7), ..Trainer::default() };
        assert_eq!(trouble(&trainer, Some(7), Some(4)), None);
        assert_eq!(trouble(&trainer, None, None), None);
        assert_eq!(trouble(&trainer, Some(8), Some(4)), Some(Trouble::OtherCopy));
        assert_eq!(trouble(&trainer, Some(7), Some(6)), Some(Trouble::Update(6)));
        assert_eq!(update_number("Red Dead Redemption Title Update #6"), Some(6));
        assert_eq!(update_number("Title Update 12"), Some(12));
        assert_eq!(update_number("TU_1A5821B_0000004000000.00000000001G1"), None);
    }

    #[test]
    fn only_the_file_listed_is_kept() {
        let folder = std::env::temp_dir().join(format!("flux-trainers-{}", std::process::id()));
        let data = b"XEX2 as listed";
        let trainer = Trainer { file: "Trainer 01020304.xex".into(), source: Some(("a/b.xex".into(), blob_sha1(data))), ..Trainer::default() };
        assert!(keep(&folder, &trainer, b"XEX2 something else").is_err());
        assert!(!folder.join(&trainer.file).exists());
        assert_eq!(keep(&folder, &trainer, data).unwrap(), folder.join(&trainer.file));
        assert_eq!(fs::read(folder.join(&trainer.file)).unwrap(), data);
        let _ = fs::remove_dir_all(folder);
    }

    #[test]
    fn a_path_in_the_pack_is_an_address() {
        let url = address("Aurora/user/Trainers/545407F2/Trainer(RETRO BYTE).xex");
        assert!(url.starts_with("https://raw.githubusercontent.com/"));
        assert!(url.ends_with("/Aurora/user/Trainers/545407F2/Trainer%28RETRO%20BYTE%29.xex"), "{url}");
    }
}
