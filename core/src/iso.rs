//! Installing a disc image as it is unpacked from its zip: as a Games on Demand
//! package, which the console starts as it does its own, or as the disc's
//! files in a folder. The image is never held or written whole on its way to a
//! package.

use std::cell::Cell;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::{Duration, Instant};

use xbox360_god::{Disc, DiscFile, Locator, Package, PackageWriter};

use crate::http::{self, Credentials};
use crate::intake::{Sink, text};
use crate::library::read_start;

/// Files are copied this much at a time: a drive that is read and written in
/// turns spends the less of it moving between the two.
const COPY: usize = 16 << 20;
/// How much is written at once of what only comes from the network.
const GATHERED: usize = 4 << 20;
/// Left in a folder until all of a disc is in it, so that another attempt may
/// write over it.
const UNFINISHED: &str = "flux-unfinished";
/// FATX holds no longer a name.
const NAME: usize = 42;
const STOPPED: &str = "Stopped";
/// How often `boot.log` is told how copying is going.
const REPORT: Duration = Duration::from_secs(10);
/// A disc with content to install and less than this beside it is there only
/// to install it: what is left is the program that copies.
const ONLY_INSTALLS: u64 = 1 << 30;
/// What is said of a disc that should add something and holds nothing Flux
/// can copy itself.
pub const RUN_ONCE: &str = "Start it once from the game list to add what it holds";

/// What a package starts with, as the files a disc installs do.
const PACKAGES: [&[u8; 4]; 3] = [b"LIVE", b"PIRS", b"CON "];
/// A disc's files start on one of these.
const SECTOR: usize = 0x800;
/// The most a file of [`Segments`] holds: FAT has none of 4 GiB.
const MOST: u64 = 0xffff_0000;

/// A partition written to the drive as it comes, with a new file begun wherever
/// a package starts. Where each file on a disc is cannot be known until all of
/// it has been by, but what an install disc is for is packages: each is then a
/// file already, to be moved into place rather than copied.
struct Segments {
    folder: PathBuf,
    /// Where in the partition each file starts.
    starts: Vec<u64>,
    file: Option<BufWriter<File>>,
    /// Bytes written to the files.
    at: u64,
    /// The start of a sector, not enough of it yet to tell what it is.
    held: Vec<u8>,
    most: u64,
}

impl Segments {
    fn new(folder: &Path) -> io::Result<Segments> {
        fs::create_dir_all(folder)?;
        Ok(Segments { folder: folder.to_path_buf(), starts: Vec::new(), file: None, at: 0, held: Vec::new(), most: MOST })
    }

    /// Bytes taken so far.
    fn length(&self) -> u64 {
        self.at + self.held.len() as u64
    }

    /// Sees that all it has taken is on the drive or in what this gives, from
    /// which [`resume`](Self::resume) carries on.
    fn save(&mut self) -> io::Result<Vec<u8>> {
        if let Some(file) = &mut self.file {
            file.flush()?;
            file.get_ref().sync_all()?;
        }
        let mut state = Vec::new();
        for number in [self.at, self.starts.len() as u64].iter().chain(&self.starts) {
            state.extend_from_slice(&number.to_le_bytes());
        }
        state.push(u8::from(self.file.is_some()));
        state.extend_from_slice(&self.held);
        Ok(state)
    }

