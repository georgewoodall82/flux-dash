//! Homebrew from ConsoleMods.org, the store the Aurora "Homebrew Store" script
//! reads: a list of lists, fetched each time it is looked at, so that what is
//! new or has a newer version shows. A package is one or more `.7z` files,
//! downloaded to the drive, unpacked and moved where its list says.

use std::borrow::Cow;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use crate::archive::{Kind, Progress, SCRATCH, STACK, STOPPED, Title, short_name};
use crate::http::{self, Credentials};
use crate::library::read_start;

/// The list of the lists.
pub const REPOSITORY: &str = "https://consolemods.org/wiki/images/0/0a/ConsoleModsRepo.ini";
const INSTALLED_FILE: &str = "homebrew-installed.txt";
/// The most a list may weigh.
const LIST_LIMIT: usize = 1 << 20;
/// The most unpacking may take of memory.
const MEMORY: usize = 96 << 20;
const TELL: Duration = Duration::from_millis(400);

/// What a list says of one package.
#[derive(Debug, PartialEq, Eq)]
pub struct Package {
    /// The list's name for it and its own, which tell it from all others.
    pub key: String,
    /// The list it is in: "Emulators".
    pub category: String,
    pub version: String,
    pub author: String,
    pub about: String,
    /// What is downloaded, and for each where it goes on the drive.
    pub parts: Vec<(String, PathBuf)>,
    /// It only works from a USB drive.
    pub usb: bool,
}

impl Package {
    /// The folder its first part goes to, on `drive`.
    pub fn folder(&self, drive: &Path) -> PathBuf {
        self.parts.first().map_or_else(|| drive.to_path_buf(), |(_, folder)| drive.join(folder))
    }
}

/// A file's `[section]`s and the `key=value` lines under each.
fn ini(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|line| line.strip_suffix(']')) {
            sections.push((name.to_string(), Vec::new()));
        } else if let Some(((key, value), (_, keys))) = line.split_once('=').zip(sections.last_mut()) {
            keys.push((key.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    sections
}

fn value<'a>(keys: &'a [(String, String)], name: &str) -> Option<&'a str> {
    keys.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str()).filter(|value| !value.is_empty())
}

/// What kind of content a list holds, as it says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Sort {
    kind: Kind,
    /// The folder its paths start from; none where they say it all themselves.
    folder: Option<&'static str>,
}

fn sort_of(kind: &str, name: &str) -> Sort {
    let dashboards = name.to_ascii_lowercase().contains("dashboard");
    let (kind, folder) = match kind.to_ascii_lowercase().as_str() {
        "app" if dashboards => (Kind::Dashboard, Some("Apps")),
        "app" => (Kind::App, Some("Apps")),
        "homebrew" => (Kind::Homebrew, Some("Homebrew")),
        "emulator" => (Kind::Emulator, Some("Emulators")),
        "game" => (Kind::Homebrew, Some("Games")),
        "publicprofile" => (Kind::Live, Some("Content/0000000000000000")),
        _ => (Kind::Extra, None),
    };
    Sort { kind, folder }
}

/// The folder a list's path means, from the top of the drive, and whether the
/// drive must be a USB one. `None` for what Flux has no place for: inside
/// Aurora's own folder, or a partition other than a drive's.
fn folder_of(path: &str, sort: Sort) -> Option<(PathBuf, bool)> {
    if path.contains("://") {
        return None;
    }
    let mut path = path.to_string();
    // What does not end with a separator names a file in its folder.
    if !path.ends_with(['\\', '/']) {
        path.truncate(path.rfind(['\\', '/']).map_or(0, |at| at + 1));
        if path.is_empty() {
            return None;
        }
    }
    let mut parts: Vec<&str> = path.split(['\\', '/']).filter(|part| !part.is_empty()).collect();
    let mut usb = false;
    let mut from = sort.folder;
    if let Some(drive) = parts.first().and_then(|first| first.strip_suffix(':')) {
        usb = drive.eq_ignore_ascii_case("Usb0");
        if !usb && !drive.eq_ignore_ascii_case("Hdd1") {
            return None;
        }
        parts.remove(0);
        from = Some("");
    }
    let mut folder: PathBuf = from?.split('/').filter(|part| !part.is_empty()).collect();
    for part in parts {
        folder.push(xbox360_7z::inside(part).ok()?);
    }
    Some((folder, usb))
}

