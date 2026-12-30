//! The first start: whether Flux is to be what the console starts with, and
//! what a console that never went on Xbox Live lacks - the Original Xbox
//! games' partition and emulator, and the update indie games will not start
//! without. `theme/setup.rs` draws it.

use std::fs;
use std::io::{self, Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use crate::anim::Smooth;
use crate::covers;
use crate::http;
use crate::input::Button;
use crate::updates;

/// What setup can reach of the console: nothing, unless the platform says so.
#[derive(Clone, Debug, Default)]
pub struct Console {
    /// Whether DashLaunch is running: it is what reads `launch.ini`.
    pub dash_launch: bool,
    /// The running program, as an object path (`\Device\...`).
    pub own: Option<String>,
    /// The drives DashLaunch looks on for `launch.ini`, in its order.
    pub ini_drives: Vec<PathBuf>,
    /// The hard drive.
    pub hard_drive: Option<PathBuf>,
    /// The Original Xbox games' partition, and the way to format it.
    pub compat: Option<PathBuf>,
    pub format: Option<fn() -> Result<(), String>>,
}

/// The names `launch.ini` uses for the drives.
const DRIVES: [(&str, &str); 4] = [
    (r"\Device\Harddisk0\Partition1\", r"Hdd:\"),
    (r"\Device\Mass0\", r"Usb:\"),
    (r"\Device\Mass1\", r"Usb1:\"),
    (r"\Device\Mass2\", r"Usb2:\"),
];

/// An object path as `launch.ini` writes it, if it is on a drive it can name.
pub fn launch_path(device: &str) -> Option<String> {
    DRIVES.iter().find_map(|(prefix, short)| {
        let head = device.get(..prefix.len())?;
        head.eq_ignore_ascii_case(prefix).then(|| format!("{short}{}", &device[prefix.len()..]))
    })
}

/// Whether two paths in `launch.ini` name one file.
fn same_file(a: &str, b: &str) -> bool {
    let plain = |path: &str| {
        let path = path.trim().to_ascii_lowercase();
        let path = launch_path(&path).map_or(path, |short| short.to_ascii_lowercase());
        path.replacen("hdd1:", "hdd:", 1).replacen("usb0:", "usb:", 1)
    };
    plain(a) == plain(b)
}

/// The first `launch.ini` DashLaunch would find.
fn ini(drives: &[PathBuf]) -> Option<PathBuf> {
    drives.iter().map(|drive| drive.join("launch.ini")).find(|path| path.is_file())
}

fn is_section(line: &str) -> Option<&str> {
    line.trim().strip_prefix('[')?.split(']').next()
}

/// What `line` sets `key` to, if it does.
fn value_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let (name, value) = line.split_once('=')?;
    name.trim().eq_ignore_ascii_case(key).then(|| value.split([';', '#']).next().unwrap_or("").trim())
}

/// What `key` is under `[Paths]` in `launch.ini`.
pub fn path_in<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let mut paths = false;
    for line in text.lines() {
        if let Some(section) = is_section(line) {
            paths = section.eq_ignore_ascii_case("paths");
        } else if paths && let Some(value) = value_of(line, key) {
            return Some(value).filter(|value| !value.is_empty());
        }
    }
    None
}

/// `launch.ini` with `key` under `[Paths]` set to `value`, or with its line
/// taken out, and every other line as it was.
pub fn with_path(text: &str, key: &str, value: Option<&str>) -> String {
    // DashLaunch's own files end lines as Windows does.
    let newline = if text.contains('\n') && !text.contains("\r\n") { "\n" } else { "\r\n" };
    let setting = value.map(|value| format!("{key} = {value}{newline}"));
    let mut out = String::with_capacity(text.len() + 80);
    let (mut paths, mut done, mut heading) = (false, false, None);
    for line in text.split_inclusive('\n') {
        if let Some(section) = is_section(line) {
            paths = section.eq_ignore_ascii_case("paths");
        } else if paths && !done && value_of(line, key).is_some() {
            done = true;
            out.push_str(setting.as_deref().unwrap_or(""));
            continue;
        }
        out.push_str(line);
        if paths && heading.is_none() && is_section(line).is_some() {
            if !line.ends_with('\n') {
                out.push_str(newline);
            }
            heading = Some(out.len());
        }
    }
    let Some(setting) = setting.filter(|_| !done) else { return out };
    match heading {
        Some(at) => out.insert_str(at, &setting),
        None => {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push_str(newline);
            }
            out.push_str("[Paths]");
            out.push_str(newline);
            out.push_str(&setting);
        }
    }
    out
}

/// What the first `launch.ini` has under `key`.
fn read_path(drives: &[PathBuf], key: &str) -> Option<String> {
    let text = fs::read(ini(drives)?).ok()?;
    path_in(&String::from_utf8_lossy(&text), key).map(str::to_string)
}

/// Whether the console starts with this program.
pub fn starts_flux(console: &Console) -> bool {
    let current = read_path(&console.ini_drives, "Default");
    let own = console.own.as_deref().and_then(launch_path);
    current.zip(own).is_some_and(|(a, b)| same_file(&a, &b))
}

/// The button that is given to what Flux takes over from: held as the console
/// starts, it opens that instead.
const WAY_BACK: &str = "BUT_X";

/// Sets what the console starts with, in the `launch.ini` DashLaunch reads,
/// or a new one on the last of the drives, which is the hard drive. `back` is
/// what holding X as it starts is to open, where that button has nothing yet.
/// The file as it was is kept beside it, the first time.
pub fn set_default(drives: &[PathBuf], value: Option<&str>, back: Option<&str>) -> io::Result<()> {
    let (path, text) = match ini(drives) {
        Some(path) => {
            let text = fs::read(&path)?;
            // Its names may hold bytes that are not UTF-8: those are not
            // ours to change, so such a file is left alone.
            let text = String::from_utf8(text).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "launch.ini holds what Flux cannot rewrite"))?;
            (path, text)
        }
        None if value.is_none() => return Ok(()),
        None => (drives.last().ok_or_else(|| io::Error::other("there is no drive for launch.ini"))?.join("launch.ini"), String::new()),
    };
    let backup = path.with_extension("ini.flux.bak");
    if path.is_file() && !backup.exists() {
        fs::copy(&path, &backup)?;
    }
    let new = path.with_extension("ini.new");
    let mut file = fs::File::create(&new)?;
    let mut changed = with_path(&text, "Default", value);
    if let Some(back) = back.filter(|_| path_in(&text, WAY_BACK).is_none()) {
        changed = with_path(&changed, WAY_BACK, Some(back));
    }
    file.write_all(changed.as_bytes())?;
    file.sync_all()?;
    drop(file);
    // FAT does not rename over a file.
    if path.is_file() {
        fs::remove_file(&path)?;
    }
    fs::rename(&new, &path)
}

