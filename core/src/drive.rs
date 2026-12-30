//! Writing what has been downloaded, and saving what is made from it. The
//! drive may be a USB stick that takes seconds over a file, so one thread
//! writes, one file at a time, and a file on its way is read from memory
//! meanwhile. Nothing shown on screen waits for the drive.
//!
//! A file just fetched to be looked at ([`keep`]) stays in memory after it is
//! written too: reading it back while others are written can take seconds.

use std::collections::{BTreeMap, VecDeque};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

/// Bytes that may wait to be written. Past it, downloading waits for the
/// drive, and what can be made again is left unsaved.
const ROOM: usize = 24 << 20;
/// Bytes of files kept by [`keep`] that stay in memory, the newest.
const KEPT: usize = 12 << 20;
/// Lines about how long writing took that are passed on, at most.
const NOTES: usize = 100;

type Job = Box<dyn FnOnce() + Send>;

struct State {
    /// Files not written yet: what each will hold, and how many writes of it
    /// are still to come.
    files: BTreeMap<PathBuf, (Arc<Vec<u8>>, u32)>,
    /// The files [`keep`] holds on to, oldest first, and their bytes.
    kept: VecDeque<(PathBuf, Arc<Vec<u8>>)>,
    held: usize,
    /// Bytes waiting.
    bytes: usize,
    notes: Vec<String>,
    /// How many there have been.
    noted: usize,
}

static STATE: Mutex<State> = Mutex::new(State { files: BTreeMap::new(), kept: VecDeque::new(), held: 0, bytes: 0, notes: Vec::new(), noted: 0 });
static WRITTEN: Condvar = Condvar::new();
static WRITER: OnceLock<Option<Sender<Job>>> = OnceLock::new();

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts the writing thread, which runs `worker` first. Without one, as in
/// most tests, writing is done there and then.
pub fn start(worker: fn()) {
    WRITER.get_or_init(|| {
        let (jobs, queued) = mpsc::channel::<Job>();
        let thread = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
            worker();
            for job in queued {
                job();
            }
        });
        thread.ok().map(|_| jobs)
    });
}

/// Does `job` after all that was asked before it.
pub fn later(job: impl FnOnce() + Send + 'static) {
    match WRITER.get().and_then(Option::as_ref) {
        Some(jobs) => {
            if let Err(mpsc::SendError(job)) = jobs.send(Box::new(job)) {
                job();
            }
        }
        None => job(),
    }
}

/// Writes `bytes` to `path` with `write`, later. Until then [`read`] gives
/// them for that path. Waits when too much is waiting already, so it is not for
/// the drawing thread.
pub fn file(path: PathBuf, bytes: Vec<u8>, write: impl FnOnce(&[u8]) -> io::Result<()> + Send + 'static) {
    queue(path, Arc::new(bytes), true, write);
}

/// Writes a file that does not change once made, whole, later, and holds on to
/// its bytes for [`kept`] until many newer ones have come. Waits as [`file`]
/// does. Only a failure to write it is noted: there are hundreds.
pub fn keep(path: PathBuf, bytes: Vec<u8>) {
    let bytes = Arc::new(bytes);
    {
        let mut state = state();
        state.held += bytes.len();
        state.kept.push_back((path.clone(), bytes.clone()));
        while state.held > KEPT {
            let Some((_, gone)) = state.kept.pop_front() else { break };
            state.held -= gone.len();
        }
    }
    let to = path.clone();
    queue(path, bytes, false, move |bytes| replace(&to, &to.with_extension("prt"), bytes));
}

/// The bytes of a file [`keep`] still holds, written yet or not.
pub fn kept(path: &Path) -> Option<Arc<Vec<u8>>> {
    state().kept.iter().rev().find(|(held, _)| held == path).map(|(_, bytes)| bytes.clone())
}