    /// Carries on with the files in `folder` from what [`save`](Self::save)
    /// gave. What was written after that is written over.
    fn resume(folder: &Path, state: &[u8]) -> io::Result<Segments> {
        let short = || io::Error::new(io::ErrorKind::InvalidData, "what was kept of the disc is damaged");
        let number = |index: usize| state.get(index * 8..index * 8 + 8).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes).ok_or_else(short);
        let (at, count) = (number(0)?, number(1)?);
        if count > state.len() as u64 / 8 {
            return Err(short());
        }
        let starts = (0..count as usize).map(|index| number(index + 2)).collect::<io::Result<Vec<_>>>()?;
        let rest = state.get((count as usize + 2) * 8..).ok_or_else(short)?;
        let (&open, held) = rest.split_first().ok_or_else(short)?;
        for (index, start) in starts.iter().enumerate() {
            let path = folder.join(format!("{index:04}"));
            let length = starts.get(index + 1).unwrap_or(&at).checked_sub(*start).ok_or_else(short)?;
            if fs::metadata(path)?.len() < length {
                return Err(short());
            }
        }
        let mut file = None;
        if let (true, Some(start)) = (open != 0, starts.last()) {
            let mut last = OpenOptions::new().write(true).open(folder.join(format!("{:04}", starts.len() - 1)))?;
            last.set_len(at - start)?;
            last.seek(SeekFrom::End(0))?;
            file = Some(BufWriter::with_capacity(GATHERED, last));
        }
        Ok(Segments { folder: folder.to_path_buf(), starts, file, at, held: held.to_vec(), most: MOST })
    }

    /// Reads what [`save`](Self::save) has just seen onto the drive.
    fn so_far(&self) -> Cut {
        Cut { folder: self.folder.clone(), starts: self.starts.clone(), length: self.at }
    }

    /// Ends the file being written, so that the next byte starts another.
    fn cut(&mut self) -> io::Result<()> {
        if let Some(file) = self.file.take() {
            file.into_inner().map_err(|error| error.into_error())?.sync_all()?;
        }
        Ok(())
    }

    fn put(&mut self, mut bytes: &[u8]) -> io::Result<()> {
        while !bytes.is_empty() {
            if self.starts.last().is_some_and(|start| self.at - start >= self.most) {
                self.cut()?;
            }
            let file = match &mut self.file {
                Some(file) => file,
                empty => {
                    let path = self.folder.join(format!("{:04}", self.starts.len()));
                    self.starts.push(self.at);
                    empty.insert(BufWriter::with_capacity(GATHERED, File::create(path)?))
                }
            };
            let room = self.most - (self.at - self.starts.last().copied().unwrap_or(0));
            let take = (bytes.len() as u64).min(room) as usize;
            file.write_all(&bytes[..take])?;
            self.at += take as u64;
            bytes = &bytes[take..];
        }
        Ok(())
    }

    /// Writes what is left and gives what was written.
    fn finish(mut self) -> io::Result<Cut> {
        let held = std::mem::take(&mut self.held);
        self.put(&held)?;
        self.cut()?;
        Ok(Cut { folder: self.folder, starts: self.starts, length: self.at })
    }
}

impl Write for Segments {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let joined;
        let data = if self.held.is_empty() {
            bytes
        } else {
            let mut held = std::mem::take(&mut self.held);
            held.extend_from_slice(bytes);
            joined = held;
            &joined[..]
        };
        // Where the first sector in `data` starts.
        let mut next = (self.at.next_multiple_of(SECTOR as u64) - self.at) as usize;
        let mut from = 0;
        while next + 4 <= data.len() {
            if PACKAGES.iter().any(|magic| data[next..next + 4] == magic[..]) {
                self.put(&data[from..next])?;
                self.cut()?;
                from = next;
            }
            next += SECTOR;
        }
        // A sector too little of which is here waits for the rest.
        let end = next.min(data.len());
        self.put(&data[from..end])?;
        self.held = data[end..].to_vec();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), BufWriter::flush)
    }
}

/// The files a partition was written to. Reading them gives it back.
struct Cut {
    folder: PathBuf,
    starts: Vec<u64>,
    length: u64,
}

impl Cut {
    fn path(&self, number: usize) -> PathBuf {
        self.folder.join(format!("{number:04}"))
    }

    fn end(&self, number: usize) -> u64 {
        self.starts.get(number + 1).copied().unwrap_or(self.length)
    }

    /// The file that has all of `file` at its start.
    fn whole(&self, file: &DiscFile) -> Option<usize> {
        let number = self.starts.binary_search(&file.offset).ok()?;
        (file.size > 0 && self.end(number) - file.offset >= file.size).then_some(number)
    }

    fn read(&self) -> CutReader<'_> {
        CutReader { cut: self, at: 0, open: None }
    }
}

struct CutReader<'a> {
    cut: &'a Cut,
    at: u64,
    open: Option<(usize, File)>,
}