/// A device read and written in sectors of 512 bytes.
pub trait Sectors {
    fn read(&mut self, at: u64, into: &mut [u8]) -> io::Result<()>;
    fn write(&mut self, at: u64, from: &[u8]) -> io::Result<()>;
}

/// The Original Xbox partition's size, and its layout: FATX with clusters of
/// 32 sectors, so a FAT of 16-bit entries, the root's cluster after it.
const PARTITION: u64 = 256 << 20;
const CLUSTER: usize = 16 << 10;
const FAT_AT: usize = 0x1000;
const ROOT_AT: usize = FAT_AT + 0x9000;

/// The start of an empty FATX volume: header, FAT and root folder.
pub fn empty_fatx(id: u32) -> Vec<u8> {
    let mut image = vec![0xff; ROOT_AT + CLUSTER];
    image[..4].copy_from_slice(b"XTAF");
    image[4..8].copy_from_slice(&id.to_be_bytes());
    image[8..12].copy_from_slice(&((CLUSTER / 512) as u32).to_be_bytes());
    // The root folder is in the first cluster.
    image[12..16].copy_from_slice(&1u32.to_be_bytes());
    // It has no name.
    image[16..18].fill(0);
    image[FAT_AT..ROOT_AT].fill(0);
    // The media's entry, and the end of the root's chain.
    image[FAT_AT..FAT_AT + 4].copy_from_slice(&[0xff, 0xf8, 0xff, 0xff]);
    image
}

/// Writes an empty volume to the Original Xbox partition, only when it holds
/// none and is the size the layout is for. What works is never formatted.
pub fn format_partition(device: &mut dyn Sectors, id: u32) -> Result<(), String> {
    let mut sector = [0; 512];
    let failed = |error: io::Error| format!("the partition could not be read: {error}");
    device.read(PARTITION - 512, &mut sector).map_err(failed)?;
    if device.read(PARTITION, &mut sector).is_ok() {
        return Err("the partition is not the size Flux knows, so it was left alone".into());
    }
    device.read(0, &mut sector).map_err(failed)?;
    if sector.starts_with(b"XTAF") {
        return Err("the partition is formatted already, so it was left alone".into());
    }
    device.write(0, &empty_fatx(id)).map_err(|error| format!("the partition could not be written: {error}"))
}

/// The state of the Original Xbox games on this console.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Xbox {
    /// No hard drive to hold them.
    NoDrive,
    NoPartition,
    NoEmulator,
    /// Microsoft's own emulator, which runs a list of games.
    Retail,
    /// The community's, which tries any.
    Ready,
}

/// What every emulator has, and what only the community's has.
const EMULATOR: [&str; 2] = ["xbox.xex", "xefu.xex"];
const COMMUNITY: [&str; 2] = ["xefu2019.xex", "xefu2021c.xex"];

pub fn xbox_state(compat: Option<&Path>) -> Xbox {
    let Some(root) = compat else { return Xbox::NoDrive };
    if fs::read_dir(root).is_err() {
        return Xbox::NoPartition;
    }
    let folder = root.join("Compatibility");
    if !EMULATOR.iter().all(|name| folder.join(name).is_file()) {
        Xbox::NoEmulator
    } else if COMMUNITY.iter().all(|name| folder.join(name).is_file()) {
        Xbox::Ready
    } else {
        Xbox::Retail
    }
}

