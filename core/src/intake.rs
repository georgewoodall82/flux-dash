//! Unpacking a zip as it downloads, straight to where what is in it goes. The
//! zip itself is never on the drive: each byte is written once, and what the
//! drive does is all of use.
//!
//! Three kinds of thread share the work, each waiting on the one before: the
//! connections (`parallel`), the caller's, which unpacks what they bring, and
//! one that hashes and writes what comes out. The buffers between them are used
//! again and again, so memory stays as it is however long it goes on.
//!
//! So that a download can be carried on without the zip, a [`Journal`] keeps
//! where the unpacking had got to, every so often, once all before that is on
//! the drive.

use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::time::{Duration, Instant};

use xbox360_zip::{Entry, Event, Mark, Stream};

use crate::archive::{Progress, STOPPED};
use crate::http::{self, Credentials};
use crate::parallel::{self, Failure};

/// What is passed at a time to the thread that writes.
const PASSED: usize = 512 << 10;
/// Such pieces that may be on their way.
const AHEAD: usize = 8;
/// How often the screen is told how much has come. By time, not by the share
/// of the file: a share of a big game takes long enough for the speed shown to
/// fall between one and the next.
const TELL: Duration = Duration::from_millis(400);
/// How often `boot.log` is told how unpacking is going.
const REPORT: Duration = Duration::from_secs(10);

/// Takes what comes out of a zip, on a thread of its own.
pub trait Sink: Send + 'static {
    /// A file begins: this one of those asked for.
    fn start(&mut self, _file: usize) -> io::Result<()> {
        Ok(())
    }

    fn take(&mut self, bytes: &[u8]) -> io::Result<()>;

    /// The file is whole, and what the zip lists.
    fn end(&mut self) -> io::Result<()> {
        Ok(())
    }

    /// Sees that all taken so far is on the drive or in what this gives, from
    /// which it can be carried on. None if it cannot be yet.
    fn save(&mut self) -> io::Result<Option<Vec<u8>>>;

    /// How many bytes it has, and how many it needs, once that is known.
    fn needs(&self) -> Option<(u64, u64)> {
        None
    }

    /// It has what it needs, and what is left of the file will not come.
    fn cut_short(&mut self) {}

    /// The title id of what it takes, once that has come.
    fn title(&self) -> Option<u32> {
        None
    }

    /// What it counts the microseconds it spends hashing in, if it does.
    fn hashing(&self) -> Option<Arc<AtomicU32>> {
        None
    }
}

/// How far a download had got, kept on its drive. There are two files, written
/// in turn, so that one is whole whenever the power goes.
pub struct Journal {
    paths: [PathBuf; 2],
    /// Says which download it is of, and how it was being installed.
    of: u32,
    turn: u64,
}

/// What a journal says.
pub struct Kept {
    /// Where the unpacking was. None once it was done.
    pub mark: Option<Mark>,
    /// What the sink gave.
    pub state: Vec<u8>,
}

const MAGIC: &[u8; 8] = b"FluxLog1";

/// A checksum, to tell a journal that was not all written.
fn sum(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5, |hash, &byte| (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193))
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

impl Journal {
    /// The journal called `stem` in `folder`. One that is not `of` the same is
    /// not read.
    pub fn new(folder: &Path, stem: &str, of: u32) -> Journal {
        Journal { paths: [0, 1].map(|turn| folder.join(format!("{stem}.log{turn}"))), of, turn: 0 }
    }

    fn parse(&self, bytes: &[u8]) -> Option<(u64, Kept)> {
        let (body, end) = bytes.split_at_checked(bytes.len().checked_sub(4)?)?;
        if !body.starts_with(MAGIC) || number(end, 0)? != sum(body) || number(body, 8)? != self.of {
            return None;
        }
        let turn = u64::from(number(body, 12)?) | u64::from(number(body, 16)?) << 32;
        let (mark, state) = body.get(24..)?.split_at_checked(number(body, 20)? as usize)?;
        let mark = if mark.is_empty() { None } else { Some(Mark::from_bytes(mark)?) };
        Some((turn, Kept { mark, state: state.to_vec() }))
    }

    /// The last thing written that is whole.
    pub fn read(&mut self) -> Option<Kept> {
        let found = self.paths.iter().filter_map(|path| self.parse(&fs::read(path).ok()?));
        let (turn, kept) = found.max_by_key(|(turn, _)| *turn)?;
        self.turn = turn + 1;
        Some(kept)
    }

