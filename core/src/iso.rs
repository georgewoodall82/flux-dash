//! Installing a downloaded disc image, which is a zip holding an `.iso`: as a
//! Games on Demand package, which the console starts as it does its own, or
//! as the disc's files in a folder. The image is never held or written whole
//! on its way to a package: it is converted as it is unpacked.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::time::{Duration, Instant};

use xbox360_god::{Disc, DiscFile, Locator, PackageWriter};

use crate::http::{self, Credentials};
use crate::library::read_start;
use crate::pieces::{self, Pieces};

/// What is passed between the thread unpacking and the one writing.
const PASSED: usize = 512 << 10;
/// Chunks that may be on their way.
const AHEAD: usize = 6;
const COPY: usize = 256 << 10;
/// Left in a folder until all of a disc is in it, so that another attempt may
/// write over it.
const UNFINISHED: &str = "flux-unfinished";
/// FATX holds no longer a name.
const NAME: usize = 42;
const STOPPED: &str = "Stopped";
/// How often `boot.log` is told how converting is going.
const REPORT: Duration = Duration::from_secs(10);
/// A disc with content to install and less than this beside it is there only
/// to install it: what is left is the program that copies.
const ONLY_INSTALLS: u64 = 1 << 30;
/// What is said of a disc that should add something and holds nothing Flux
/// can copy itself.
pub const RUN_ONCE: &str = "Start it once from the game list to add what it holds";

/// Where an install put things.
#[derive(Debug, PartialEq, Eq)]
pub struct Installed {
    /// The package's header, the executable, or the first file of the content.
    pub path: PathBuf,
    /// The disc was to add something and has to do it itself.
    pub run_once: bool,
}

/// Where a step has got to: the bytes done and those there are.
pub type Told<'a> = &'a mut dyn FnMut(u64, u64);

/// What an install needs to know.
pub struct Job<'a> {
    /// The downloaded zip.
    pub zip: &'a Pieces,
    /// The drive it is for.
    pub root: &'a Path,
    /// A folder on it to work in.
    pub scratch: &'a Path,
    /// Names the files worked with, in `scratch`.
    pub stem: &'a str,
    /// The game's name.
    pub name: &'a str,
    /// Which disc this is, of a game played from more than one.
    pub disk: Option<u8>,
    /// What that disc is for, where its number does not say: "Multiplayer".
    pub what: &'a str,
    /// The disc is sold as one that installs or adds to the game.
    pub adds: bool,
    pub stop: &'a AtomicBool,
    /// Puts the writing thread on a processor.
    pub place: Option<fn()>,
}

fn text(error: io::Error) -> String {
    match error.kind() {
        io::ErrorKind::Interrupted => STOPPED.to_string(),
        io::ErrorKind::StorageFull => "The drive is full".to_string(),
        io::ErrorKind::InvalidData => {
            let why = error.to_string();
            let mut start = why.chars();
            start.next().map_or_else(String::new, |first| first.to_uppercase().chain(start).collect())
        }
        _ => format!("The drive: {error}"),
    }
}

/// Where the time has gone since last said, in microseconds, to find what
/// holds a conversion back.
#[derive(Default)]
struct Spent {
    /// The unpacking thread, on the zip and on waiting for the writer.
    reading: AtomicU32,
    waiting: AtomicU32,
    /// The writing thread, at work and with nothing to do.
    writing: AtomicU32,
    idle: AtomicU32,
}

fn count(to: &AtomicU32, since: Instant) {
    to.fetch_add(since.elapsed().as_micros() as u32, Ordering::Relaxed);
}

/// Takes what `from` has counted, in seconds.
fn taken(from: &AtomicU32) -> f32 {
    from.swap(0, Ordering::Relaxed) as f32 / 1e6
}

impl Spent {
    /// The line for `boot.log`, `bytes` having come out in `seconds`, of which
    /// `hashing` counts the writer's time on hashes, where it makes any.
    fn line(&self, bytes: u64, seconds: f32, hashing: Option<&AtomicU32>) -> String {
        let (reading, waiting) = (taken(&self.reading), taken(&self.waiting));
        let (mut writing, idle) = (taken(&self.writing), taken(&self.idle));
        let hashing = hashing.map(|hashing| {
            let hashing = taken(hashing);
            writing = (writing - hashing).max(0.0);
            format!("hashing {hashing:.1} s, ")
        });
        format!(
            "archive: unpacking {:.0} KB/s; in {seconds:.1} s, reading the zip {reading:.1} s, unzipping {:.1} s, waiting for the writer {waiting:.1} s; writer: {}writing {writing:.1} s, idle {idle:.1} s",
            bytes as f32 / seconds / 1024.0,
            (seconds - reading - waiting).max(0.0),
            hashing.unwrap_or_default(),
        )
    }
}