/// The community's emulator, as ConsoleMods keeps it. About this size.
const EMULATOR_URL: &str = "https://consolemods.org/wiki/images/9/9d/Hacked_Xefu_Pack.zip";
const EMULATOR_SIZE: u64 = 40_634_782;
/// Indie games carry this title id, and the console will not start one
/// without its update.
const INDIE: u32 = 0x584E_07D2;
const INDIE_SIZE: u64 = 28_303_360;
const PATIENCE: Duration = Duration::from_secs(900);

/// Unpacks what the pack holds under `Compatibility` to the partition. What it
/// writes over is first copied to `backup`. The emulator's loader goes last, so
/// that half a set is never taken for a whole one.
pub fn unpack_emulator(zip: &[u8], compat: &Path, backup: &Path, progress: &mut dyn FnMut(f32)) -> Result<(), String> {
    let mut zip = Cursor::new(zip);
    let entries = xbox360_zip::entries(&mut zip).map_err(|error| format!("what arrived is not the pack: {error}"))?;
    let mut files: Vec<(Vec<String>, _)> = entries
        .iter()
        .filter(|entry| !entry.is_dir())
        .filter_map(|entry| {
            let mut parts = entry.name.split('/').skip_while(|part| !part.eq_ignore_ascii_case("Compatibility"));
            parts.next()?;
            let parts: Vec<String> = parts.map(str::to_string).collect();
            // Names the drive takes, and nothing that climbs out.
            let fine = !parts.is_empty() && parts.iter().all(|part| !part.is_empty() && part != "." && part != ".." && part.len() <= 42 && !part.contains(['\\', ':']));
            fine.then_some((parts, entry))
        })
        .collect();
    files.sort_by_key(|(parts, _)| parts.len() == 1 && parts[0].eq_ignore_ascii_case("xbox.xex"));
    if !EMULATOR.iter().all(|name| files.iter().any(|(parts, _)| parts.len() == 1 && parts[0].eq_ignore_ascii_case(name))) {
        return Err("the pack does not hold the emulator".into());
    }
    let folder = compat.join("Compatibility");
    let total = files.len() as f32;
    for (done, (parts, entry)) in files.iter().enumerate() {
        let below: PathBuf = parts.iter().collect();
        let to = folder.join(&below);
        let failed = |error: io::Error| format!("{} could not be written: {error}", parts.join("/"));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        if to.is_file() {
            let kept = backup.join(&below);
            if !kept.exists() {
                fs::create_dir_all(kept.parent().unwrap_or(backup)).map_err(failed)?;
                fs::copy(&to, &kept).map_err(failed)?;
            }
        }
        let mut file = fs::File::create(&to).map_err(failed)?;
        xbox360_zip::extract(&mut zip, entry, &mut file, &mut |_| true).map_err(failed)?;
        file.sync_all().map_err(failed)?;
        progress((done + 1) as f32 / total);
    }
    Ok(())
}

/// Where the console looks for the indie games' update.
fn indie_folder(hard_drive: &Path) -> PathBuf {
    hard_drive.join("Content").join("0000000000000000").join(format!("{INDIE:08X}")).join("000B0000")
}

/// Whether there is an indie games' update on the drive.
pub fn indie_there(hard_drive: &Path) -> bool {
    fs::read_dir(indie_folder(hard_drive)).is_ok_and(|mut found| found.next().is_some())
}

/// Keeps a downloaded update, having checked that it is this one.
fn keep_indie(hard_drive: &Path, name: &str, size: u64, body: &[u8]) -> Result<(), String> {
    let package = [b"CON ", b"LIVE", b"PIRS"].iter().any(|magic| body.starts_with(*magic));
    let title = body.get(0x360..0x364).and_then(|id| id.try_into().ok()).map(u32::from_be_bytes);
    if !package || title != Some(INDIE) || (size != 0 && body.len() as u64 != size) {
        return Err("what arrived is not the update".into());
    }
    let folder = indie_folder(hard_drive);
    let failed = |error: io::Error| format!("it could not be saved: {error}");
    fs::create_dir_all(&folder).map_err(failed)?;
    let part = folder.join(format!("{name}.part"));
    fs::write(&part, body).map_err(failed)?;
    fs::rename(&part, folder.join(name)).map_err(failed)
}

/// Fetches `url`, saying what share of about `size` bytes has come.
fn fetch(url: &str, size: u64, progress: &mut dyn FnMut(f32)) -> Result<Vec<u8>, String> {
    let mut told = 0;
    let mut arrived = |bytes: usize| {
        let bytes = bytes as u64;
        if bytes >= told + size / 200 {
            told = bytes;
            progress((bytes as f32 / size as f32).min(1.0));
        }
    };
    match http::get_reporting(url, 96 << 20, PATIENCE, &mut arrived) {
        Ok(answer) if answer.status == 200 => Ok(answer.body),
        Ok(answer) => Err(format!("the server answered {}", answer.status)),
        Err(error) => Err(error.to_string()),
    }
}