/// A size as a list may give one: "8.96MB", "1GB".
fn size_of(text: &str) -> u64 {
    let text = text.trim().to_ascii_uppercase();
    let end = text.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(text.len());
    let number: f64 = text[..end].parse().unwrap_or(0.0);
    let unit = text[end..].trim_start();
    let by = [("K", 1u64 << 10), ("M", 1 << 20), ("G", 1 << 30)].iter().find(|(letter, _)| unit.starts_with(letter)).map_or(1, |u| u.1);
    (number * by as f64) as u64
}

/// What a list holds, as titles. `section` is the list's name in the list of
/// lists, `category` what it is called.
fn packages(text: &str, section: &str, category: &str, kind: &str) -> Vec<Title> {
    let sort = sort_of(kind, category);
    let mut found = Vec::new();
    for (name, keys) in ini(text) {
        let (Some(title), Some(url)) = (value(&keys, "itemtitle"), value(&keys, "dataurl")) else { continue };
        let Some((folder, mut usb)) = value(&keys, "path").and_then(|path| folder_of(path, sort)) else { continue };
        let mut parts = vec![(url.to_string(), folder.clone())];
        // The second part and on may each say where they go.
        for number in 2.. {
            let Some(url) = value(&keys, &format!("dataurlpart{number}")) else { break };
            let own = value(&keys, &format!("part{number}path")).and_then(|path| folder_of(path, sort));
            let (folder, part_usb) = own.unwrap_or_else(|| (folder.clone(), false));
            usb |= part_usb;
            parts.push((url.to_string(), folder));
        }
        if !parts.iter().all(|(url, _)| url.starts_with("https://") || url.starts_with("http://")) {
            continue;
        }
        let package = Package {
            key: format!("{section}/{name}"),
            category: category.to_string(),
            version: value(&keys, "itemversion").unwrap_or_default().to_string(),
            author: value(&keys, "itemauthor").unwrap_or_default().to_string(),
            about: value(&keys, "itemdescription").unwrap_or_default().replace("\\n", " "),
            parts,
            usb,
        };
        found.push(Title {
            file: Cow::Owned(format!("homebrew:{}", package.key)),
            name: Cow::Owned(title.to_string()),
            kind: sort.kind,
            item: Cow::Borrowed(""),
            size: value(&keys, "itemsize").map_or(0, size_of),
            game: None,
            brew: Some(Arc::new(package)),
        });
    }
    found
}

/// One of the lists the list of lists names.
#[derive(Debug, PartialEq, Eq)]
struct List {
    section: String,
    category: String,
    url: String,
    kind: String,
}

fn lists(text: &str) -> (Option<String>, Vec<List>) {
    let mut moved = None;
    let mut found = Vec::new();
    for (section, keys) in ini(text) {
        moved = moved.or_else(|| value(&keys, "repourl").map(str::to_string));
        let (Some(name), Some(url)) = (value(&keys, "name"), value(&keys, "iniurl")) else { continue };
        // "[ConsoleMods.org] Homebrew Games": the tab says Games.
        let name = name.rsplit(']').next().unwrap_or(name).trim();
        let name = name.strip_prefix("Homebrew ").or_else(|| name.strip_suffix(" Homebrew")).unwrap_or(name);
        found.push(List { section, category: name.to_string(), url: url.to_string(), kind: value(&keys, "type").unwrap_or_default().to_string() });
    }
    (moved, found)
}

/// Says in plain words why ConsoleMods gave nothing.
fn explain(error: &io::Error) -> String {
    let text = error.to_string();
    if text.contains("NotValidYet") || text.contains("Expired") {
        "The console's date looks wrong, so consolemods.org's certificate seems out of date".into()
    } else if text.contains("no address") || text.contains("lookup") {
        "consolemods.org could not be found: is the console online?".into()
    } else {
        format!("consolemods.org could not be reached: {text}")
    }
}

fn refusal(status: u16) -> String {
    match status {
        403 => "consolemods.org turned Flux away".to_string(),
        404 => "consolemods.org no longer has that file".to_string(),
        429 | 503 => "consolemods.org is busy: try again in a minute".to_string(),
        status => format!("consolemods.org said {status}"),
    }
}