/// The zip, its reading timed.
struct Timed<R> {
    inner: R,
    spent: Arc<Spent>,
}

impl<R: Read> Read for Timed<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let started = Instant::now();
        let read = self.inner.read(out);
        count(&self.spent.reading, started);
        read
    }
}

impl<R: Seek> Seek for Timed<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.inner.seek(to)
    }
}

/// Hands what is written to another thread, so that unpacking and writing each
/// have a processor.
struct Relay {
    send: SyncSender<Vec<u8>>,
    held: Vec<u8>,
    spent: Arc<Spent>,
}

impl Write for Relay {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.held.extend_from_slice(bytes);
        if self.held.len() >= PASSED {
            self.flush()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if !self.held.is_empty() {
            let held = std::mem::replace(&mut self.held, Vec::with_capacity(PASSED));
            let started = Instant::now();
            let sent = self.send.send(held);
            count(&self.spent.waiting, started);
            sent.map_err(|_| io::Error::other("writing stopped"))?;
        }
        Ok(())
    }
}

/// Unpacks the image in the zip into `out`, which another thread writes.
/// `hashing` is what `out` counts its hashing in, if it does any.
fn unpack<W: Write + Send + 'static>(job: &Job, out: W, hashing: Option<Arc<AtomicU32>>, told: Told) -> Result<W, String> {
    let spent = Arc::new(Spent::default());
    let mut zip = Timed { inner: job.zip.read(), spent: spent.clone() };
    let list = xbox360_zip::entries(&mut zip).map_err(|error| format!("The zip is damaged: {error}"))?;
    let entry = list.iter().filter(|entry| !entry.is_dir()).max_by_key(|entry| entry.size).ok_or("The zip held no files")?;

    let (send, chunks) = mpsc::sync_channel::<Vec<u8>>(AHEAD);
    let place = job.place;
    let counted = spent.clone();
    let writer = std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            if let Some(place) = place {
                place();
            }
            let mut out = out;
            loop {
                let asked = Instant::now();
                let Ok(chunk) = chunks.recv() else { break };
                count(&counted.idle, asked);
                let started = Instant::now();
                out.write_all(&chunk)?;
                count(&counted.writing, started);
            }
            Ok::<W, io::Error>(out)
        })
        .map_err(|_| "A thread could not be started")?;

    let mut relay = Relay { send, held: Vec::with_capacity(PASSED), spent: spent.clone() };
    let step = (entry.size / 400).max(1 << 20);
    let mut last = 0;
    told(0, entry.size);
    // Finding the file in the zip is not part of the rate.
    taken(&spent.reading);
    let (mut since, mut noted) = (Instant::now(), 0);
    let unpacked = xbox360_zip::extract(&mut zip, entry, &mut relay, &mut |done| {
        if done >= last + step || done == entry.size {
            last = done;
            told(done, entry.size);
        }
        if since.elapsed() >= REPORT {
            http::remember(&spent.line(done - noted, since.elapsed().as_secs_f32(), hashing.as_deref()));
            (since, noted) = (Instant::now(), done);
        }
        !job.stop.load(Ordering::Relaxed)
    })
    .and_then(|()| relay.flush());
    // Ends the writer, whose own trouble says more than that it was gone.
    drop(relay);
    let written = writer.join().map_err(|_| "Writing the game failed")?;
    let out = written.map_err(text)?;
    unpacked.map_err(text)?;
    Ok(out)
}

/// The picture the dashboard shows for a title, if Xbox Live still has it.
fn icon(title_id: u32) -> Option<Vec<u8>> {
    let url = format!("http://image.xboxlive.com/global/t.{title_id:08X}/icon/0/8000");
    let mut body = http::open(&url, &Credentials::default(), 0).ok()?;
    if body.status != 200 {
        return None;
    }
    let mut png = Vec::new();
    let mut piece = [0; 4096];
    loop {
        match body.read(&mut piece).ok()? {
            0 => break,
            read => png.extend_from_slice(&piece[..read]),
        }
        if png.len() > xbox360_god::package::MAX_ICON {
            return None;
        }
    }
    png.starts_with(b"\x89PNG").then_some(png)
}