/// One thing to be done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Dashboard,
    Partition,
    Emulator,
    Indie,
}

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    /// How far along, from 0 to 1.
    Working(f32),
    /// Done, and anything to add.
    Done(&'static str),
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Task {
    pub kind: Kind,
    pub state: State,
}

/// Said when the partition needs a restart before it can be used.
pub const RESTART: &str = "Restart the console, and Flux finishes this";

/// What the jobs need, gathered before they start.
struct Job {
    console: Console,
    /// What `Default` is to be: `None` inside takes the line out.
    default: Option<Option<String>>,
    /// What holding X at the start is to open.
    back: Option<String>,
    backup: PathBuf,
}

impl Job {
    fn run(&self, kind: Kind, progress: &mut dyn FnMut(f32)) -> Result<&'static str, String> {
        let no_drive = || "there is no hard drive".to_string();
        match kind {
            Kind::Dashboard => {
                let value = self.default.as_ref().ok_or("nothing to change")?;
                set_default(&self.console.ini_drives, value.as_deref(), self.back.as_deref()).map_err(|error| format!("launch.ini could not be written: {error}"))?;
                Ok("From the next time the console starts")
            }
            Kind::Partition => {
                let compat = self.console.compat.as_deref().ok_or_else(no_drive)?;
                let format = self.console.format.ok_or("this console cannot be formatted from here")?;
                format()?;
                Ok(if xbox_state(Some(compat)) == Xbox::NoPartition { RESTART } else { "Ready" })
            }
            Kind::Emulator => {
                let compat = self.console.compat.as_deref().ok_or_else(no_drive)?;
                match xbox_state(Some(compat)) {
                    Xbox::NoPartition => return Ok(RESTART),
                    Xbox::Ready => return Ok("Already there"),
                    _ => {}
                }
                // Most of the wait is the download.
                let zip = fetch(EMULATOR_URL, EMULATOR_SIZE, &mut |share| progress(share * 0.75))?;
                unpack_emulator(&zip, compat, &self.backup, &mut |share| progress(0.75 + share * 0.25))?;
                Ok("Original Xbox games can be played")
            }
            Kind::Indie => {
                let drive = self.console.hard_drive.as_deref().ok_or_else(no_drive)?;
                if indie_there(drive) {
                    return Ok("Already there");
                }
                let list = covers::ask_unity(&format!("http://xboxunity.net/api/TU/{INDIE:08X}"), 1 << 20).map_err(|error| error.to_string())?;
                // Newest first.
                let offer = updates::offers(&String::from_utf8_lossy(&list.body)).into_iter().find(|offer| offer.file.starts_with("tu"));
                let offer = offer.ok_or("XboxUnity has no update to give just now")?;
                let size = if offer.size == 0 { INDIE_SIZE } else { offer.size };
                let body = fetch(&offer.url, size, progress)?;
                keep_indie(drive, &offer.file, offer.size, &body)?;
                Ok("Indie games can be played")
            }
        }
    }
}

enum Word {
    State(usize, State),
    Finished,
}

fn start(job: Job, kinds: Vec<Kind>, worker: fn()) -> Option<Receiver<Word>> {
    let (send, words): (Sender<Word>, _) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            worker();
            for (at, kind) in kinds.into_iter().enumerate() {
                let _ = send.send(Word::State(at, State::Working(0.0)));
                let result = job.run(kind, &mut |share| {
                    let _ = send.send(Word::State(at, State::Working(share)));
                });
                let _ = send.send(Word::State(at, result.map_or_else(State::Failed, State::Done)));
            }
            let _ = send.send(Word::Finished);
        })
        .ok()?;
    Some(words)
}

/// A row of what may be added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Extra {
    pub kind: Kind,
    /// Whether there is anything to do.
    pub open: bool,
    pub wanted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Welcome,
    Dashboard,
    Extras,
    Working,
    Done,
}

/// What the app is to do about a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reply {
    Nothing,
    Moved,
    Chosen,
    /// Begin the jobs.
    Start,
    /// Setup is over, or was put aside; jobs go on.
    Leave,
}

pub struct Setup {
    pub stage: Stage,
    pub console: Console,
    pub xbox: Xbox,
    pub indie: bool,
    /// What `launch.ini` starts now, and whether that is this program.
    pub current: Option<String>,
    pub is_flux: bool,
    /// What `launch.ini` had before Flux, to go back to.
    pub before: Option<String>,
    /// Whether the X button at startup has something already.
    pub x_taken: bool,
    /// The card or row under the cursor.
    pub at: usize,
    /// Whether Flux is to be what the console starts with.
    pub take_over: bool,
    pub extras: [Extra; 3],
    pub tasks: Vec<Task>,
    words: Option<Receiver<Word>>,
    /// Seconds in this stage, and in all, for what moves.
    pub since: f32,
    pub time: f32,
    /// Where the highlight has glided to.
    pub slide: Smooth,
    /// The switches, from off to on.
    pub knobs: [Smooth; 3],
    /// Whether the screen is up. Jobs carry on when it is not.
    pub shown: bool,
}