fn text_of(url: &str) -> Result<String, String> {
    let answer = http::get(url, LIST_LIMIT).map_err(|error| explain(&error))?;
    if answer.status != 200 {
        return Err(refusal(answer.status));
    }
    Ok(String::from_utf8_lossy(&answer.body).into_owned())
}

/// Everything the store holds, list by list in its own order. The lists are
/// fetched side by side, `threads` at a time, each thread on one of `places`.
fn fetch(repository: &str, places: &[fn()]) -> Result<Vec<Title>, String> {
    let mut text = text_of(repository)?;
    let (moved, mut wanted) = lists(&text);
    // The list of lists says where its own newest copy is.
    if let Some(moved) = moved.filter(|moved| moved != repository) {
        text = text_of(&moved)?;
        wanted = lists(&text).1;
    }
    if wanted.is_empty() {
        return Err("The store's list was not understood".to_string());
    }
    let next = AtomicUsize::new(0);
    let answers = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..3.min(wanted.len()))
            .filter_map(|worker| {
                let (next, wanted) = (&next, &wanted);
                let place = places.get(worker % places.len().max(1)).copied();
                std::thread::Builder::new()
                    .stack_size(STACK)
                    .spawn_scoped(scope, move || {
                        if let Some(place) = place {
                            place();
                        }
                        let mut got = Vec::new();
                        loop {
                            let at = next.fetch_add(1, Ordering::Relaxed);
                            let Some(list) = wanted.get(at) else { break };
                            got.push((at, text_of(&list.url)));
                        }
                        got
                    })
                    .ok()
            })
            .collect();
        let mut answers: Vec<_> = workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect();
        answers.sort_by_key(|answer| answer.0);
        answers
    });
    let mut titles = Vec::new();
    let mut failed = None;
    for (at, answer) in answers {
        match answer {
            Ok(text) => {
                let list = &wanted[at];
                titles.extend(packages(&text, &list.section, &list.category, &list.kind));
            }
            Err(why) => failed = Some(why),
        }
    }
    match failed {
        // Some of the store is better than none of it.
        Some(why) if titles.is_empty() => Err(why),
        _ => Ok(titles),
    }
}

/// What looking at the store brings back.
pub struct Catalogue {
    pub titles: Result<Vec<Title>, String>,
    pub installed: Vec<Installed>,
}

/// Fetches the store on a thread of its own, and looks for what of it is
/// installed.
pub fn fetch_later(home: PathBuf, places: [fn(); 3]) -> Option<Receiver<Catalogue>> {
    let (send, answer) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            places[0]();
            let installed = installed(&home);
            let _ = send.send(Catalogue { titles: fetch(REPOSITORY, &places), installed });
        })
        .ok()?;
    Some(answer)
}

/// A package put on the console from here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub key: String,
    pub version: String,
    pub folder: PathBuf,
}

/// What was installed from here and is still there.
pub fn installed(home: &Path) -> Vec<Installed> {
    fs::read_to_string(home.join(INSTALLED_FILE))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let mut fields = line.split('\t');
            let (key, version, folder) = (fields.next()?, fields.next()?, PathBuf::from(fields.next()?));
            folder.exists().then(|| Installed { key: key.to_string(), version: version.to_string(), folder })
        })
        .collect()
}

pub fn mark_installed(home: &Path, record: &Installed) {
    let old = fs::read_to_string(home.join(INSTALLED_FILE)).unwrap_or_default();
    let mut lines: Vec<&str> = old.lines().filter(|line| line.split('\t').next() != Some(record.key.as_str())).collect();
    let line = format!("{}\t{}\t{}", record.key, record.version.replace(['\t', '\n'], " "), record.folder.display());
    lines.push(&line);
    let _ = fs::write(home.join(INSTALLED_FILE), lines.join("\n"));
}

fn io_text(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull => "The drive is full".to_string(),
        io::ErrorKind::InvalidData => format!("It could not be unpacked: {error}"),
        _ => format!("The drive said: {error}"),
    }
}

/// Where its downloads wait.
fn waiting(package: &Package, drive: &Path) -> (PathBuf, String) {
    (drive.join(SCRATCH), short_name(&package.key))
}

/// The bytes of an earlier attempt still on `drive`.
pub fn on_drive(package: &Package, drive: &Path) -> u64 {
    let (scratch, stem) = waiting(package, drive);
    (0..package.parts.len()).map(|part| fs::metadata(scratch.join(format!("{stem}.{part}"))).map_or(0, |file| file.len())).sum()
}