/// `name` as a header shows it: the disc's number stays, when the game is
/// played from more than one.
fn labelled(job: &Job) -> String {
    match job.disk {
        Some(disk) if job.what.is_empty() => format!("{} (Disc {disk})", job.name),
        Some(disk) => format!("{} (Disc {disk}, {})", job.name, job.what),
        None => job.name.to_string(),
    }
}

/// Where a file of the disc goes, if it is in the disc's own `Content` folder:
/// `Content\0000000000000000\<title>\<type>\...`, which an installing disc
/// copies to the drive.
fn content_path(root: &Path, file: &DiscFile) -> Option<PathBuf> {
    let [content, profile, title, kind, rest @ ..] = &file.path[..] else { return None };
    let id = |text: &str| text.len() == 8 && text.bytes().all(|b| b.is_ascii_hexdigit());
    let fits = content.eq_ignore_ascii_case("Content") && profile == "0000000000000000" && id(title) && id(kind) && !rest.is_empty() && rest.iter().all(|name| name.len() <= NAME);
    fits.then(|| {
        let folder = root.join("Content").join(profile).join(title.to_ascii_uppercase()).join(kind.to_ascii_uppercase());
        rest.iter().fold(folder, |at, name| at.join(name))
    })
}

/// Lists what discs have added to a title's content, so that deleting the
/// game can take it too. It sits in the title's own folder.
pub const ADDED: &str = "flux-disc-content.txt";

/// Notes the files of `content` in the list of the title each belongs to.
fn note(root: &Path, content: &[(&DiscFile, PathBuf)]) {
    let titles = root.join("Content").join("0000000000000000");
    for (_, path) in content {
        let Ok(inside) = path.strip_prefix(&titles) else { continue };
        let mut parts = inside.components();
        let Some(title) = parts.next() else { continue };
        let list = titles.join(title).join(ADDED);
        let line = parts.map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let held = fs::read_to_string(&list).unwrap_or_default();
        if held.lines().all(|other| !other.eq_ignore_ascii_case(&line)) {
            // Without the list the game still works.
            let _ = fs::write(&list, format!("{held}{line}\n"));
        }
    }
}

/// What a disc holds: the files it installs, and whether that is all it is
/// for.
fn installs<'d>(job: &Job, disc: &'d Disc) -> (Vec<(&'d DiscFile, PathBuf)>, bool) {
    let content: Vec<_> = disc.files.iter().filter_map(|file| Some((file, content_path(job.root, file)?))).collect();
    let own = |file: &&DiscFile| content_path(job.root, file).is_none() && !file.path[0].eq_ignore_ascii_case("$SystemUpdate");
    let only = !content.is_empty() && disc.files.iter().filter(own).map(|file| file.size).sum::<u64>() < ONLY_INSTALLS;
    (content, only)
}

/// Copies `files` of the disc in `volume` to their places, telling of `done`
/// out of `total` bytes. None of them is left half written.
fn copy<R: Read + Seek>(job: &Job, volume: &mut R, files: &[(&DiscFile, PathBuf)], told: Told) -> Result<(), String> {
    // Noted first: stopping part way leaves files that are still the game's.
    note(job.root, files);
    let total: u64 = files.iter().map(|(file, _)| file.size).sum();
    let step = (total / 400).max(1 << 20);
    let (mut done, mut last) = (0u64, 0u64);
    let mut piece = vec![0; COPY];
    told(0, total);
    for (file, path) in files {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder).map_err(text)?;
        }
        let written = (|| {
            let mut out = File::create(path).map_err(text)?;
            volume.seek(SeekFrom::Start(file.offset)).map_err(text)?;
            let mut left = file.size;
            while left > 0 {
                if job.stop.load(Ordering::Relaxed) {
                    return Err(STOPPED.to_string());
                }
                let take = left.min(COPY as u64) as usize;
                volume.read_exact(&mut piece[..take]).map_err(text)?;
                out.write_all(&piece[..take]).map_err(text)?;
                left -= take as u64;
                done += take as u64;
                if done >= last + step || done == total {
                    last = done;
                    told(done, total);
                }
            }
            out.sync_all().map_err(text)
        })();
        if let Err(why) = written {
            let _ = fs::remove_file(path);
            return Err(why);
        }
    }
    Ok(())
}

