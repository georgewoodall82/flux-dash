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

use xbox360_god::{Disc, Execution, Locator, PackageWriter};

use crate::http::{self, Credentials};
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

/// `name` as a header and a folder show it: the disc's number stays, when
/// there is more than one.
fn labelled(name: &str, execution: &Execution) -> String {
    if execution.disc_count > 1 && !name.contains("(Disc ") { format!("{name} (Disc {})", execution.disc_number) } else { name.to_string() }
}

/// Converts the image to a package and puts it among the drive's content.
/// Answers with the path of its header.
pub fn to_package(job: &Job, fetch_icon: bool, told: Told) -> Result<PathBuf, String> {
    let parts = job.scratch.join(format!("{}.god", job.stem));
    let _ = fs::remove_dir_all(&parts);
    let result = package(job, &parts, fetch_icon, told);
    // Its parts are of no use without the rest, and are very big.
    let _ = fs::remove_dir_all(&parts);
    result
}

fn package(job: &Job, parts: &Path, fetch_icon: bool, told: Told) -> Result<PathBuf, String> {
    let writer = PackageWriter::new(parts).map_err(text)?;
    let hashing = writer.hashing();
    let locator = unpack(job, Locator::new(writer), Some(hashing), told)?;
    let mut package = locator.finish().and_then(PackageWriter::finish).map_err(text)?;
    let length = package.length();
    let disc = Disc::read(&mut package, length).map_err(text)?;
    let icon = if fetch_icon { icon(disc.execution.title_id) } else { None };
    let title = labelled(job.name, &disc.execution);
    let header = package.seal(&disc.execution, disc.original, disc.used, &title, icon.as_deref()).map_err(text)?;

    let folder = job.root.join("Content").join("0000000000000000").join(&header.title).join(&header.content_type);
    let data = folder.join(format!("{}.data", header.name));
    let destination = folder.join(&header.name);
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
    Ok(destination)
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
pub fn to_folder(job: &Job, unpacking: Told, copying: Told) -> Result<PathBuf, String> {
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
    let disc = Disc::read(&mut reader, volume.length()).map_err(text)?;
    if let Some(long) = disc.files.iter().flat_map(|file| &file.path).chain(disc.folders.iter().flatten()).find(|name| name.len() > NAME) {
        return Err(format!("A file on this disc has too long a name for the drive ({long}): get it as Games on Demand"));
    }
    let folder = job.root.join("Games").join(folder_name(&labelled(job.name, &disc.execution)));
    let marker = folder.join(UNFINISHED);
    let ours = marker.exists();
    if !ours && fs::read_dir(&folder).is_ok_and(|mut entries| entries.next().is_some()) {
        return Err(format!("There is already a folder called {} in Games", folder.file_name().unwrap_or_default().to_string_lossy()));
    }
    // Nothing more can stand in the way that another way of installing it
    // would get past, so the download is let go for the room.
    job.zip.remove();
    fs::create_dir_all(&folder).map_err(text)?;
    fs::write(&marker, b"").map_err(text)?;

    let executable = if disc.original { "default.xbe" } else { "default.xex" };
    let starts = |path: &[String]| path.len() == 1 && path[0].eq_ignore_ascii_case(executable);
    for path in &disc.folders {
        fs::create_dir_all(path.iter().fold(folder.clone(), |at, name| at.join(name))).map_err(text)?;
    }
    let total: u64 = disc.files.iter().map(|file| file.size).sum();
    let step = (total / 400).max(1 << 20);
    let (mut done, mut last) = (0u64, 0u64);
    let mut piece = vec![0; COPY];
    // In the order they lie, and the executable last of all: until it is
    // there, the folder is not taken for a game.
    let mut files: Vec<_> = disc.files.iter().collect();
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
    placed.ok_or_else(|| "There is no game to start on this disc".to_string())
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
        let job = Job { zip: &pieces, root: &root, scratch: &scratch, stem: "a", name: "A Game: Again", stop: &stop, place: None };

        let mut reached = (0, 0);
        let header = to_package(&job, false, &mut |done, total| reached = (done, total)).unwrap();
        assert_eq!(header, root.join("Content/0000000000000000/4D5307E6/00007000/1234ABCD"));
        assert_eq!(reached, (image.len() as u64, image.len() as u64));
        let bytes = fs::read(&header).unwrap();
        let read = crate::formats::package_header(&bytes).unwrap();
        assert_eq!((read.title_id, read.title.as_str()), (0x4D53_07E6, "A Game: Again"));
        assert!(header.with_file_name("1234ABCD.data").join("Data0000").is_file());
        assert!(!scratch.join("a.god").exists());

        let unfinished = root.join("Games/A Game_ Again");
        let mut copied = (0, 0);
        let executable = to_folder(&job, &mut |_, _| {}, &mut |done, total| copied = (done, total)).unwrap();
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
        assert_eq!(to_package(&job, false, &mut |_, _| {}).unwrap_err(), STOPPED);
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
        assert!(to_package(&job, false, &mut |_, _| {}).unwrap_err().contains("checksum"));
        assert!(!root.join("Content").exists());
        let _ = fs::remove_dir_all(&root);
    }
}