fn discard(package: &Package, drive: &Path) {
    let (scratch, stem) = waiting(package, drive);
    for part in 0..package.parts.len() {
        let _ = fs::remove_file(scratch.join(format!("{stem}.{part}")));
    }
    let _ = fs::remove_dir_all(scratch.join(format!("{stem}.out")));
}

/// Downloads `url` into `file`, carrying on from what is there.
fn download(url: &str, file: &Path, stop: &AtomicBool, send: &Sender<Progress>) -> Result<(), String> {
    let mut have = fs::metadata(file).map_or(0, |found| found.len());
    // Spaces and the like are written plainly in some lists.
    let url = url.replace(' ', "%20");
    let mut body = http::open(&url, &Credentials::default(), have).map_err(|error| explain(&error))?;
    match body.status {
        200 | 206 => {}
        // There is no more: it was all here.
        416 if have > 0 => return Ok(()),
        status => return Err(refusal(status)),
    }
    if !body.resumed {
        have = 0;
    }
    let total = body.length.map_or(0, |length| length + have);
    let mut out = fs::OpenOptions::new().create(true).write(true).truncate(false).open(file).map_err(io_text)?;
    out.set_len(have).map_err(io_text)?;
    out.seek(io::SeekFrom::Start(have)).map_err(io_text)?;
    let mut out = io::BufWriter::with_capacity(256 << 10, out);
    let mut done = have;
    let mut told: Option<Instant> = None;
    let mut buffer = vec![0; 64 << 10];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_string());
        }
        let read = body.read(&mut buffer).map_err(|error| explain(&error))?;
        if read == 0 {
            break;
        }
        out.write_all(&buffer[..read]).map_err(io_text)?;
        done += read as u64;
        if told.is_none_or(|told| told.elapsed() >= TELL) || done == total {
            told = Some(Instant::now());
            if send.send(Progress::Downloading { done, total: total.max(done) }).is_err() {
                return Err(STOPPED.to_string());
            }
        }
    }
    out.flush().map_err(io_text)?;
    if total > 0 && done != total {
        return Err("The download stopped short: try again to carry on".to_string());
    }
    Ok(())
}

/// What the drive said, and of which step and file, since its own words name
/// neither.
fn told<T>(result: io::Result<T>, step: &str, path: &Path) -> Result<T, String> {
    result.map_err(|error| match error.kind() {
        io::ErrorKind::StorageFull => "The drive is full".to_string(),
        _ => {
            let name = path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
            format!("{step} {name} failed: {error} ({})", path.display())
        }
    })
}

/// Moves a file over what is there.
fn move_file(from: &Path, to: &Path) -> Result<(), String> {
    if to.is_file() {
        told(fs::remove_file(to), "Replacing", to)?;
    }
    told(fs::rename(from, to), "Moving", to)
}

/// Moves what is in `from` into `to`, over what is there, keeping what else
/// `to` holds: an update leaves the settings and saves beside the program.
fn merge(from: &Path, to: &Path) -> Result<(), String> {
    // A folder the drive lacks, or has empty, is moved whole: one rename,
    // however much is in it.
    if let Some(parent) = to.parent() {
        told(fs::create_dir_all(parent), "Making the folder", parent)?;
    }
    // Only an empty folder is removed by this.
    let _ = fs::remove_dir(to);
    if !to.exists() {
        match fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(refused) => http::remember(&format!("homebrew: moving file by file, as moving the folder to {} failed: {refused}", to.display())),
        }
    }
    told(fs::create_dir_all(to), "Making the folder", to)?;
    // All listed before any is moved: a folder is not to change while read.
    let entries: Vec<_> = told(fs::read_dir(from).and_then(Iterator::collect), "Reading the folder", from)?;
    for entry in entries {
        let target = to.join(entry.file_name());
        if told(entry.file_type(), "Looking at", &entry.path())?.is_dir() {
            merge(&entry.path(), &target)?;
        } else {
            move_file(&entry.path(), &target)?;
        }
    }
    // What is left empty goes with the rest of what waited.
    let _ = fs::remove_dir(from);
    Ok(())
}