impl Read for CutReader<'_> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.cut.length || out.is_empty() {
            return Ok(0);
        }
        let number = self.cut.starts.partition_point(|&start| start <= self.at) - 1;
        if self.open.as_ref().is_none_or(|(open, _)| *open != number) {
            self.open = Some((number, File::open(self.cut.path(number))?));
        }
        let Some((_, file)) = self.open.as_mut() else {
            return Ok(0);
        };
        let take = (out.len() as u64).min(self.cut.end(number) - self.at) as usize;
        file.seek(SeekFrom::Start(self.at - self.cut.starts[number]))?;
        let read = file.read(&mut out[..take])?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "part of the disc is missing"));
        }
        self.at += read as u64;
        Ok(read)
    }
}

impl Seek for CutReader<'_> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.cut.length.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek to before the start"))?;
        Ok(self.at)
    }
}

/// Puts what an install disc has for the drive's content where it goes. A file
/// that was cut out whole is shortened to its length and moved there; any other
/// is copied.
fn put_in_place(job: &Job, cut: &Cut, content: &[(&DiscFile, PathBuf)], told: Told) -> Result<(), String> {
    let (mut whole, mut rest, mut moving) = (Vec::new(), Vec::new(), Vec::new());
    for (file, path) in content {
        match cut.whole(file) {
            // Two names for the same bytes: only one can have the file.
            Some(number) if !moving.contains(&number) => {
                moving.push(number);
                whole.push((*file, path.clone()));
            }
            _ => rest.push((*file, path.clone())),
        }
    }
    http::remember(&format!("archive: {} content files to move into place, {} to copy", whole.len(), rest.len()));
    let size = |files: &[(&DiscFile, PathBuf)]| files.iter().map(|(file, _)| file.size).sum::<u64>();
    let (mut done, total) = (size(&rest), size(&rest) + size(&whole));
    // Copied first: shortening a file may take what another needs.
    if !rest.is_empty() {
        copy(job, &mut cut.read(), &rest, &mut |copied, _| told(copied, total))?;
    }
    // Noted first: stopping part way leaves files that are still the game's.
    note(job.root, &whole);
    told(done, total);
    for ((file, path), number) in whole.iter().zip(moving) {
        if job.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_string());
        }
        let from = cut.path(number);
        let moved = (|| {
            if let Some(folder) = path.parent() {
                fs::create_dir_all(folder)?;
            }
            if path.exists() {
                fs::remove_file(path)?;
            }
            job.spent.set(true);
            let held = OpenOptions::new().write(true).open(&from)?;
            held.set_len(file.size)?;
            held.sync_all()?;
            drop(held);
            fs::rename(&from, path)
        })();
        moved.map_err(text)?;
        done += file.size;
        told(done, total);
    }
    Ok(())
}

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
    /// The drive it is for.
    pub root: &'a Path,
    /// A folder on it to work in.
    pub scratch: &'a Path,
    /// Names what is worked with, in `scratch`.
    pub stem: &'a str,
    /// The game's name.
    pub name: &'a str,
    /// Which disc this is, of a game played from more than one.
    pub disk: Option<u8>,
    /// What that disc is for, where its number does not say: "Multiplayer".
    pub what: &'a str,
    /// The disc is sold as one that installs or adds to the game.
    pub adds: bool,
    /// Its files go in a folder.
    pub extract: bool,
    pub stop: &'a AtomicBool,
    /// Set once what was downloaded is no longer whole, some of it being in
    /// place: should the install fail after that, it is of no more use.
    pub spent: &'a Cell<bool>,
}

/// The folders a disc is unpacked to: the parts of a package, and the files its
/// partition is cut into when it is not to be one, or perhaps not.
pub fn working(scratch: &Path, stem: &str) -> [PathBuf; 2] {
    ["god", "seg"].map(|kind| scratch.join(format!("{stem}.{kind}")))
}

/// What a disc's partition is written as while it comes.
enum Image {
    Package(PackageWriter),
    Cut(Segments),
}

impl Image {
    fn length(&self) -> u64 {
        match self {
            Image::Package(writer) => writer.length(),
            Image::Cut(segments) => segments.length(),
        }
    }
}

impl Write for Image {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Image::Package(writer) => writer.write(bytes),
            Image::Cut(segments) => segments.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Image::Package(writer) => writer.flush(),
            Image::Cut(segments) => segments.flush(),
        }
    }
}