    pub fn write(&mut self, mark: Option<&Mark>, state: &[u8]) -> io::Result<()> {
        let mark = mark.map(Mark::to_bytes).unwrap_or_default();
        let mut bytes = Vec::with_capacity(mark.len() + state.len() + 32);
        bytes.extend_from_slice(MAGIC);
        bytes.extend_from_slice(&self.of.to_le_bytes());
        bytes.extend_from_slice(&self.turn.to_le_bytes());
        bytes.extend_from_slice(&(mark.len() as u32).to_le_bytes());
        bytes.extend_from_slice(&mark);
        bytes.extend_from_slice(state);
        bytes.extend_from_slice(&sum(&bytes).to_le_bytes());
        let mut file = File::create(&self.paths[(self.turn % 2) as usize])?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        self.turn += 1;
        Ok(())
    }

    /// The bytes it takes, some of what came being kept only in it.
    pub fn length(&self) -> u64 {
        self.paths.iter().filter_map(|path| fs::metadata(path).ok()).map(|found| found.len()).sum()
    }

    pub fn remove(&self) {
        for path in &self.paths {
            let _ = fs::remove_file(path);
        }
    }
}

/// How a zip is gone through.
#[derive(Clone, Copy)]
pub struct Way {
    pub plan: parallel::Plan,
    /// How much of it goes by between one entry in the journal and the next.
    pub kept: u64,
    /// The least of it worth leaving out when nothing in it is wanted any
    /// more: for less, it is had to its end, which lets its checksum be
    /// checked.
    pub worth: u64,
}

/// What is to be had, and how.
pub struct Intake<'a> {
    /// Where the zip is, at each server that has it.
    pub urls: &'a [String],
    pub credentials: &'a Credentials,
    /// The bytes of the zip, and where in it the files wanted have ended.
    pub total: u64,
    pub until: u64,
    /// The files wanted, in the order they lie in it.
    pub entries: Vec<Entry>,
    pub way: Way,
    /// Where the connections' threads go, and the one that writes.
    pub connections: &'a [fn()],
    pub writer: Option<fn()>,
    /// It is unpacked and not converted, as the screen says it.
    pub unpacking: bool,
    pub stop: &'a AtomicBool,
}

/// What an answer that is not the file means.
fn refusal(status: u16) -> String {
    match status {
        401 | 403 => "The archive turned the sign-in down: sign in again".to_string(),
        404 => "The archive does not have that file".to_string(),
        429 | 503 => "The archive is busy: try again in a minute".to_string(),
        status => format!("The archive said {status}"),
    }
}

/// Says in plain words why something from the network was not had.
pub fn network(error: &io::Error) -> String {
    match error.get_ref().and_then(|inner| inner.downcast_ref::<http::Refused>()) {
        Some(http::Refused(status)) => refusal(*status),
        None if error.kind() == io::ErrorKind::InvalidData && !error.to_string().contains("ertificate") => format!("The zip is damaged: {error}"),
        None => crate::archive::explain(error),
    }
}