/// The name a file that is no archive is saved under.
fn file_name(url: &str) -> Result<PathBuf, String> {
    let name = url.rsplit('/').next().unwrap_or_default().split('?').next().unwrap_or_default().replace("%20", " ");
    let path = xbox360_7z::inside(&name).map_err(io_text)?;
    if path.as_os_str().is_empty() { Err("The list gives no file to get".to_string()) } else { Ok(path) }
}

fn attempt(package: &Package, drive: &Path, stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let (scratch, stem) = waiting(package, drive);
    fs::create_dir_all(&scratch).map_err(io_text)?;
    let files: Vec<PathBuf> = (0..package.parts.len()).map(|part| scratch.join(format!("{stem}.{part}"))).collect();
    for ((url, _), file) in package.parts.iter().zip(&files) {
        download(url, file, stop, send)?;
    }
    // Unpacked to one side first, so that what stops or fails there leaves
    // what is installed as it was.
    let out = scratch.join(format!("{stem}.out"));
    let _ = fs::remove_dir_all(&out);
    let _ = send.send(Progress::Extracting { done: 0, total: 1 });
    for (part, ((url, _), file)) in package.parts.iter().zip(&files).enumerate() {
        let into = out.join(part.to_string());
        fs::create_dir_all(&into).map_err(io_text)?;
        if read_start(file, 6).as_deref() == Some(b"7z\xbc\xaf\x27\x1c") {
            let mut told = Instant::now();
            let opened = fs::File::open(file).map_err(io_text)?;
            let unpacked = xbox360_7z::unpack(io::BufReader::with_capacity(128 << 10, opened), &into, MEMORY, &mut |done, total| {
                if told.elapsed() >= TELL || done == total {
                    told = Instant::now();
                    let _ = send.send(Progress::Extracting { done, total });
                }
                !stop.load(Ordering::Relaxed)
            });
            if let Err(error) = unpacked {
                if error.kind() == io::ErrorKind::Interrupted {
                    return Err(STOPPED.to_string());
                }
                // One that does not unpack is got afresh next time.
                let _ = fs::remove_file(file);
                return Err(io_text(error));
            }
        } else if url.to_ascii_lowercase().split('?').next().is_some_and(|url| url.ends_with(".7z")) {
            let _ = fs::remove_file(file);
            return Err("What came is not the archive the list names".to_string());
        } else {
            fs::rename(file, into.join(file_name(url)?)).map_err(io_text)?;
        }
    }
    if stop.load(Ordering::Relaxed) {
        return Err(STOPPED.to_string());
    }
    for (part, (_, folder)) in package.parts.iter().enumerate() {
        merge(&out.join(part.to_string()), &drive.join(folder))?;
    }
    for file in &files {
        let _ = fs::remove_file(file);
    }
    let _ = fs::remove_dir_all(&out);
    Ok(package.folder(drive))
}

/// Gets `package` onto `drive`. What fails is kept, to carry on from; what was
/// stopped is deleted.
fn run(package: &Package, drive: &Path, stop: &AtomicBool, send: &Sender<Progress>) -> Result<PathBuf, String> {
    let result = attempt(package, drive, stop, send);
    if stop.load(Ordering::Relaxed) && result.is_err() {
        discard(package, drive);
        return Err(STOPPED.to_string());
    }
    result
}