fn queue(path: PathBuf, bytes: Arc<Vec<u8>>, tell: bool, write: impl FnOnce(&[u8]) -> io::Result<()> + Send + 'static) {
    let length = bytes.len();
    {
        let mut state = state();
        while state.bytes > ROOM {
            state = WRITTEN.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state.bytes += length;
        let entry = state.files.entry(path.clone()).or_insert_with(|| (bytes.clone(), 0));
        (entry.0, entry.1) = (bytes.clone(), entry.1 + 1);
    }
    later(move || {
        let started = Instant::now();
        let written = write(&bytes);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match written {
            Ok(()) if tell => note(format!("written: {name}, {} KB in {} ms", length / 1024, started.elapsed().as_millis())),
            Ok(()) => {}
            Err(error) => note(format!("{name} could not be written: {error}")),
        }
        let mut state = state();
        state.bytes -= length;
        if let Some(entry) = state.files.get_mut(&path) {
            entry.1 -= 1;
            if entry.1 == 0 {
                state.files.remove(&path);
            }
        }
        drop(state);
        WRITTEN.notify_all();
    });
}

/// Does `job`, which writes some `length` bytes that can be made again, later
/// and only if there is room for it to wait.
pub fn spare(length: usize, job: impl FnOnce() + Send + 'static) {
    {
        let mut state = state();
        if state.bytes > ROOM {
            return;
        }
        state.bytes += length;
    }
    later(move || {
        job();
        state().bytes -= length;
        WRITTEN.notify_all();
    });
}

/// What is on its way to `path`.
pub fn waiting(path: &Path) -> Option<Arc<Vec<u8>>> {
    state().files.get(path).map(|entry| entry.0.clone())
}

/// The files on their way into `folder`.
pub fn waiting_in(folder: &Path) -> Vec<PathBuf> {
    state().files.keys().filter(|path| path.parent() == Some(folder)).cloned().collect()
}

/// Files still to be written.
pub fn backlog() -> usize {
    state().files.len()
}

/// Whether there is, or soon will be, a file at `path`.
pub fn exists(path: &Path) -> bool {
    waiting(path).is_some() || path.exists()
}

/// The file at `path`, as it is or as it is about to be.
pub fn read(path: &Path) -> io::Result<Arc<Vec<u8>>> {
    match waiting(path) {
        Some(bytes) => Ok(bytes),
        None => fs::read(path).map(Arc::new),
    }
}

/// Writes a file whole or not at all: a game may be started while this runs.
pub fn replace(path: &Path, part: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(part, bytes)?;
    fs::rename(part, path)
}

/// Waits for all that has been asked for to be done. For tests and tools.
pub fn settle() {
    let (done, wait) = mpsc::channel();
    later(move || {
        let _ = done.send(());
    });
    let _ = wait.recv();
}

pub fn note(line: String) {
    let mut state = state();
    if state.noted < NOTES {
        state.noted += 1;
        state.notes.push(line);
    }
}

/// The lines there are to log.
pub fn take_notes() -> Vec<String> {
    std::mem::take(&mut state().notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_file_stays_in_memory_once_written() {
        let dir = std::env::temp_dir().join(format!("flux-kept-{}", std::process::id()));
        let path = dir.join("a.jpg");
        keep(path.clone(), b"front".to_vec());
        assert_eq!(kept(&path).unwrap().as_slice(), b"front");
        settle();
        assert_eq!(fs::read(&path).unwrap(), b"front");
        assert_eq!(kept(&path).unwrap().as_slice(), b"front");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_is_read_from_memory_until_it_is_written() {
        // The thread is shared with other tests, so it is held up with a job.
        start(|| {});
        let (go, wait) = mpsc::channel::<()>();
        later(move || {
            let _ = wait.recv();
        });
        let dir = std::env::temp_dir().join(format!("flux-drive-{}", std::process::id()));
        let path = dir.join("a.jpg");
        let (done, written) = mpsc::channel();
        for bytes in [b"front".to_vec(), b"whole wrap".to_vec()] {
            let (to, part, done) = (path.clone(), dir.join("a.part"), done.clone());
            file(path.clone(), bytes, move |bytes| {
                let result = replace(&to, &part, bytes);
                done.send(()).unwrap();
                result
            });
        }
        assert!(exists(&path) && !path.exists());
        assert_eq!(read(&path).unwrap().as_slice(), b"whole wrap");
        assert_eq!(waiting_in(&dir), [path.clone()]);
        go.send(()).unwrap();
        written.recv().unwrap();
        written.recv().unwrap();
        // The last is let go of once it has been written.
        while waiting(&path).is_some() {
            std::thread::yield_now();
        }
        assert_eq!(fs::read(&path).unwrap(), b"whole wrap");
        let _ = fs::remove_dir_all(dir);
    }
}