impl Setup {
    /// `before` is what was started before Flux was, if Flux changed it.
    pub fn new(console: Console, before: Option<String>) -> Setup {
        let current = read_path(&console.ini_drives, "Default");
        let x_taken = read_path(&console.ini_drives, WAY_BACK).is_some();
        let is_flux = starts_flux(&console);
        let xbox = xbox_state(console.compat.as_deref());
        let indie = console.hard_drive.as_deref().is_some_and(indie_there);
        let hard_drive = console.hard_drive.is_some();
        let no_partition = xbox == Xbox::NoPartition && console.format.is_some();
        let extras = [
            Extra { kind: Kind::Partition, open: no_partition, wanted: no_partition },
            Extra { kind: Kind::Emulator, open: no_partition || matches!(xbox, Xbox::NoEmulator | Xbox::Retail), wanted: no_partition || xbox == Xbox::NoEmulator },
            Extra { kind: Kind::Indie, open: hard_drive && !indie, wanted: hard_drive && !indie },
        ];
        let knobs = extras.map(|extra| Smooth::new(f32::from(u8::from(extra.wanted)), 16.0));
        Setup {
            stage: Stage::Welcome,
            // Another dashboard is not taken over by pressing A through.
            take_over: is_flux || current.is_none(),
            console,
            xbox,
            indie,
            current,
            is_flux,
            before,
            x_taken,
            at: 0,
            extras,
            tasks: Vec::new(),
            words: None,
            since: 0.0,
            time: 0.0,
            slide: Smooth::new(0.0, 14.0),
            knobs,
            shown: true,
        }
    }

    /// Whether what the console starts with can be changed.
    pub fn can_take_over(&self) -> bool {
        self.console.dash_launch && self.console.own.as_deref().and_then(launch_path).is_some() && !self.console.ini_drives.is_empty()
    }

    fn go(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = 0.0;
        self.at = match stage {
            Stage::Dashboard => usize::from(!self.take_over),
            _ => 0,
        };
        self.slide.set(self.at as f32);
    }

    fn move_to(&mut self, at: usize) -> Reply {
        let moved = at != self.at;
        self.at = at;
        self.slide.target = at as f32;
        if moved { Reply::Moved } else { Reply::Nothing }
    }

    fn toggle(&mut self, row: usize) -> Reply {
        let Some(extra) = self.extras.get_mut(row).filter(|extra| extra.open) else { return Reply::Nothing };
        extra.wanted = !extra.wanted;
        let wanted = extra.wanted;
        // The emulator needs its partition.
        if self.extras[0].open {
            if row == 0 && !wanted {
                self.extras[1].wanted = false;
            }
            if row == 1 && wanted {
                self.extras[0].wanted = true;
            }
        }
        for (knob, extra) in self.knobs.iter_mut().zip(self.extras) {
            knob.target = f32::from(u8::from(extra.wanted));
        }
        Reply::Chosen
    }

    /// What holding X at startup will open once Flux has taken over, if Flux
    /// is to give it that.
    pub fn way_back(&self) -> Option<&str> {
        self.current.as_deref().filter(|_| !self.is_flux && !self.x_taken)
    }

    /// What is to be done, from what was chosen.
    pub fn plan(&self) -> Vec<Kind> {
        let dashboard = self.can_take_over() && self.take_over != self.is_flux;
        dashboard.then_some(Kind::Dashboard).into_iter().chain(self.extras.iter().filter(|extra| extra.open && extra.wanted).map(|extra| extra.kind)).collect()
    }

    pub fn press(&mut self, button: Button) -> Reply {
        match (self.stage, button) {
            (Stage::Welcome, Button::A | Button::Start) => {
                self.go(Stage::Dashboard);
                Reply::Chosen
            }
            (Stage::Welcome, Button::B) => Reply::Leave,
            (Stage::Dashboard, Button::Left | Button::Up) if self.can_take_over() => self.move_to(0),
            (Stage::Dashboard, Button::Right | Button::Down) if self.can_take_over() => self.move_to(1),
            (Stage::Dashboard, Button::A) => {
                if self.can_take_over() {
                    self.take_over = self.at == 0;
                }
                self.go(Stage::Extras);
                Reply::Chosen
            }
            (Stage::Dashboard, Button::B) => {
                self.go(Stage::Welcome);
                Reply::Chosen
            }
            (Stage::Extras, Button::Up) => self.move_to(self.at.saturating_sub(1)),
            (Stage::Extras, Button::Down) => self.move_to((self.at + 1).min(self.extras.len())),
            (Stage::Extras, Button::A) if self.at < self.extras.len() => self.toggle(self.at),
            (Stage::Extras, Button::A | Button::Start) => {
                if self.plan().is_empty() {
                    self.go(Stage::Done);
                    Reply::Chosen
                } else {
                    Reply::Start
                }
            }
            (Stage::Extras, Button::B) => {
                self.go(Stage::Dashboard);
                Reply::Chosen
            }
            (Stage::Working, Button::B) => Reply::Leave,
            (Stage::Done, Button::A | Button::B | Button::Start) => Reply::Leave,
            _ => Reply::Nothing,
        }
    }