/// Takes a disc image as it is unpacked.
pub struct Incoming {
    locator: Locator<Image>,
    /// Where in the partition the last thing on the disc ends, once the lists
    /// of its files have all come. The rest only fills the disc up.
    used: Option<u64>,
    /// Its title id, which is known then too.
    title: Option<u32>,
    length: u64,
    hashing: Option<Arc<AtomicU32>>,
}

impl Incoming {
    fn with(image: Image, used: Option<u64>, found: bool) -> Incoming {
        let hashing = if let Image::Package(writer) = &image { Some(writer.hashing()) } else { None };
        let length = image.length();
        Incoming { locator: if found { Locator::resume(image) } else { Locator::new(image) }, used, title: None, length, hashing }
    }

    /// One to begin with, in place of whatever an earlier attempt left.
    pub fn new(job: &Job) -> io::Result<Incoming> {
        let [parts, segments] = working(job.scratch, job.stem);
        for folder in [&parts, &segments] {
            if folder.exists() {
                fs::remove_dir_all(folder)?;
            }
        }
        // One sold as installing is first taken to be one that only does, and
        // what it has goes to its place with no copy made of it.
        let image = if job.adds || job.extract { Image::Cut(Segments::new(&segments)?) } else { Image::Package(PackageWriter::new(&parts)?) };
        Ok(Self::with(image, None, false))
    }

    /// Carries on from what [`Sink::save`] gave.
    pub fn resume(job: &Job, state: &[u8]) -> io::Result<Incoming> {
        let [parts, segments] = working(job.scratch, job.stem);
        let (used, state) = state.split_at_checked(8).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "what was kept of the disc is damaged"))?;
        let used = u64::from_le_bytes(used.try_into().unwrap_or_default());
        let image = if job.adds || job.extract { Image::Cut(Segments::resume(&segments, state)?) } else { Image::Package(PackageWriter::resume(&parts, state)?) };
        Ok(Self::with(image, (used > 0).then_some(used), true))
    }
}

impl Sink for Incoming {
    fn take(&mut self, bytes: &[u8]) -> io::Result<()> {
        // Once it is known where the last thing on the disc ends, what only
        // fills it up is not written, whether or not it still comes.
        let room = self.needs().map_or(usize::MAX, |(had, needed)| needed.saturating_sub(had).min(usize::MAX as u64) as usize);
        self.locator.write_all(&bytes[..bytes.len().min(room)])?;
        self.length = self.locator.found().map_or(0, |image| image.length());
        Ok(())
    }

    fn save(&mut self) -> io::Result<Option<Vec<u8>>> {
        // What comes before the partition is not worth keeping.
        let Some(image) = self.locator.found() else { return Ok(None) };
        let state = match image {
            Image::Package(writer) => writer.save()?,
            Image::Cut(segments) => segments.save()?,
        };
        if self.used.is_none() {
            // The lists of files may be anywhere, and what has come may be
            // enough of the disc to have them all.
            let read = match image {
                Image::Package(writer) => Disc::read_any(&mut writer.so_far(), u64::MAX),
                Image::Cut(segments) => Disc::read_any(&mut segments.so_far().read(), u64::MAX),
            };
            if let Ok(disc) = read {
                self.used = Some(disc.used);
                self.title = Some(disc.execution.title_id).filter(|&id| disc.bootable && id != 0);
            }
        }
        let mut all = self.used.unwrap_or(0).to_le_bytes().to_vec();
        all.extend_from_slice(&state);
        Ok(Some(all))
    }

    fn needs(&self) -> Option<(u64, u64)> {
        // To the end of a block, as packages are hashed by them.
        Some((self.length, self.used?.next_multiple_of(xbox360_god::BLOCK)))
    }

    fn cut_short(&mut self) {
        if let (Some(used), Some(Image::Package(writer))) = (self.used, self.locator.found()) {
            writer.trim(used);
        }
    }

    fn title(&self) -> Option<u32> {
        self.title
    }