/// Installs the image: what it has for the drive's content goes there, and
/// unless that is all it is for, it is converted to a package. Answers with the
/// path of the package's header, or of the first file installed.
pub fn to_package(job: &Job, fetch_icon: bool, told: Told, copying: Told) -> Result<Installed, String> {
    let parts = job.scratch.join(format!("{}.god", job.stem));
    let _ = fs::remove_dir_all(&parts);
    let result = package(job, &parts, fetch_icon, told, copying);
    // Its parts are of no use without the rest, and are very big.
    let _ = fs::remove_dir_all(&parts);
    result
}

fn package(job: &Job, parts: &Path, fetch_icon: bool, told: Told, copying: Told) -> Result<Installed, String> {
    let writer = PackageWriter::new(parts).map_err(text)?;
    let hashing = writer.hashing();
    let locator = unpack(job, Locator::new(writer), Some(hashing), told)?;
    let mut package = locator.finish().and_then(PackageWriter::finish).map_err(text)?;
    let length = package.length();
    let disc = Disc::read_any(&mut package, length).map_err(text)?;
    let (content, only) = installs(job, &disc);
    if !content.is_empty() {
        // The image is all here: the zip's room is better used.
        job.zip.remove();
        copy(job, &mut package, &content, copying)?;
    }
    if only {
        return Ok(Installed { path: content[0].1.clone(), run_once: false });
    }
    if !disc.bootable {
        return Err("There is nothing on this disc to install or start".to_string());
    }
    let run_once = content.is_empty() && job.adds;
    if run_once {
        http::remember(&format!("archive: {}: no Content folder on it, installed as it is", job.name));
    }
    let icon = if fetch_icon { icon(disc.execution.title_id) } else { None };
    // One that has to be run to add its things is told from the game.
    let title = match (run_once && job.disk.is_none(), disc.execution.disc_number) {
        (false, _) => labelled(job),
        (true, number) if number > 0 && disc.execution.disc_count > 1 => format!("{} (Disc {number}, Add-ons)", job.name),
        (true, _) => format!("{} (Add-ons)", job.name),
    };
    let header = package.seal(&disc.execution, disc.original, disc.used, &title, icon.as_deref()).map_err(text)?;

    let folder = job.root.join("Content").join("0000000000000000").join(&header.title).join(&header.content_type);
    // A package is named for its media id. Should another disc of the game
    // have the same, neither is to replace the other.
    let taken = read_start(&folder.join(&header.name), 0x368).is_some_and(|held| held.get(0x366).is_some_and(|&number| number != disc.execution.disc_number));
    let name = if taken { format!("{}{:02X}", header.name, disc.execution.disc_number) } else { header.name.clone() };
    let data = folder.join(format!("{name}.data"));
    let destination = folder.join(&name);
    // The header goes first and comes last, so that no half of a game is seen.
    if destination.exists() {
        fs::remove_file(&destination).map_err(text)?;
    }
    if data.exists() {
        fs::remove_dir_all(&data).map_err(text)?;
    }
    fs::create_dir_all(&data).map_err(text)?;
    for name in package.part_names() {
        fs::rename(parts.join(&name), data.join(&name)).map_err(text)?;
    }
    let mut file = File::create(&destination).map_err(text)?;
    file.write_all(&header.bytes).and_then(|()| file.sync_all()).map_err(text)?;
    Ok(Installed { path: destination, run_once })
}

/// The partition as written out for a folder, and the note that it is whole.
fn volume(scratch: &Path, stem: &str) -> (Pieces, PathBuf) {
    (Pieces::new(scratch.join(format!("{stem}.vol")), pieces::PIECE), scratch.join(format!("{stem}.vol-done")))
}

/// Whether all of the partition is written out, so that extracting it needs
/// the zip no more.
pub fn unpacked(scratch: &Path, stem: &str) -> bool {
    let (volume, whole) = volume(scratch, stem);
    fs::read_to_string(whole).ok().and_then(|length| length.parse().ok()) == Some(volume.length())
}

/// The bytes written out for a folder that are still there.
pub fn written(scratch: &Path, stem: &str) -> u64 {
    volume(scratch, stem).0.length()
}

/// Lets go of what was written out for a folder.
pub fn forget(scratch: &Path, stem: &str) {
    let (volume, whole) = volume(scratch, stem);
    let _ = fs::remove_file(whole);
    volume.remove();
}