    /// Begins the jobs. What the console starts with before them is given
    /// back, to be kept for going back to.
    pub fn begin(&mut self, backup: PathBuf, worker: fn()) -> Option<String> {
        let kinds = self.plan();
        let own = self.console.own.as_deref().and_then(launch_path);
        let dashboard = kinds.contains(&Kind::Dashboard);
        let default = dashboard.then(|| if self.take_over { own } else { self.before.clone() });
        let replaced = (dashboard && self.take_over).then(|| self.current.clone().unwrap_or_default());
        let back = self.way_back().filter(|_| self.take_over).map(str::to_string);
        let job = Job { console: self.console.clone(), default, back, backup };
        self.tasks = kinds.iter().map(|&kind| Task { kind, state: State::Waiting }).collect();
        self.words = start(job, kinds, worker);
        if self.words.is_none() {
            for task in &mut self.tasks {
                task.state = State::Failed("it could not be started".into());
            }
        }
        self.go(if self.words.is_some() { Stage::Working } else { Stage::Done });
        replaced
    }

    /// Takes word from the jobs. True when something changed.
    pub fn listen(&mut self) -> bool {
        let Some(words) = &self.words else { return false };
        let mut changed = false;
        let mut finished = false;
        while let Ok(word) = words.try_recv() {
            changed = true;
            match word {
                Word::State(at, state) => {
                    if let Some(task) = self.tasks.get_mut(at) {
                        task.state = state;
                    }
                }
                Word::Finished => finished = true,
            }
        }
        if finished {
            self.words = None;
            self.go(Stage::Done);
        }
        changed
    }

    pub fn working(&self) -> bool {
        self.words.is_some()
    }

    /// Whether the emulator is still to come, once the console has restarted.
    pub fn emulator_waits(&self) -> bool {
        self.tasks.iter().any(|task| task.kind == Kind::Emulator && task.state == State::Done(RESTART))
    }

    /// The emulator alone, for a partition that needed a restart first.
    pub fn resume_emulator(console: Console, backup: PathBuf, worker: fn()) -> Option<Setup> {
        let mut setup = Setup::new(console, None);
        if setup.xbox != Xbox::NoEmulator {
            return None;
        }
        setup.shown = false;
        setup.take_over = setup.is_flux;
        setup.extras[0].open = false;
        setup.extras[2].wanted = false;
        setup.begin(backup, worker);
        Some(setup)
    }