    fn hashing(&self) -> Option<Arc<AtomicU32>> {
        self.hashing.clone()
    }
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
        let folder = titles.join(title);
        let list = folder.join(ADDED);
        let line = parts.map(|part| part.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let held = fs::read_to_string(&list).unwrap_or_default();
        if held.lines().all(|other| !other.eq_ignore_ascii_case(&line)) {
            // It may be noted before anything else of the title is there.
            // Without the list the game still works.
            let _ = fs::create_dir_all(&folder);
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
    http::remember(&format!("archive: copying {} MB of content from the disc", total >> 20));
    let (mut since, mut noted) = (Instant::now(), 0);
    let (mut reading, mut writing) = (Duration::ZERO, Duration::ZERO);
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
                let started = Instant::now();
                volume.read_exact(&mut piece[..take]).map_err(text)?;
                reading += started.elapsed();
                let started = Instant::now();
                out.write_all(&piece[..take]).map_err(text)?;
                writing += started.elapsed();
                left -= take as u64;
                done += take as u64;
                if done >= last + step || done == total {
                    last = done;
                    told(done, total);
                }
                if since.elapsed() >= REPORT {
                    let seconds = since.elapsed().as_secs_f32();
                    http::remember(&format!("archive: copying {:.0} KB/s; in {seconds:.1} s, reading {:.1} s, writing {:.1} s", (done - noted) as f32 / seconds / 1024.0, reading.as_secs_f32(), writing.as_secs_f32()));
                    (since, noted, reading, writing) = (Instant::now(), done, Duration::ZERO, Duration::ZERO);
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

/// Installs the disc that has all come: what it has for the drive's content
/// goes there, and unless that is all it is for, it becomes a package or a
/// folder. `converting` hears of the one time it is gone through again.
pub fn install(job: &Job, incoming: Incoming, fetch_icon: bool, converting: Told, copying: Told) -> Result<Installed, String> {
    match incoming.locator.finish().map_err(text)? {
        Image::Package(writer) => to_package(job, writer.finish().map_err(text)?, fetch_icon, copying),
        Image::Cut(segments) => {
            let cut = segments.finish().map_err(text)?;
            let disc = Disc::read_any(&mut cut.read(), cut.length).map_err(text)?;
            let (content, only) = installs(job, &disc);
            if only {
                put_in_place(job, &cut, &content, copying)?;
                return Ok(Installed { path: content[0].1.clone(), run_once: false });
            }
            if job.extract {
                return to_folder(job, &cut, &disc, &content, copying);
            }
            // It proved to be a game as well, or instead.
            let [parts, _] = working(job.scratch, job.stem);
            let _ = fs::remove_dir_all(&parts);
            let package = convert(job, &cut, &parts, converting)?;
            to_package(job, package, fetch_icon, copying)
        }
    }
}

/// Makes the parts of a package from a partition already written out.
fn convert(job: &Job, cut: &Cut, parts: &Path, told: Told) -> Result<Package, String> {
    let mut writer = PackageWriter::new(parts).map_err(text)?;
    let mut volume = cut.read();
    let mut piece = vec![0; COPY];
    let mut done = 0;
    told(0, cut.length);
    while done < cut.length {
        if job.stop.load(Ordering::Relaxed) {
            return Err(STOPPED.to_string());
        }
        let take = (cut.length - done).min(COPY as u64) as usize;
        volume.read_exact(&mut piece[..take]).and_then(|()| writer.write_all(&piece[..take])).map_err(text)?;
        done += take as u64;
        told(done, cut.length);
    }
    writer.finish().map_err(text)
}

fn to_package(job: &Job, mut package: Package, fetch_icon: bool, copying: Told) -> Result<Installed, String> {
    let length = package.length();
    let disc = Disc::read_any(&mut package, length).map_err(text)?;
    let (content, only) = installs(job, &disc);
    if !content.is_empty() {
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
    job.spent.set(true);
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
    let [parts, _] = working(job.scratch, job.stem);
    for name in package.part_names() {
        fs::rename(parts.join(&name), data.join(&name)).map_err(text)?;
    }
    let mut file = File::create(&destination).map_err(text)?;
    file.write_all(&header.bytes).and_then(|()| file.sync_all()).map_err(text)?;
    Ok(Installed { path: destination, run_once })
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

/// Copies the disc's files into a folder of the drive's `Games`, once all of
/// the partition is there: they are not where their order would have them.
/// Answers with the path of the executable.
fn to_folder(job: &Job, cut: &Cut, disc: &Disc, content: &[(&DiscFile, PathBuf)], copying: Told) -> Result<Installed, String> {
    let mut reader = cut.read();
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
    fs::create_dir_all(&folder).map_err(text)?;
    fs::write(&marker, b"").map_err(text)?;

    let executable = if disc.original { "default.xbe" } else { "default.xex" };
    let starts = |path: &[String]| path.len() == 1 && path[0].eq_ignore_ascii_case(executable);
    for path in disc.folders.iter().filter(|path| kept(path)) {
        fs::create_dir_all(path.iter().fold(folder.clone(), |at, name| at.join(name))).map_err(text)?;
    }
    if !content.is_empty() {
        copy(job, &mut reader, content, copying)?;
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
        let contents = crate::parallel::tests::noise(big as u32);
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

    /// The disc of `image` as it is once all of it has come.
    fn come(job: &Job, image: &[u8]) -> Incoming {
        let mut incoming = Incoming::new(job).unwrap();
        for bytes in image.chunks(70_000) {
            incoming.take(bytes).unwrap();
        }
        incoming
    }

    fn installed(job: &Job, image: &[u8], copying: Told) -> Result<Installed, String> {
        install(job, come(job, image), false, &mut |_, _| {}, copying)
    }

    /// The pretend disc with `Content/0000000000000000/4D5307E6/00000002/PACK`
    /// on it, the file of `size` bytes.
    pub fn installing_disc(size: usize) -> (Vec<u8>, Vec<u8>) {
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
    fn a_partition_is_cut_at_its_packages_and_reads_back() {
        let folder = std::env::temp_dir().join(format!("flux-cuts-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let mut bytes: Vec<u8> = (0..40 * SECTOR as u32 + 77).map(|i| (i % 251) as u8).collect();
        for (sector, magic) in [(3, b"LIVE"), (4, b"PIRS"), (30, b"CON ")] {
            bytes[sector * SECTOR..sector * SECTOR + 4].copy_from_slice(magic);
        }
        // One that is not at the start of a sector is not one.
        bytes[9 * SECTOR + 8..9 * SECTOR + 12].copy_from_slice(b"LIVE");
        for piece in [1, 3, 2047, 2048, 5000, bytes.len()] {
            let mut segments = Segments::new(&folder).unwrap();
            segments.most = 10 * SECTOR as u64;
            for part in bytes.chunks(piece) {
                segments.write_all(part).unwrap();
            }
            let cut = segments.finish().unwrap();
            let sectors: Vec<u64> = cut.starts.iter().map(|start| start / SECTOR as u64).collect();
            assert_eq!(sectors, [0, 3, 4, 14, 24, 30, 40], "pieces of {piece}");
            let mut read = Vec::new();
            cut.read().read_to_end(&mut read).unwrap();
            assert!(read == bytes, "pieces of {piece}");
            let file = |offset: u64, size: u64| DiscFile { path: Vec::new(), offset, size };
            assert_eq!(cut.whole(&file(3 * SECTOR as u64, SECTOR as u64)), Some(1));
            assert_eq!(cut.whole(&file(3 * SECTOR as u64, SECTOR as u64 + 1)), None);
            assert_eq!(cut.whole(&file(5 * SECTOR as u64, 10)), None);
            fs::remove_dir_all(&folder).unwrap();
        }
    }

    /// Somewhere to install to, removed after.
    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Place {
            let root = std::env::temp_dir().join(format!("flux-iso-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("scratch")).unwrap();
            Place(root)
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_was_cut_is_carried_on_with() {
        let place = Place::new("segments");
        let (whole, again) = (place.0.join("whole"), place.0.join("again"));
        let mut bytes: Vec<u8> = (0..60 * SECTOR as u32 + 500).map(|i| (i % 251) as u8).collect();
        for sector in [5, 20, 21, 48] {
            bytes[sector * SECTOR..sector * SECTOR + 4].copy_from_slice(b"LIVE");
        }
        let mut segments = Segments::new(&whole).unwrap();
        segments.write_all(&bytes).unwrap();
        let whole = segments.finish().unwrap();
        for stop in [1, 5 * SECTOR, 5 * SECTOR + 2, 21 * SECTOR + 7, 40 * SECTOR, bytes.len()] {
            let mut segments = Segments::new(&again).unwrap();
            segments.write_all(&bytes[..stop]).unwrap();
            let state = segments.save().unwrap();
            let mut read = Vec::new();
            segments.so_far().read().read_to_end(&mut read).unwrap();
            assert!(read == bytes[..read.len()] && stop - read.len() < 4 + SECTOR);
            // Gone on past what was saved, and then lost.
            segments.write_all(&vec![1; 30_000]).unwrap();
            drop(segments);
            let mut segments = Segments::resume(&again, &state).unwrap();
            segments.write_all(&bytes[stop..]).unwrap();
            let cut = segments.finish().unwrap();
            assert_eq!(cut.starts, whole.starts, "stopped at {stop}");
            let mut read = Vec::new();
            cut.read().read_to_end(&mut read).unwrap();
            assert!(read == bytes, "stopped at {stop}");
            fs::remove_dir_all(&again).unwrap();
        }
    }

    #[test]
    fn packages_on_an_install_disc_are_moved_into_place() {
        let place = Place::new("moved");
        let (root, scratch) = (&place.0, place.0.join("scratch"));
        let (mut partition, mut pack) = installing_disc(3_000_000);
        let at = partition.windows(64).position(|bytes| bytes == &pack[..64]).unwrap();
        partition[at..at + 4].copy_from_slice(b"PIRS");
        pack[..4].copy_from_slice(b"PIRS");
        let (stop, spent) = (AtomicBool::new(false), Cell::new(false));
        let job = Job { root, scratch: &scratch, stem: "a", name: "A Game", disk: None, what: "", adds: true, extract: false, stop: &stop, spent: &spent };
        let mut copied = (0, 0);
        let done = installed(&job, &partition, &mut |done, total| copied = (done, total)).unwrap();
        let path = root.join("Content/0000000000000000/4D5307E6/00000002/PACK");
        assert_eq!(done, Installed { path: path.clone(), run_once: false });
        // Its own length, though the file it was cut into ran on to the end.
        assert!(fs::read(&path).unwrap() == pack);
        assert_eq!(copied, (3_000_000, 3_000_000));
        assert!(spent.get());
        assert_eq!(fs::read_to_string(root.join("Content/0000000000000000/4D5307E6").join(ADDED)).unwrap(), "00000002/PACK\n");

        // Something in the way: what came is still whole, to try again with.
        spent.set(false);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let mut incoming = come(&job, &partition);
        let state = incoming.save().unwrap().unwrap();
        assert!(install(&job, incoming, false, &mut |_, _| {}, &mut |_, _| {}).is_err());
        assert!(!spent.get());
        fs::remove_dir(&path).unwrap();
        install(&job, Incoming::resume(&job, &state).unwrap(), false, &mut |_, _| {}, &mut |_, _| {}).unwrap();
        assert!(fs::read(&path).unwrap() == pack);
    }

    #[test]
    fn a_disc_that_only_installs_leaves_no_game() {
        let place = Place::new("install");
        let (root, scratch) = (&place.0, place.0.join("scratch"));
        let (partition, pack) = installing_disc(70_000);
        let (stop, spent) = (AtomicBool::new(false), Cell::new(false));
        let path = root.join("Content/0000000000000000/4D5307E6/00000002/PACK");
        // Whether or not it is sold as one that does.
        for (adds, extract) in [(true, false), (true, true), (false, false), (false, true)] {
            let job = Job { root, scratch: &scratch, stem: "a", name: "A Game", disk: None, what: "", adds, extract, stop: &stop, spent: &spent };
            let _ = fs::remove_dir_all(root.join("Content"));
            let mut copied = (0, 0);
            let done = installed(&job, &partition, &mut |done, total| copied = (done, total)).unwrap();
            assert_eq!(done, Installed { path: path.clone(), run_once: false });
            assert!(fs::read(&path).unwrap() == pack);
            assert_eq!(copied, (70_000, 70_000));
            assert!(!root.join("Content/0000000000000000/4D5307E6/00007000").exists());
            assert!(!root.join("Games").exists());
        }

        // Stopped while copying, no part of a package is left.
        let job = Job { root, scratch: &scratch, stem: "a", name: "A Game", disk: None, what: "", adds: true, extract: false, stop: &stop, spent: &spent };
        let _ = fs::remove_dir_all(root.join("Content"));
        assert_eq!(installed(&job, &partition, &mut |_, _| stop.store(true, Ordering::Relaxed)).unwrap_err(), STOPPED);
        assert!(!path.exists());

        // One sold as installing that holds nothing to copy is a game to run,
        // converted as any other.
        stop.store(false, Ordering::Relaxed);
        let (game, _) = disc(1000);
        let run = installed(&job, &game, &mut |_, _| {}).unwrap();
        assert!(run.run_once);
        let part = fs::read(run.path.with_file_name("1234ABCD.data").join("Data0000")).unwrap();
        // Just as if it had been made one from the start.
        fs::remove_dir_all(root.join("Content")).unwrap();
        let run = installed(&Job { adds: false, ..job }, &game, &mut |_, _| {}).unwrap();
        assert!(fs::read(run.path.with_file_name("1234ABCD.data").join("Data0000")).unwrap() == part);
    }

    #[test]
    fn discs_of_one_game_sit_side_by_side() {
        let place = Place::new("disks");
        let (root, scratch) = (&place.0, place.0.join("scratch"));
        let (partition, _) = disc(1000);
        let (stop, spent) = (AtomicBool::new(false), Cell::new(false));
        let mut headers = Vec::new();
        for disk in [1, 2] {
            let job = |extract| Job { root, scratch: &scratch, stem: "a", name: "Long Game", disk: Some(disk), what: "", adds: false, extract, stop: &stop, spent: &spent };
            let folder = installed(&job(true), &partition, &mut |_, _| {}).unwrap().path;
            assert_eq!(folder, root.join(format!("Games/Long Game/disk{disk}/default.xex")));
            // The same pretend disc each time: the second does not replace the
            // first, since its number is not its header's.
            let mut image = partition.clone();
            image[0x23 * 0x800 + 0x52] = disk;
            headers.push(installed(&job(false), &image, &mut |_, _| {}).unwrap().path);
        }
        assert_ne!(headers[0], headers[1]);
        let title = crate::formats::package_header(&fs::read(&headers[1]).unwrap()).unwrap().title;
        assert_eq!(title, "Long Game (Disc 2)");
    }

    #[test]
    fn installs_a_disc_either_way() {
        let place = Place::new("either");
        let (root, scratch) = (&place.0, place.0.join("scratch"));
        let (partition, contents) = disc(3_000_000);
        // As a disc of the second layout has it, after a little video.
        let mut image = vec![7; 0x0208_0000];
        image.extend_from_slice(&partition);
        let (stop, spent) = (AtomicBool::new(false), Cell::new(false));
        let job = |extract| Job { root, scratch: &scratch, stem: "a", name: "A Game: Again", disk: None, what: "", adds: false, extract, stop: &stop, spent: &spent };

        let header = installed(&job(false), &image, &mut |_, _| {}).unwrap().path;
        assert_eq!(header, root.join("Content/0000000000000000/4D5307E6/00007000/1234ABCD"));
        let read = crate::formats::package_header(&fs::read(&header).unwrap()).unwrap();
        assert_eq!((read.title_id, read.title.as_str()), (0x4D53_07E6, "A Game: Again"));
        assert!(header.with_file_name("1234ABCD.data").join("Data0000").is_file());

        let folder = root.join("Games/A Game_ Again");
        let mut copied = (0, 0);
        let executable = installed(&job(true), &image, &mut |done, total| copied = (done, total)).unwrap().path;
        assert_eq!(executable, folder.join("default.xex"));
        assert!(fs::read(folder.join("data/big.bin")).unwrap() == contents);
        assert_eq!(copied.0, contents.len() as u64 + 0x80);
        assert!(!folder.join(UNFINISHED).exists());

        // A folder that is someone's already is left alone, and what came kept.
        spent.set(false);
        assert!(installed(&job(true), &image, &mut |_, _| {}).unwrap_err().starts_with("There is already a folder"));
        assert!(!spent.get());
        // Stopped part way through copying, the folder begun goes too.
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(installed(&job(true), &image, &mut |_, _| stop.store(true, Ordering::Relaxed)).unwrap_err(), STOPPED);
        assert!(!folder.exists());
    }
}