/// Installs on a thread of its own, saying how it goes, as `archive::start`
/// does.
pub fn start(package: Arc<Package>, drive: PathBuf, place: fn(), stop: Arc<AtomicBool>) -> Option<Receiver<Progress>> {
    let (send, progress) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(STACK)
        .spawn(move || {
            place();
            let result = run(&package, &drive, &stop, &send);
            let _ = send.send(Progress::Finished(result));
        })
        .ok()?;
    Some(progress)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    const REPO: &str = "[update]\nrepourl=REPO\n\n[games]\nname=[ConsoleMods.org] Homebrew Games\niniurl=GAMES\ntype=Homebrew\n\n[other]\nname=[ConsoleMods.org] Other\niniurl=OTHER\ntype=Other\n\n#####\n# name: not a list\n";

    const GAMES: &str = "\u{feff}[snake]\r\nitemTitle=Snake\r\nitemVersion=1.0\r\nitemAuthor=Me\r\nitemSize=2.5MB\r\nitemDescription=Eats.\\nGrows.\r\ndataurl=URL/snake.7z\r\npath=Snake\\\r\n";

    const OTHER: &str = "[plugin]\nitemTitle=A Plugin\nitemVersion=2\ndataurl=https://x/p.7z\npath=Usb0:\\Plugins\\P\\P.xex\n\n[script]\nitemTitle=A Script\ndataurl=https://x/s.7z\npath=Game:\\User\\Scripts\\\n\n[compat]\nitemTitle=Compat\ndataurl=https://x/c.7z\npath=Hddx:\\Compatibility\\\n\n[swapped]\nitemTitle=Vecx\ndataurl=https://x/v\npath=https://x/v.7z\n\n[two]\nitemTitle=Two\ndataurl=https://x/1.7z\npath=Usb0:\\\ndataurlpart2=https://x/2.7z\npart2path=Usb0:\\Xell\\\n";

    #[test]
    fn reads_the_lists_and_where_things_go() {
        let (moved, found) = lists(REPO);
        assert_eq!(moved.as_deref(), Some("REPO"));
        assert_eq!(found.iter().map(|l| l.category.as_str()).collect::<Vec<_>>(), ["Games", "Other"]);
        let games = packages(&GAMES.replace("URL", "https://x"), "games", "Games", "Homebrew");
        let snake = games[0].brew.as_ref().unwrap();
        assert_eq!((games[0].name.as_ref(), games[0].size, games[0].kind), ("Snake", 5 << 19, Kind::Homebrew));
        assert_eq!((snake.key.as_str(), snake.about.as_str(), snake.usb), ("games/snake", "Eats. Grows.", false));
        assert_eq!(snake.folder(Path::new("d")), Path::new("d/Homebrew/Snake"));
        // What Flux has no place for is left out.
        let other = packages(OTHER, "other", "Other", "Other");
        assert_eq!(other.iter().map(|t| t.name.as_ref()).collect::<Vec<_>>(), ["A Plugin", "Two"]);
        let plugin = other[0].brew.as_ref().unwrap();
        assert_eq!((plugin.parts[0].1.clone(), plugin.usb), (PathBuf::from("Plugins/P"), true));
        let two = other[1].brew.as_ref().unwrap();
        assert_eq!(two.parts.iter().map(|p| p.1.clone()).collect::<Vec<_>>(), [PathBuf::new(), PathBuf::from("Xell")]);
        assert_eq!(size_of("1GB"), 1 << 30);
        assert_eq!(size_of("big"), 0);
    }

    /// Serves each path of `files`, honouring `Range`.
    fn serve(files: impl Fn(&str) -> Vec<(&'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let files = files(&address);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head).into_owned();
                let path = text.split_whitespace().nth(1).unwrap_or("");
                let from = text.lines().find_map(|l| l.strip_prefix("Range: bytes=")).and_then(|r| r.trim_end_matches('-').parse::<usize>().ok());
                let reply = match files.iter().find(|f| f.0 == path) {
                    Some((_, body)) => {
                        let body = &body[from.unwrap_or(0).min(body.len())..];
                        let status = if from.is_some() { "206 Partial Content" } else { "200 OK" };
                        [format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).as_bytes(), body].concat()
                    }
                    None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                };
                let _ = stream.write_all(&reply);
            }
        });
        address
    }

    /// A `.7z` of one folder with a program in it, made by 7-Zip.
    fn archive(root: &Path) -> Option<Vec<u8>> {
        let source = root.join("source");
        fs::create_dir_all(source.join("media")).unwrap();
        fs::write(source.join("default.xex"), b"XEX2 new").unwrap();
        fs::write(source.join("media/a.txt"), b"words").unwrap();
        let made = std::process::Command::new("7z").args(["a", "../snake.7z", "."]).current_dir(&source).output();
        made.is_ok_and(|made| made.status.success()).then(|| fs::read(root.join("snake.7z")).unwrap())
    }

    #[test]
    fn moves_an_install_into_place() {
        let root = std::env::temp_dir().join(format!("flux-homebrew-merge-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let from = root.join("from");
        let fill = || {
            fs::create_dir_all(from.join("Content/Font")).unwrap();
            fs::write(from.join("Content/Font/a.png"), "new").unwrap();
            fs::write(from.join("Content/tile.png"), "tile").unwrap();
        };
        // One the drive lacks, one left empty, and one that holds an older copy.
        for (name, older) in [("new/Game", None), ("empty", Some(false)), ("old", Some(true))] {
            let to = root.join(name);
            fill();
            if older.is_some() {
                fs::create_dir_all(&to).unwrap();
            }
            if older == Some(true) {
                fs::create_dir_all(to.join("Content")).unwrap();
                fs::write(to.join("Content/tile.png"), "old").unwrap();
                fs::write(to.join("save.dat"), "kept").unwrap();
                assert!(!to.join("Content/Font").exists());
            }
            merge(&from, &to).unwrap();
            assert_eq!(fs::read(to.join("Content/Font/a.png")).unwrap(), b"new");
            assert_eq!(fs::read(to.join("Content/tile.png")).unwrap(), b"tile");
            assert_eq!(to.join("save.dat").exists(), older == Some(true));
            assert!(!from.exists());
        }
        // What fails says which file it was.
        fs::create_dir_all(&from).unwrap();
        fs::write(from.join("Content"), "a file where a folder is").unwrap();
        let why = merge(&from, &root.join("old")).unwrap_err();
        assert!(why.starts_with("Moving Content failed"), "{why}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn fetches_installs_updates_and_stops() {
        let root = std::env::temp_dir().join(format!("flux-homebrew-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let Some(zip) = archive(&root) else {
            eprintln!("7z is not here to make the archive");
            return;
        };
        let body = zip.clone();
        let origin = serve(move |at| {
            let repository = REPO.replace("repourl=REPO\n", "").replace("GAMES", &format!("{at}/games.ini")).replace("OTHER", &format!("{at}/gone.ini"));
            vec![("/repo.ini", repository.into_bytes()), ("/games.ini", GAMES.replace("URL", at).into_bytes()), ("/snake.7z", body.clone())]
        });

        // A list that is gone leaves the rest.
        let titles = fetch(&format!("{origin}/repo.ini"), &[]).unwrap();
        assert_eq!(titles.len(), 1);
        assert!(fetch(&format!("{origin}/nothing.ini"), &[]).unwrap_err().contains("no longer has"));

        let package = titles[0].brew.clone().unwrap();
        let drive = root.join("drive");
        // What was there stays beside what comes.
        fs::create_dir_all(drive.join("Homebrew/Snake")).unwrap();
        fs::write(drive.join("Homebrew/Snake/default.xex"), "old").unwrap();
        fs::write(drive.join("Homebrew/Snake/save.dat"), "kept").unwrap();
        // Half of it was downloaded before.
        fs::create_dir_all(drive.join(SCRATCH)).unwrap();
        let half = drive.join(SCRATCH).join(format!("{}.0", short_name(&package.key)));
        fs::write(&half, &zip[..20]).unwrap();
        assert_eq!(on_drive(&package, &drive), 20);

        let (send, progress) = mpsc::channel();
        let placed = run(&package, &drive, &AtomicBool::new(false), &send).unwrap();
        assert_eq!(placed, drive.join("Homebrew/Snake"));
        assert_eq!(fs::read(placed.join("default.xex")).unwrap(), b"XEX2 new");
        assert_eq!(fs::read(placed.join("media/a.txt")).unwrap(), b"words");
        assert_eq!(fs::read(placed.join("save.dat")).unwrap(), b"kept");
        assert_eq!(fs::read_dir(drive.join(SCRATCH)).unwrap().count(), 0);
        drop(send);
        assert!(progress.try_iter().any(|p| matches!(p, Progress::Extracting { .. })));

        let record = Installed { key: package.key.clone(), version: "1.0".into(), folder: placed.clone() };
        mark_installed(&root, &record);
        mark_installed(&root, &record);
        assert_eq!(installed(&root), [record]);

        // Stopped, it leaves nothing, and what is installed stays.
        fs::write(&half, &zip[..20]).unwrap();
        let (send, _progress) = mpsc::channel();
        assert_eq!(run(&package, &drive, &AtomicBool::new(true), &send).unwrap_err(), STOPPED);
        assert_eq!(fs::read_dir(drive.join(SCRATCH)).unwrap().count(), 0);
        assert_eq!(fs::read(placed.join("default.xex")).unwrap(), b"XEX2 new");

        fs::remove_dir_all(&placed).unwrap();
        assert!(installed(&root).is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