/// Says in plain words why something was not written.
pub fn text(error: io::Error) -> String {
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
/// holds things back.
#[derive(Default)]
struct Spent {
    /// The unpacking thread, waiting for the one that writes.
    waiting: AtomicU32,
    /// The writing thread: at work, of that on the journal, and idle.
    writing: AtomicU32,
    keeping: AtomicU32,
    idle: AtomicU32,
}

fn count(to: &AtomicU32, since: Instant) {
    to.fetch_add(since.elapsed().as_micros() as u32, Ordering::Relaxed);
}

/// Takes what `from` has counted, in seconds.
fn taken(from: &AtomicU32) -> f32 {
    from.swap(0, Ordering::Relaxed) as f32 / 1e6
}

/// What passes to the thread that writes.
enum Passed {
    Start(usize),
    Bytes(Vec<u8>),
    End,
    Mark(Mark),
}

/// What that thread says of how far it is.
#[derive(Default)]
struct Told {
    had: AtomicU64,
    /// What the sink needs in all, or 0 while that is not known.
    needed: AtomicU64,
    /// The title id, or 0 while that is not.
    title: AtomicU32,
}

impl Told {
    fn take(&self, sink: &impl Sink) {
        if let Some(id) = sink.title() {
            self.title.store(id, Ordering::Relaxed);
        }
        if let Some((had, needed)) = sink.needs() {
            self.had.store(had, Ordering::Relaxed);
            self.needed.store(needed, Ordering::Relaxed);
        }
    }

    fn enough(&self) -> bool {
        let needed = self.needed.load(Ordering::Relaxed);
        needed > 0 && self.had.load(Ordering::Relaxed) >= needed
    }
}

/// Gathers what is unpacked into pieces for the thread that writes.
struct Relay {
    send: SyncSender<Passed>,
    spare: Receiver<Vec<u8>>,
    held: Vec<u8>,
    spent: Arc<Spent>,
}

impl Relay {
    fn pass(&mut self, what: Passed) -> io::Result<()> {
        let started = Instant::now();
        let sent = self.send.send(what);
        count(&self.spent.waiting, started);
        sent.map_err(|_| io::Error::other("writing stopped"))
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.held.is_empty() {
            return Ok(());
        }
        let next = self.spare.try_recv().unwrap_or_else(|_| Vec::with_capacity(PASSED));
        let held = std::mem::replace(&mut self.held, next);
        self.pass(Passed::Bytes(held))
    }

    fn take(&mut self, event: Event) -> io::Result<()> {
        let what = match event {
            Event::Data(mut bytes) => {
                while !bytes.is_empty() {
                    let (now, later) = bytes.split_at(bytes.len().min(PASSED - self.held.len()));
                    self.held.extend_from_slice(now);
                    bytes = later;
                    if self.held.len() == PASSED {
                        self.flush()?;
                    }
                }
                return Ok(());
            }
            Event::Start(file) => Passed::Start(file),
            Event::End => Passed::End,
            Event::Mark(mark) => Passed::Mark(mark),
        };
        self.flush()?;
        self.pass(what)
    }
}

/// What the writing thread does until nothing more is passed to it.
fn write_all<S: Sink>(mut sink: S, mut journal: Journal, passed: &Receiver<Passed>, used: &Sender<Vec<u8>>, spent: &Spent, told: &Told) -> io::Result<(S, Journal)> {
    loop {
        let asked = Instant::now();
        let Ok(what) = passed.recv() else { return Ok((sink, journal)) };
        count(&spent.idle, asked);
        let started = Instant::now();
        match what {
            Passed::Start(file) => sink.start(file)?,
            Passed::Bytes(mut bytes) => {
                sink.take(&bytes)?;
                bytes.clear();
                let _ = used.send(bytes);
                told.take(&sink);
            }
            Passed::End => sink.end()?,
            Passed::Mark(mark) => {
                if let Some(state) = sink.save()? {
                    journal.write(Some(&mark), &state)?;
                }
                told.take(&sink);
                count(&spent.keeping, started);
                continue;
            }
        }
        count(&spent.writing, started);
    }
}

/// Fetches and unpacks what `intake` says into `sink`, from `mark` if there is
/// one, and gives the sink back once it has all it needs. The journal then says
/// so, and is the caller's to remove.
pub fn run<S: Sink>(intake: Intake, sink: S, mark: Option<Mark>, journal: Journal, send: &Sender<Progress>) -> Result<(S, Journal), String> {
    let Intake { urls, credentials, total, until, entries, way, connections, writer, unpacking, stop } = intake;
    let from = mark.as_ref().map_or_else(|| entries.first().map_or(0, |entry| entry.offset), |mark| mark.at);
    let mut stream = match &mark {
        Some(mark) => Stream::resume(entries, mark).map_err(text)?,
        None => Stream::new(entries),
    };

    let (spent, told, hashing) = (Arc::new(Spent::default()), Arc::new(Told::default()), sink.hashing());
    told.take(&sink);
    let (pass, passed) = mpsc::sync_channel(AHEAD);
    let (used, spare) = mpsc::channel();
    let writing = {
        let (spent, told) = (spent.clone(), told.clone());
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                if let Some(place) = writer {
                    place();
                }
                write_all(sink, journal, &passed, &used, &spent, &told)
            })
            .map_err(|_| "A thread could not be started")?
    };
    let mut relay = Relay { send: pass, spare, held: Vec::with_capacity(PASSED), spent: spent.clone() };

    // The zip's bytes used, and those that had been at the last mark.
    let (mut at, mut marked) = (from, from);
    let mut left_out = false;
    let (mut since, mut noted, mut working) = (Instant::now(), from, Duration::ZERO);
    let used = AtomicU64::new(from);
    // What will have come when it ends: all of the zip, or as much as is
    // reckoned to hold what is needed, once that is known.
    let whole = AtomicU64::new(total);
    let fetched = parallel::fetch(
        urls,
        credentials,
        from,
        until,
        way.plan,
        connections,
        stop,
        &mut |chunk| {
            if told.enough() && until - at > way.worth {
                left_out = true;
                return Ok(ControlFlow::Break(()));
            }
            if at - marked >= way.kept {
                stream.mark();
                marked = at;
                let (had, needed) = (told.had.load(Ordering::Relaxed), told.needed.load(Ordering::Relaxed));
                if needed > had && had > 0 {
                    // As much again for what is left as for what there is.
                    let reckoned = at + ((needed - had) as f64 * (at as f64 / had as f64)) as u64;
                    whole.store(if reckoned + way.worth < until { reckoned } else { total }, Ordering::Relaxed);
                }
            }
            let started = Instant::now();
            stream.feed(chunk, &mut |event| relay.take(event))?;
            working += started.elapsed();
            at += chunk.len() as u64;
            used.store(at, Ordering::Relaxed);
            if since.elapsed() >= REPORT {
                let seconds = since.elapsed().as_secs_f32();
                let (waiting, hashed) = (taken(&spent.waiting), hashing.as_deref().map_or(0.0, taken));
                http::remember(&format!(
                    "archive: unpacking {:.0} KB/s of the zip; in {seconds:.1} s, unzipping {:.1} s, waiting for the writer {waiting:.1} s; writer: hashing {hashed:.1} s, writing {:.1} s, keeping its place {:.1} s, idle {:.1} s",
                    (at - noted) as f32 / seconds / 1024.0,
                    (working.as_secs_f32() - waiting).max(0.0),
                    (taken(&spent.writing) - hashed).max(0.0),
                    taken(&spent.keeping),
                    taken(&spent.idle),
                ));
                (since, noted, working) = (Instant::now(), at, Duration::ZERO);
            }
            // What comes after the last file is of no interest.
            Ok(if stream.finished() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) })
        },
        &mut {
            let (mut last, mut when) = (None, Instant::now());
            let (used, whole, told, mut titled) = (&used, &whole, &told, false);
            move |have| {
                let title = told.title.load(Ordering::Relaxed);
                if title != 0 && !std::mem::replace(&mut titled, true) {
                    let _ = send.send(Progress::Title(title));
                }
                // It can go back, when part of a chunk has to be fetched again.
                if last.is_some() && (last == Some(have) || when.elapsed() < TELL) {
                    return true;
                }
                (last, when) = (Some(have), Instant::now());
                let total = whole.load(Ordering::Relaxed);
                let _ = send.send(Progress::Downloading { done: have.min(total), total });
                send.send(Progress::Alongside { unpacking, done: used.load(Ordering::Relaxed).min(total), total }).is_ok()
            }
        },
    );
    let fetched = fetched.and_then(|()| relay.flush().map_err(Failure::Write));
    // Ends the writer, whose own trouble says more than that it was gone.
    drop(relay);
    let written = writing.join().map_err(|_| "Writing the game failed")?;
    let (mut sink, mut journal) = written.map_err(text)?;
    match fetched {
        Ok(()) => {}
        Err(Failure::Stopped) => return Err(STOPPED.to_string()),
        Err(Failure::Refused(status)) => return Err(refusal(status)),
        Err(Failure::Unranged) => return Err("The archive would not send the file in parts".to_string()),
        Err(Failure::Network(error)) => return Err(network(&error)),
        Err(Failure::Write(error)) => return Err(text(error)),
    }
    if left_out {
        sink.cut_short();
        http::remember(&format!("archive: all that is on the disc has come: the {} MB left of the zip only fill it up", (until - at) >> 20));
    } else if !stream.finished() {
        return Err("The zip is damaged: it is cut short".to_string());
    }
    if let Some(state) = sink.save().map_err(text)? {
        journal.write(None, &state).map_err(text)?;
    }
    let _ = send.send(Progress::Downloading { done: total, total });
    let _ = send.send(Progress::Alongside { unpacking, done: total, total });
    Ok((sink, journal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_journal_gives_the_last_that_was_written_whole() {
        let folder = std::env::temp_dir().join(format!("flux-journal-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let mut journal = Journal::new(&folder, "a", 7);
        assert!(journal.read().is_none());
        for number in 0..5u8 {
            journal.write(None, &[number; 100]).unwrap();
            assert_eq!(Journal::new(&folder, "a", 7).read().unwrap().state, [number; 100]);
        }
        // The power went in the middle of the last: the one before still is.
        let last = folder.join("a.log0");
        let bytes = fs::read(&last).unwrap();
        fs::write(&last, &bytes[..50]).unwrap();
        let mut again = Journal::new(&folder, "a", 7);
        assert_eq!(again.read().unwrap().state, [3; 100]);
        // What comes next replaces the damaged one.
        again.write(None, b"next").unwrap();
        assert_eq!(again.read().unwrap().state, b"next");
        assert!(Journal::new(&folder, "a", 8).read().is_none());
        again.remove();
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        let _ = fs::remove_dir_all(&folder);
    }
}