    pub fn step(&mut self, dt: f32) {
        self.since += dt;
        self.time += dt;
        self.slide.step(dt);
        for knob in &mut self.knobs {
            knob.step(dt);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("flux-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        path
    }

    #[test]
    fn launch_ini_keeps_all_but_the_default() {
        let text = "; mine\r\n[Paths]\r\nBUT_A = Usb:\\a.xex\r\nDefault = Hdd:\\Aurora\\Aurora.xex ; the old one\r\n\r\n[Settings]\r\nnxemini = true\r\n";
        let default_in = |text| path_in(text, "Default");
        let with_default = |text: &str, value| with_path(text, "Default", value);
        assert_eq!(default_in(text), Some(r"Hdd:\Aurora\Aurora.xex"));
        let ours = with_default(text, Some(r"Hdd:\flux\flux.xex"));
        assert_eq!(ours, text.replace("Default = Hdd:\\Aurora\\Aurora.xex ; the old one", "Default = Hdd:\\flux\\flux.xex"));
        assert!(!with_default(text, None).contains("Default"));
        // Added under the heading where there is none, and the section where
        // there is not even that.
        assert_eq!(with_default("[Paths]\nBUT_A = x\n", Some("y")), "[Paths]\nDefault = y\nBUT_A = x\n");
        assert_eq!(with_default("[Paths]", Some("y")), "[Paths]\r\nDefault = y\r\n");
        assert_eq!(with_default("[Settings]\nDefault = not this one", Some("y")), "[Settings]\nDefault = not this one\n[Paths]\nDefault = y\n");
        assert_eq!(default_in(&with_default("", Some("y"))), Some("y"));
        assert!(same_file(r"Hdd1:\Flux\flux.xex", r"hdd:\flux\FLUX.XEX"));
        assert_eq!(launch_path(r"\Device\Mass0\Apps\flux.xex").unwrap(), r"Usb:\Apps\flux.xex");
        assert_eq!(launch_path(r"\Device\Cdrom0\default.xex"), None);
    }

    #[test]
    fn the_default_is_written_where_dashlaunch_reads_and_kept_first() {
        let root = folder("ini");
        let drives = [root.join("usb"), root.join("hdd")];
        fs::create_dir_all(&drives[0]).unwrap();
        fs::create_dir_all(&drives[1]).unwrap();
        // None to take out, and none made for it.
        set_default(&drives, None, None).unwrap();
        assert!(!drives[1].join("launch.ini").exists());
        set_default(&drives, Some("a"), None).unwrap();
        let read = |drive: &Path, name: &str, key: &str| path_in(&fs::read_to_string(drive.join(name)).unwrap(), key).map(str::to_string);
        assert_eq!(read(&drives[1], "launch.ini", "Default").as_deref(), Some("a"));
        fs::write(drives[0].join("launch.ini"), "[Paths]\r\nDefault = b\r\n").unwrap();
        set_default(&drives, Some("c"), Some("b")).unwrap();
        // The button keeps what it was first given.
        set_default(&drives, Some("d"), Some("c")).unwrap();
        assert_eq!(read(&drives[0], "launch.ini", "Default").as_deref(), Some("d"));
        assert_eq!(read(&drives[0], "launch.ini", "BUT_X").as_deref(), Some("b"));
        assert_eq!(read(&drives[0], "launch.ini.flux.bak", "Default").as_deref(), Some("b"));
        fs::remove_dir_all(root).unwrap();
    }

    /// A partition of memory: what is past `size` cannot be read.
    struct Disk {
        size: u64,
        start: Vec<u8>,
    }

    impl Sectors for Disk {
        fn read(&mut self, at: u64, into: &mut [u8]) -> io::Result<()> {
            if at + into.len() as u64 > self.size {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            into.fill(0);
            if let Some(from) = self.start.get(at as usize..) {
                let length = from.len().min(into.len());
                into[..length].copy_from_slice(&from[..length]);
            }
            Ok(())
        }

        fn write(&mut self, at: u64, from: &[u8]) -> io::Result<()> {
            assert!(at == 0 && from.len() % 512 == 0);
            self.start = from.to_vec();
            Ok(())
        }
    }

    #[test]
    fn only_an_unformatted_partition_of_the_right_size_is_formatted() {
        let mut blank = Disk { size: PARTITION, start: Vec::new() };
        format_partition(&mut blank, 7).unwrap();
        assert_eq!(&blank.start[..16], b"XTAF\0\0\0\x07\0\0\0\x20\0\0\0\x01");
        assert_eq!(&blank.start[0x1000..0x1006], [0xff, 0xf8, 0xff, 0xff, 0, 0]);
        assert_eq!(blank.start.len(), 0xE000);
        assert!(blank.start[0xA000..].iter().all(|&byte| byte == 0xff));
        // What is formatted stays, whatever is on it.
        let kept = blank.start.clone();
        assert!(format_partition(&mut blank, 8).is_err());
        assert_eq!(blank.start, kept);
        for size in [PARTITION / 2, PARTITION * 2] {
            let mut other = Disk { size, start: Vec::new() };
            assert!(format_partition(&mut other, 7).is_err());
            assert!(other.start.is_empty());
        }
    }

    /// A zip of stored files.
    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut list = Vec::new();
        for (name, body) in files {
            let at = out.len() as u32;
            let size = (body.len() as u32).to_le_bytes();
            let fields = [&crc32fast::hash(body).to_le_bytes()[..], &size, &size, &(name.len() as u16).to_le_bytes(), &[0, 0]].concat();
            out.extend([&b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0"[..], &fields, name.as_bytes(), body].concat());
            list.extend([&b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\0\0"[..], &fields, &[0; 10], &at.to_le_bytes(), name.as_bytes()].concat());
        }
        let (start, length, count) = (out.len() as u32, list.len() as u32, (files.len() as u16).to_le_bytes());
        out.extend(list);
        out.extend([&b"PK\x05\x06\0\0\0\0"[..], &count, &count, &length.to_le_bytes(), &start.to_le_bytes(), &[0, 0]].concat());
        out
    }

    #[test]
    fn the_emulator_is_unpacked_and_what_was_there_kept() {
        let root = folder("xefu");
        let (compat, backup) = (root.join("hddx"), root.join("backup"));
        assert_eq!(xbox_state(None), Xbox::NoDrive);
        assert_eq!(xbox_state(Some(&compat)), Xbox::NoPartition);
        fs::create_dir_all(compat.join("Compatibility")).unwrap();
        assert_eq!(xbox_state(Some(&compat)), Xbox::NoEmulator);
        fs::write(compat.join("Compatibility/xefu.xex"), "retail").unwrap();
        fs::write(compat.join("Compatibility/xbox.xex"), "retail").unwrap();
        assert_eq!(xbox_state(Some(&compat)), Xbox::Retail);
        let pack = zip(&[
            ("Pack/readme.txt", b"not this"),
            ("Pack/Compatibility/xbox.xex", b"new"),
            ("Pack/Compatibility/xefu.xex", b"new"),
            ("Pack/Compatibility/xefu2019.xex", b"new"),
            ("Pack/Compatibility/xefu2021c.xex", b"new"),
            ("Pack/Compatibility/dash/xodash/a.xbe", b"dash"),
            ("Pack/Compatibility/../../escape.txt", b"no"),
        ]);
        let mut shares = Vec::new();
        unpack_emulator(&pack, &compat, &backup, &mut |share| shares.push(share)).unwrap();
        assert_eq!(xbox_state(Some(&compat)), Xbox::Ready);
        assert_eq!(fs::read(compat.join("Compatibility/dash/xodash/a.xbe")).unwrap(), b"dash");
        assert_eq!(fs::read(backup.join("xefu.xex")).unwrap(), b"retail");
        assert!(!root.join("escape.txt").exists() && !compat.join("readme.txt").exists());
        assert_eq!(shares.last(), Some(&1.0));
        // What is not the pack writes nothing.
        assert!(unpack_emulator(&zip(&[("Pack/Compatibility/other.xex", b"x")]), &compat, &backup, &mut |_| {}).is_err());
        assert!(unpack_emulator(b"<html>not a zip</html>", &compat, &backup, &mut |_| {}).is_err());
        assert!(!compat.join("Compatibility/other.xex").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn xboxunity_s_reply_offers_the_indie_update() {
        let reply = r#"[{"TitleUpdateID":"23823","titleid":"584E07D2","mediaid":"BF467EB8","baseversion":"32000100","version":29,"Region":"1","filesize":28303360,"filename":"tu32000100_00000000","url":"http:\/\/assets.xboxunity.net\/api\/gettu\/23823","region":1}]"#;
        let offers = updates::offers(reply);
        assert_eq!(offers.len(), 1);
        assert_eq!((offers[0].file.as_str(), offers[0].size), ("tu32000100_00000000", INDIE_SIZE));
        assert_eq!(offers[0].url, "http://assets.xboxunity.net/api/gettu/23823");
    }

    #[test]
    fn only_the_indie_update_is_kept_as_one() {
        let root = folder("indie");
        let mut body = vec![0; 0x400];
        body[..4].copy_from_slice(b"LIVE");
        body[0x360..0x364].copy_from_slice(&INDIE.to_be_bytes());
        assert!(!indie_there(&root));
        assert!(keep_indie(&root, "tu1", 5, &body).is_err());
        assert!(keep_indie(&root, "tu1", 0, b"<html>").is_err());
        assert!(!indie_there(&root));
        keep_indie(&root, "tu1", 0x400, &body).unwrap();
        assert!(indie_there(&root));
        fs::remove_dir_all(root).unwrap();
    }

    fn console(root: &Path) -> Console {
        for name in ["hdd", "usb"] {
            fs::create_dir_all(root.join(name)).unwrap();
        }
        Console {
            dash_launch: true,
            own: Some(r"\Device\Harddisk0\Partition1\Homebrew\flux\flux.xex".into()),
            ini_drives: vec![root.join("usb"), root.join("hdd")],
            hard_drive: Some(root.join("hdd")),
            compat: Some(root.join("hddx")),
            format: Some(|| Ok(())),
        }
    }

    #[test]
    fn another_dashboard_is_only_replaced_when_asked() {
        let root = folder("flow");
        let console = console(&root);
        fs::write(root.join("hdd/launch.ini"), "[Paths]\r\nDefault = Hdd:\\Aurora\\Aurora.xex\r\n").unwrap();
        let mut setup = Setup::new(console, None);
        assert_eq!((setup.is_flux, setup.take_over), (false, false));
        assert_eq!(setup.current.as_deref(), Some(r"Hdd:\Aurora\Aurora.xex"));
        setup.press(Button::A);
        assert_eq!((setup.stage, setup.at), (Stage::Dashboard, 1));
        setup.press(Button::Left);
        setup.press(Button::A);
        assert!(setup.take_over && setup.stage == Stage::Extras);
        // With no partition all three are on, and the emulator goes with the
        // partition.
        assert_eq!(setup.plan(), [Kind::Dashboard, Kind::Partition, Kind::Emulator, Kind::Indie]);
        setup.press(Button::A);
        assert_eq!(setup.plan(), [Kind::Dashboard, Kind::Indie]);
        setup.press(Button::Down);
        setup.press(Button::A);
        assert_eq!(setup.plan(), [Kind::Dashboard, Kind::Partition, Kind::Emulator, Kind::Indie]);
        for _ in 0..5 {
            setup.press(Button::Down);
        }
        assert_eq!(setup.at, 3);
        assert_eq!(setup.press(Button::A), Reply::Start);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_jobs_say_how_they_went() {
        let root = folder("jobs");
        let console = console(&root);
        fs::write(root.join("hdd/launch.ini"), "[Paths]\r\nDefault = Hdd:\\Aurora\\Aurora.xex\r\n").unwrap();
        let mut setup = Setup::new(console.clone(), None);
        setup.take_over = true;
        // Nothing here goes to the network: the partition cannot be made to
        // appear, so the emulator waits for a restart.
        setup.extras[2].wanted = false;
        assert_eq!(setup.begin(root.join("backup"), || {}).as_deref(), Some(r"Hdd:\Aurora\Aurora.xex"));
        while setup.working() {
            setup.listen();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(setup.stage, Stage::Done);
        assert!(setup.emulator_waits(), "{:?}", setup.tasks);
        let text = fs::read_to_string(root.join("hdd/launch.ini")).unwrap();
        assert_eq!(path_in(&text, "Default"), Some(r"Hdd:\Homebrew\flux\flux.xex"));
        assert_eq!(path_in(&text, "BUT_X"), Some(r"Hdd:\Aurora\Aurora.xex"));
        assert!(starts_flux(&console));
        // Turned down later, the one before comes back.
        let mut again = Setup::new(console, Some(r"Hdd:\Aurora\Aurora.xex".into()));
        assert!(again.is_flux && again.take_over);
        again.take_over = false;
        again.extras = again.extras.map(|extra| Extra { wanted: false, ..extra });
        again.begin(root.join("backup"), || {});
        while again.working() {
            again.listen();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(path_in(&fs::read_to_string(root.join("hdd/launch.ini")).unwrap(), "Default"), Some(r"Hdd:\Aurora\Aurora.xex"));
        fs::remove_dir_all(root).unwrap();
    }
}