/// A name the drive takes for a folder.
fn folder_name(name: &str) -> String {
    let kept: String = name.chars().map(|c| if c.is_ascii_graphic() && !"<>:\"/\\|?*+,;=".contains(c) || c == ' ' || c == ',' { c } else { '_' }).collect();
    let mut kept: String = kept.chars().take(NAME).collect();
    while kept.ends_with([' ', '.']) {
        kept.pop();
    }
    if kept.is_empty() { "Game".to_string() } else { kept }
}

/// Unpacks the image's files into a folder of the drive's `Games`. Answers
/// with the path of the executable.
///
/// The image's partition is written out first, since its files are not where
/// their order would have them.
pub fn to_folder(job: &Job, unpacking: Told, copying: Told) -> Result<Installed, String> {
    let written = unpacked(job.scratch, job.stem);
    let (volume, whole) = volume(job.scratch, job.stem);
    if !written {
        volume.remove();
        let locator = unpack(job, Locator::new(volume.append()), None, unpacking)?;
        let mut writer = locator.finish().map_err(text)?;
        writer.sync().map_err(text)?;
        drop(writer);
        fs::write(&whole, volume.length().to_string()).map_err(text)?;
    }
    let mut reader = volume.read();
    let disc = Disc::read_any(&mut reader, volume.length()).map_err(text)?;
    let (content, only) = installs(job, &disc);
    if only {
        job.zip.remove();
        copy(job, &mut reader, &content, copying)?;
        forget(job.scratch, job.stem);
        return Ok(Installed { path: content[0].1.clone(), run_once: false });
    }
    if !disc.bootable {
        return Err("There is nothing on this disc to install or start".to_string());
    }
    // What goes to the drive's content is not wanted in the folder as well.
    let kept = |path: &[String]| !content.iter().any(|(file, _)| file.path.starts_with(path));
    let files: Vec<_> = disc.files.iter().filter(|file| content_path(job.root, file).is_none()).collect();
    if let Some(long) = files.iter().flat_map(|file| &file.path).find(|name| name.len() > NAME) {
        return Err(format!("A file on this disc has too long a name for the drive ({long}): get it as Games on Demand"));
    }
    // The discs of a game sit side by side, as DashLaunch looks for them.
    let mut folder = job.root.join("Games").join(folder_name(job.name));
    if let Some(disk) = job.disk {
        folder.push(format!("disk{disk}"));
    }
    let marker = folder.join(UNFINISHED);
    let ours = marker.exists();
    if !ours && fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(format!("There is already a folder called {} in Games", folder.strip_prefix(job.root.join("Games")).unwrap_or(&folder).display()));
    }
    // Nothing more can stand in the way that another way of installing it
    // would get past, so the download is let go for the room.
    job.zip.remove();
    fs::create_dir_all(&folder).map_err(text)?;
    fs::write(&marker, b"").map_err(text)?;

    let executable = if disc.original { "default.xbe" } else { "default.xex" };
    let starts = |path: &[String]| path.len() == 1 && path[0].eq_ignore_ascii_case(executable);
    for path in disc.folders.iter().filter(|path| kept(path)) {
        fs::create_dir_all(path.iter().fold(folder.clone(), |at, name| at.join(name))).map_err(text)?;
    }
    if !content.is_empty() {
        copy(job, &mut reader, &content, copying)?;
    }
    let total: u64 = files.iter().map(|file| file.size).sum();
    let step = (total / 400).max(1 << 20);
    let (mut done, mut last) = (0u64, 0u64);
    let mut piece = vec![0; COPY];
    // In the order they lie, and the executable last of all: until it is
    // there, the folder is not taken for a game.
    let mut files = files;
    files.sort_by_key(|file| (starts(&file.path), file.offset));
    copying(0, total);
    let mut placed = None;
    for file in files {
        let path = file.path.iter().fold(folder.clone(), |at, name| at.join(name));
        let mut out = File::create(&path).map_err(text)?;
        reader.seek(SeekFrom::Start(file.offset)).map_err(text)?;
        let mut left = file.size;
        while left > 0 {
            if job.stop.load(Ordering::Relaxed) {
                // Half a game is of no use: the marker says it is ours.
                drop(out);
                let _ = fs::remove_dir_all(&folder);
                return Err(STOPPED.to_string());
            }
            let take = left.min(COPY as u64) as usize;
            reader.read_exact(&mut piece[..take]).map_err(text)?;
            out.write_all(&piece[..take]).map_err(text)?;
            left -= take as u64;
            done += take as u64;
            if done >= last + step || done == total {
                last = done;
                copying(done, total);
            }
        }
        if starts(&file.path) {
            out.sync_all().map_err(text)?;
            placed = Some(path);
        }
    }
    fs::remove_file(&marker).map_err(text)?;
    forget(job.scratch, job.stem);
    let run_once = content.is_empty() && job.adds;
    placed.map(|path| Installed { path, run_once }).ok_or_else(|| "There is no game to start on this disc".to_string())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A disc's partition: `default.xex` and `data/big.bin`.
    pub fn disc(big: usize) -> (Vec<u8>, Vec<u8>) {
        const SECTOR: usize = 0x800;
        let (root, data, xex, file) = (0x21usize, 0x22usize, 0x23usize, 0x30usize);
        let contents: Vec<u8> = (0..big as u32).map(|i| (i.wrapping_mul(2654435761) >> 11) as u8).collect();
        let mut image = vec![0; file * SECTOR + big + 64 * 1024];
        let descriptor = 0x20 * SECTOR;
        image[descriptor..descriptor + 20].copy_from_slice(b"MICROSOFT*XBOX*MEDIA");
        image[descriptor + 20..descriptor + 24].copy_from_slice(&(root as u32).to_le_bytes());
        image[descriptor + 24..descriptor + 28].copy_from_slice(&(SECTOR as u32).to_le_bytes());
        let mut entry = |table: usize, at: usize, right: u16, sector: usize, size: usize, attributes: u8, name: &str| {
            let at = table * SECTOR + at;
            image[at + 2..at + 4].copy_from_slice(&right.to_le_bytes());
            image[at + 4..at + 8].copy_from_slice(&(sector as u32).to_le_bytes());
            image[at + 8..at + 12].copy_from_slice(&(size as u32).to_le_bytes());
            image[at + 12] = attributes;
            image[at + 13] = name.len() as u8;
            image[at + 14..at + 14 + name.len()].copy_from_slice(name.as_bytes());
        };
        entry(root, 0, 7, xex, 0x80, 0x20, "default.xex");
        entry(root, 28, 0, data, 28, 0x10, "data");
        entry(data, 0, 0, file, big, 0x20, "big.bin");
        let executable = &mut image[xex * SECTOR..];
        executable[..4].copy_from_slice(b"XEX2");
        executable[20..24].copy_from_slice(&1u32.to_be_bytes());
        executable[24..28].copy_from_slice(&0x0004_0006u32.to_be_bytes());
        executable[28..32].copy_from_slice(&0x40u32.to_be_bytes());
        executable[0x40..0x44].copy_from_slice(&0x1234_ABCDu32.to_be_bytes());
        executable[0x4c..0x50].copy_from_slice(&0x4D53_07E6u32.to_be_bytes());
        executable[0x50..0x54].copy_from_slice(&[2, 0, 1, 1]);
        image[file * SECTOR..file * SECTOR + big].copy_from_slice(&contents);
        (image, contents)
    }

    /// A zip holding `data`, stored, as its one file.
    fn zip(data: &[u8]) -> Vec<u8> {
        let (name, crc, length) = (b"Game.iso", crc32fast::hash(data), data.len() as u32);
        let fields = |out: &mut Vec<u8>| {
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&length.to_le_bytes());
            out.extend_from_slice(&length.to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        };
        let mut zip = vec![0x50, 0x4b, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        fields(&mut zip);
        zip.extend_from_slice(&[0, 0]);
        zip.extend_from_slice(name);
        zip.extend_from_slice(data);
        let list_at = zip.len() as u32;
        let mut list = vec![0x50, 0x4b, 1, 2, 20, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        fields(&mut list);
        list.extend_from_slice(&[0; 16]);
        list.extend_from_slice(name);
        zip.extend_from_slice(&list);
        zip.extend_from_slice(&[0x50, 0x4b, 5, 6, 0, 0, 0, 0, 1, 0, 1, 0]);
        zip.extend_from_slice(&(list.len() as u32).to_le_bytes());
        zip.extend_from_slice(&list_at.to_le_bytes());
        zip.extend_from_slice(&[0, 0]);
        zip
    }

    /// The pretend disc with `Content/0000000000000000/4D5307E6/00000002/PACK`
    /// on it, the file of `size` bytes.
    fn installing_disc(size: usize) -> (Vec<u8>, Vec<u8>) {
        const SECTOR: usize = 0x800;
        let (mut image, _) = disc(1000);
        let pack: Vec<u8> = (0..size as u32).map(|i| (i % 251) as u8).collect();
        let first = image.len().div_ceil(SECTOR);
        let at = first + 5;
        image.resize(at * SECTOR + size + 4096, 0);
        let mut entry = |table: usize, at: usize, right: u16, sector: usize, size: usize, attributes: u8, name: &str| {
            let at = table * SECTOR + at;
            image[at + 2..at + 4].copy_from_slice(&right.to_le_bytes());
            image[at + 4..at + 8].copy_from_slice(&(sector as u32).to_le_bytes());
            image[at + 8..at + 12].copy_from_slice(&(size as u32).to_le_bytes());
            image[at + 12] = attributes;
            image[at + 13] = name.len() as u8;
            image[at + 14..at + 14 + name.len()].copy_from_slice(name.as_bytes());
        };
        // The root's `data` entry, at 28, now leads on to `content`, at 48.
        entry(0x21, 28, 12, 0x22, 28, 0x10, "data");
        entry(0x21, 48, 0, first, SECTOR, 0x10, "content");
        entry(first, 0, 0, first + 1, SECTOR, 0x10, "0000000000000000");
        entry(first + 1, 0, 0, first + 2, SECTOR, 0x10, "4d5307e6");
        entry(first + 2, 0, 0, first + 3, SECTOR, 0x10, "00000002");
        entry(first + 3, 0, 0, at, size, 0x20, "PACK");
        image[at * SECTOR..at * SECTOR + size].copy_from_slice(&pack);
        (image, pack)
    }

    #[test]
    fn a_disc_that_only_installs_leaves_no_game() {
        let root = std::env::temp_dir().join(format!("flux-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let scratch = root.join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        let (partition, pack) = installing_disc(70_000);
        let pieces = Pieces::new(scratch.join("a.zip"), 1 << 20);
        let stop = AtomicBool::new(false);
        let job = Job { zip: &pieces, root: &root, scratch: &scratch, stem: "a", name: "A Game", disk: None, what: "", adds: true, stop: &stop, place: None };
        let installed = root.join("Content/0000000000000000/4D5307E6/00000002/PACK");

        for folder in [false, true] {
            let _ = fs::remove_dir_all(root.join("Content"));
            pieces.append().write_all(&zip(&partition)).unwrap();
            let mut copied = (0, 0);
            let copying = &mut |done, total| copied = (done, total);
            let done = if folder { to_folder(&job, &mut |_, _| {}, copying) } else { to_package(&job, false, &mut |_, _| {}, copying) }.unwrap();
            assert_eq!(done, Installed { path: installed.clone(), run_once: false });
            assert!(fs::read(&installed).unwrap() == pack);
            assert_eq!(copied, (70_000, 70_000));
            assert!(!root.join("Content/0000000000000000/4D5307E6/00007000").exists());
            assert!(!root.join("Games").exists());
        }

        // Stopped while copying, no part of a package is left.
        let _ = fs::remove_dir_all(root.join("Content"));
        pieces.append().write_all(&zip(&partition)).unwrap();
        let stopping = &mut |_, _| stop.store(true, Ordering::Relaxed);
        assert_eq!(to_package(&job, false, &mut |_, _| {}, stopping).unwrap_err(), STOPPED);
        assert!(!installed.exists());

        // One sold as installing that holds nothing to copy is a game to run.
        stop.store(false, Ordering::Relaxed);
        pieces.remove();
        pieces.append().write_all(&zip(&disc(1000).0)).unwrap();
        assert!(to_package(&job, false, &mut |_, _| {}, &mut |_, _| {}).unwrap().run_once);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn discs_of_one_game_sit_side_by_side() {
        let root = std::env::temp_dir().join(format!("flux-disks-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let scratch = root.join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        let (partition, _) = disc(1000);
        let pieces = Pieces::new(scratch.join("a.zip"), 1 << 20);
        let stop = AtomicBool::new(false);
        let mut headers = Vec::new();
        for disk in [1, 2] {
            let job = Job { zip: &pieces, root: &root, scratch: &scratch, stem: "a", name: "Long Game", disk: Some(disk), what: "", adds: false, stop: &stop, place: None };
            pieces.append().write_all(&zip(&partition)).unwrap();
            let folder = to_folder(&job, &mut |_, _| {}, &mut |_, _| {}).unwrap().path;
            assert_eq!(folder, root.join(format!("Games/Long Game/disk{disk}/default.xex")));
            // The same pretend disc each time: the second does not replace the
            // first, since its number is not its header's.
            let mut image = partition.clone();
            image[0x23 * 0x800 + 0x52] = disk;
            pieces.append().write_all(&zip(&image)).unwrap();
            headers.push(to_package(&job, false, &mut |_, _| {}, &mut |_, _| {}).unwrap().path);
        }
        assert_ne!(headers[0], headers[1]);
        let title = crate::formats::package_header(&fs::read(&headers[1]).unwrap()).unwrap().title;
        assert_eq!(title, "Long Game (Disc 2)");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn installs_a_downloaded_disc_either_way() {
        let root = std::env::temp_dir().join(format!("flux-iso-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let scratch = root.join("scratch");
        fs::create_dir_all(&scratch).unwrap();
        let (partition, contents) = disc(3_000_000);
        // As a disc of the second layout has it, after a little video.
        let mut image = vec![7; 0x0208_0000];
        image.extend_from_slice(&partition);
        let archive = zip(&image);
        let pieces = Pieces::new(scratch.join("a.zip"), 1 << 20);
        pieces.append().write_all(&archive).unwrap();
        let stop = AtomicBool::new(false);
        let job = Job { zip: &pieces, root: &root, scratch: &scratch, stem: "a", name: "A Game: Again", disk: None, what: "", adds: false, stop: &stop, place: None };

        let mut reached = (0, 0);
        let header = to_package(&job, false, &mut |done, total| reached = (done, total), &mut |_, _| {}).unwrap().path;
        assert_eq!(header, root.join("Content/0000000000000000/4D5307E6/00007000/1234ABCD"));
        assert_eq!(reached, (image.len() as u64, image.len() as u64));
        let bytes = fs::read(&header).unwrap();
        let read = crate::formats::package_header(&bytes).unwrap();
        assert_eq!((read.title_id, read.title.as_str()), (0x4D53_07E6, "A Game: Again"));
        assert!(header.with_file_name("1234ABCD.data").join("Data0000").is_file());
        assert!(!scratch.join("a.god").exists());

        let unfinished = root.join("Games/A Game_ Again");
        let mut copied = (0, 0);
        let executable = to_folder(&job, &mut |_, _| {}, &mut |done, total| copied = (done, total)).unwrap().path;
        assert_eq!(executable, unfinished.join("default.xex"));
        assert!(fs::read(unfinished.join("data/big.bin")).unwrap() == contents);
        assert_eq!(copied.0, contents.len() as u64 + 0x80);
        assert!(!unfinished.join(UNFINISHED).exists());
        // Nothing is left of the download or of what it was unpacked to.
        assert_eq!(fs::read_dir(&scratch).unwrap().count(), 0);

        // A folder that is someone's already is left alone, and the download
        // kept so that it may still be had as a package.
        pieces.append().write_all(&archive).unwrap();
        assert!(to_folder(&job, &mut |_, _| {}, &mut |_, _| {}).unwrap_err().starts_with("There is already a folder"));
        assert_eq!(pieces.length(), archive.len() as u64);
        // Stopped, no half of a game is left to be seen.
        stop.store(true, Ordering::Relaxed);
        fs::remove_dir_all(&unfinished).unwrap();
        assert_eq!(to_package(&job, false, &mut |_, _| {}, &mut |_, _| {}).unwrap_err(), STOPPED);
        assert!(!scratch.join("a.god").exists());
        // Stopped part way through copying, the folder begun goes too.
        stop.store(false, Ordering::Relaxed);
        let copying = &mut |_, _| stop.store(true, Ordering::Relaxed);
        assert_eq!(to_folder(&job, &mut |_, _| {}, copying).unwrap_err(), STOPPED);
        assert!(!unfinished.exists());

        // Damaged, it is not installed.
        stop.store(false, Ordering::Relaxed);
        pieces.remove();
        fs::remove_dir_all(root.join("Content")).unwrap();
        let mut damaged = archive.clone();
        let middle = damaged.len() - 100_000;
        damaged[middle] ^= 1;
        pieces.append().write_all(&damaged).unwrap();
        assert!(to_package(&job, false, &mut |_, _| {}, &mut |_, _| {}).unwrap_err().contains("checksum"));
        assert!(!root.join("Content").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
