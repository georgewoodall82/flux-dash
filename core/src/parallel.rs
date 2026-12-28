//! Fetching one file over several connections at once, as download managers
//! do: a server, or the distance to it, holds each connection to a speed, and
//! several together go that much faster.
//!
//! The file is cut into chunks. Each connection fetches the next one wanted
//! into memory, and the caller's thread writes them out in order, so what is on
//! the drive is always the start of the file and a download that was cut off
//! carries on from its length.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::http::{self, Credentials, Part, Ranges};

/// Failures in a row after which a connection is given up.
const TRIES: u32 = 3;
/// The most connections on one part that is overdue.
const FETCHERS: u32 = 4;
const STACK: usize = 1 << 20;
/// How often the log is told how it is going.
const REPORT: Duration = Duration::from_secs(10);

/// How a file is to be cut up.
#[derive(Clone, Copy)]
pub struct Plan {
    /// Connections open at once.
    pub connections: usize,
    /// Bytes a connection asks for at a time.
    pub chunk: u64,
    /// Chunks that may be in memory or on their way, which bounds the memory
    /// used and what is lost by stopping.
    pub window: u64,
    /// The least a chunk is given before another connection asks for it
    /// too.
    pub patience: Duration,
}

/// Why a file was not fetched.
#[derive(Debug)]
pub enum Failure {
    Stopped,
    /// The server does not give parts of the file: fetch it in one.
    Unranged,
    /// The server answered with this status.
    Refused(u16),
    Network(io::Error),
    Write(io::Error),
}

struct State {
    /// Where the next chunk nobody has asked for starts.
    next: u64,
    /// How much has been written.
    written: u64,
    /// Chunks that a connection failed to fetch.
    again: VecDeque<u64>,
    /// Chunks waiting for those before them.
    ready: BTreeMap<u64, Vec<u8>>,
    /// Chunks being fetched: since when, and by how many connections.
    out: BTreeMap<u64, (Instant, u32)>,
    /// How long a chunk has been taking of late.
    typical: Duration,
    /// Times another connection was put on a chunk.
    doubled: u32,
    /// Connections still at it.
    alive: usize,
    /// Why the last one to fail did.
    last: Option<Failure>,
    /// Why all of them must give up.
    fatal: Option<Failure>,
}

struct Shared {
    url: String,
    credentials: Credentials,
    total: u64,
    plan: Plan,
    state: Mutex<State>,
    changed: Condvar,
    /// Bytes fetched or on their way in.
    received: AtomicU64,
    over: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0
    }

    /// Whether the chunk at `at` has been had.
    fn has(state: &State, at: u64) -> bool {
        at < state.written || state.ready.contains_key(&at)
    }

    /// The next chunk a connection is to fetch, waiting for there to be one,
    /// and whether two others have already been too slow with it.
    fn take(&self) -> Option<(u64, bool)> {
        let mut state = self.lock();
        loop {
            if self.over.load(Ordering::Relaxed) || state.fatal.is_some() {
                return None;
            }
            // A chunk that is overdue goes first, on a connection that has
            // just shown itself good. Left until all else waits on it, it
            // would stop everything.
            let slow = self.plan.patience.max(state.typical * 2);
            if let Some((&at, (_, fetchers))) = state.out.iter_mut().find(|(_, (since, fetchers))| *fetchers < FETCHERS && since.elapsed() > slow * *fetchers) {
                *fetchers += 1;
                let third = *fetchers > 2;
                state.doubled += 1;
                return Some((at, third));
            }
            while let Some(at) = state.again.pop_front() {
                if !Self::has(&state, at) {
                    state.out.insert(at, (Instant::now(), 1));
                    return Some((at, false));
                }
            }
            if state.next < self.total && state.next < state.written + self.plan.window * self.plan.chunk {
                let at = state.next;
                state.next += self.plan.chunk;
                state.out.insert(at, (Instant::now(), 1));
                return Some((at, false));
            }
            state = self.wait(state);
        }
    }

    /// One connection: fetches chunks until none is left or it keeps failing.
    fn connection(&self) {
        let mut ranges = Ranges::new(&self.url, &self.credentials);
        let mut failed = 0;
        while failed < TRIES {
            let Some((at, rescue)) = self.take() else { break };
            // Where a second try was no better either, a new connection may be.
            if rescue {
                ranges.reconnect();
            }
            let mut chunk = vec![0; self.plan.chunk.min(self.total - at) as usize];
            let (mut counted, began) = (0, Instant::now());
            let mut beaten = false;
            let fetched = ranges.read(at, &mut chunk, &mut |bytes| {
                counted += bytes as u64;
                self.received.fetch_add(bytes as u64, Ordering::Relaxed);
                beaten = Self::has(&self.lock(), at);
                !beaten && !self.over.load(Ordering::Relaxed)
            });
            let mut state = self.lock();
            // Another connection got there first: nothing has gone wrong.
            if beaten || Self::has(&state, at) {
                self.received.fetch_sub(counted, Ordering::Relaxed);
                continue;
            }
            let why = match fetched {
                Ok(Part::Had) => {
                    failed = 0;
                    let took = began.elapsed();
                    state.typical = if state.typical.is_zero() { took } else { (state.typical * 7 + took) / 8 };
                    state.out.remove(&at);
                    state.ready.insert(at, chunk);
                    drop(state);
                    self.changed.notify_all();
                    continue;
                }
                Ok(Part::Whole) => Failure::Unranged,
                Ok(Part::Refused(status)) => Failure::Refused(status),
                Err(error) => Failure::Network(error),
            };
            self.received.fetch_sub(counted, Ordering::Relaxed);
            failed += 1;
            // It is asked for again unless another connection is still on it.
            if let Some((_, fetchers)) = state.out.get_mut(&at) {
                *fetchers -= 1;
                if *fetchers == 0 {
                    state.out.remove(&at);
                    state.again.push_back(at);
                }
            }
            if matches!(why, Failure::Unranged | Failure::Refused(401 | 403 | 404)) {
                state.fatal = Some(why);
            } else {
                state.last = Some(why);
            }
            drop(state);
            self.changed.notify_all();
            // A busy server is given a moment.
            for _ in 0..10 {
                if self.over.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        self.lock().alive -= 1;
        self.changed.notify_all();
    }
}

/// Fetches the file at `url`, `total` bytes long, from byte `from`, handing it
/// to `write` in order. Each thread first runs one of `places`, in turn, which
/// puts it on a processor. `progress` is told how much of the file there is,
/// and ends it by answering `false`, as setting `stop` does.
#[allow(clippy::too_many_arguments)]
pub fn fetch(
    url: &str,
    credentials: &Credentials,
    from: u64,
    total: u64,
    plan: Plan,
    places: &[fn()],
    stop: &AtomicBool,
    write: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<(), Failure> {
    let shared = Arc::new(Shared {
        url: url.to_string(),
        credentials: credentials.clone(),
        total,
        plan,
        state: Mutex::new(State { next: from, written: from, again: VecDeque::new(), ready: BTreeMap::new(), out: BTreeMap::new(), typical: Duration::ZERO, doubled: 0, alive: 0, last: None, fatal: None }),
        changed: Condvar::new(),
        received: AtomicU64::new(0),
        over: AtomicBool::new(false),
    });
    let wanted = total.saturating_sub(from).div_ceil(plan.chunk).min(plan.connections as u64);
    for number in 0..wanted as usize {
        let of = shared.clone();
        let place = places.get(number % places.len().max(1)).copied();
        shared.lock().alive += 1;
        let spawned = std::thread::Builder::new().stack_size(STACK).spawn(move || {
            if let Some(place) = place {
                place();
            }
            of.connection();
        });
        if let Err(error) = spawned {
            let mut state = shared.lock();
            state.alive -= 1;
            state.last = Some(Failure::Network(error));
        }
    }

    // The threads are not waited for: one may be deep in a read that takes a
    // while to give up, and stopping should not.
    let result = write_in_order(&shared, stop, write, progress);
    shared.over.store(true, Ordering::Relaxed);
    shared.changed.notify_all();
    result
}

fn write_in_order(shared: &Shared, stop: &AtomicBool, write: &mut dyn FnMut(&[u8]) -> io::Result<()>, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), Failure> {
    let mut state = shared.lock();
    let from = state.written;
    let mut report = Report::new(shared);
    loop {
        // Once stopped, what has arrived is still written, but no more is
        // fetched.
        if stop.load(Ordering::Relaxed) {
            shared.over.store(true, Ordering::Relaxed);
        }
        let written = state.written;
        if written >= shared.total {
            return Ok(());
        }
        if let Some(chunk) = state.ready.remove(&written) {
            drop(state);
            let began = Instant::now();
            write(&chunk).map_err(Failure::Write)?;
            report.writing += began.elapsed();
            state = shared.lock();
            state.written += chunk.len() as u64;
            shared.changed.notify_all();
        } else if stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        } else if let Some(why) = state.fatal.take() {
            return Err(why);
        } else if state.alive == 0 {
            return Err(state.last.take().unwrap_or_else(|| Failure::Network(io::Error::other("no connection could be made"))));
        } else {
            state = shared.wait(state);
        }
        if let Some((since, _)) = state.out.get(&state.written) {
            report.waited = report.waited.max(since.elapsed());
        }
        let have = (from + shared.received.load(Ordering::Relaxed)).min(shared.total);
        report.tell(shared, state.alive, state.doubled, state.out.len());
        drop(state);
        if !progress(have) {
            return Err(Failure::Stopped);
        }
        state = shared.lock();
    }
}

/// Notes for the log how fast it goes and what the time is spent on.
struct Report {
    since: Instant,
    received: u64,
    working: Duration,
    writing: Duration,
    /// The longest the next chunk to be written was waited for.
    waited: Duration,
    doubled: u32,
}

impl Report {
    fn new(shared: &Shared) -> Report {
        Report { since: Instant::now(), received: shared.received.load(Ordering::Relaxed), working: xbox360_tls::spent().1, writing: Duration::ZERO, waited: Duration::ZERO, doubled: 0 }
    }

    fn tell(&mut self, shared: &Shared, connections: usize, doubled: u32, asked: usize) {
        let seconds = self.since.elapsed().as_secs_f32();
        if seconds < REPORT.as_secs_f32() {
            return;
        }
        let received = shared.received.load(Ordering::Relaxed);
        let working = xbox360_tls::spent().1;
        http::remember(&format!(
            "archive: {:.0} KB/s over {connections} connections; in {seconds:.1} s, decrypting {:.1} s, writing {:.1} s, {} slow parts asked again, {asked} parts on their way, {:.1} s the longest wait for the next (cipher {:#06x})",
            received.saturating_sub(self.received) as f32 / seconds / 1024.0,
            working.saturating_sub(self.working).as_secs_f32(),
            self.writing.as_secs_f32(),
            doubled - self.doubled,
            self.waited.as_secs_f32(),
            xbox360_tls::last_suite(),
        ));
        *self = Report { since: Instant::now(), received, working, writing: Duration::ZERO, waited: Duration::ZERO, doubled };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    /// How the pretend server treats a part asked for.
    #[derive(Clone, Copy, PartialEq)]
    enum Manner {
        Good,
        /// Breaks off every third reply half way.
        Flaky,
        /// Closes after each reply without saying so.
        Forgetful,
        Deaf,
        Refusing,
        /// Is very slow over the first reply for the start of the file.
        Stalling,
        /// The same over the first two.
        StallingTwice,
        /// Takes a moment over every reply, and now and then a long while.
        Uneven,
    }

    /// Serves parts of `body`, keeping connections open, and counts the
    /// connections made.
    fn serve(body: Vec<u8>, manner: Manner) -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/file", listener.local_addr().unwrap());
        let (made, replies) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
        let count = made.clone();
        let stalled = Arc::new(AtomicUsize::new(0));
        let body = Arc::new(body);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                count.fetch_add(1, Ordering::SeqCst);
                let (body, replies) = (body.clone(), replies.clone());
                let stalled = stalled.clone();
                std::thread::spawn(move || loop {
                    let mut head = Vec::new();
                    let mut byte = [0u8; 1];
                    while !head.ends_with(b"\r\n\r\n") {
                        if stream.read(&mut byte).unwrap_or(0) == 0 {
                            return;
                        }
                        head.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&head).into_owned();
                    let range = text.lines().find_map(|l| l.strip_prefix("Range: bytes=")).unwrap();
                    let (from, to) = range.split_once('-').unwrap();
                    let (from, to): (usize, usize) = (from.parse().unwrap(), to.parse().unwrap());
                    let part = &body[from..=to];
                    let slow = match manner {
                        Manner::Stalling => 1,
                        Manner::StallingTwice => 2,
                        _ => 0,
                    };
                    if from == 0 && stalled.fetch_add(1, Ordering::SeqCst) < slow {
                        std::thread::sleep(Duration::from_secs(20));
                    }
                    if manner == Manner::Uneven {
                        let slow = replies.fetch_add(1, Ordering::SeqCst) % 90 == 45;
                        std::thread::sleep(Duration::from_millis(if slow { 2000 } else { 180 }));
                    }
                    if manner == Manner::Refusing {
                        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
                        return;
                    }
                    if manner == Manner::Deaf {
                        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
                        return;
                    }
                    let _ = stream.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\n\r\n", part.len(), body.len()).as_bytes());
                    if manner == Manner::Flaky && replies.fetch_add(1, Ordering::SeqCst) % 3 == 1 {
                        let _ = stream.write_all(&part[..part.len() / 2]);
                        return;
                    }
                    let _ = stream.write_all(part);
                    if manner == Manner::Forgetful {
                        return;
                    }
                });
            }
        });
        (address, made)
    }

    const SMALL: Plan = Plan { connections: 4, chunk: 10_000, window: 6, patience: Duration::from_millis(200) };

    fn body() -> Vec<u8> {
        (0..1_234_567u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect()
    }

    fn get(url: &str, from: u64, total: usize) -> (Result<(), Failure>, Vec<u8>, u64) {
        let (mut got, mut last) = (Vec::new(), 0);
        let stop = AtomicBool::new(false);
        let result = fetch(url, &Credentials::default(), from, total as u64, SMALL, &[], &stop, &mut |chunk| {
            got.extend_from_slice(chunk);
            Ok(())
        }, &mut |have| {
            last = have;
            true
        });
        (result, got, last)
    }

    #[test]
    fn puts_the_parts_back_in_order_over_a_few_connections() {
        let body = body();
        let (url, made) = serve(body.clone(), Manner::Good);
        let (result, got, last) = get(&url, 0, body.len());
        result.unwrap();
        assert!(got == body);
        assert_eq!(last, body.len() as u64);
        assert_eq!(made.load(Ordering::SeqCst), SMALL.connections);

        // Carrying on fetches only the rest.
        let (result, got, _) = get(&url, 200_001, body.len());
        result.unwrap();
        assert!(got == body[200_001..]);
    }

    #[test]
    fn gets_past_connections_that_drop() {
        let body = body();
        for manner in [Manner::Flaky, Manner::Forgetful] {
            let (url, _) = serve(body[..150_000].to_vec(), manner);
            let (result, got, _) = get(&url, 0, 150_000);
            result.unwrap();
            assert!(got == body[..150_000]);
        }
    }

    #[test]
    fn one_slow_connection_does_not_hold_up_the_rest() {
        let body = body();
        let (url, _) = serve(body.clone(), Manner::Stalling);
        let started = Instant::now();
        let (result, got, _) = get(&url, 0, body.len());
        result.unwrap();
        assert!(got == body);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }

    #[test]
    fn nor_do_two_slow_connections_asked_for_the_same_part() {
        let body = body();
        let (url, _) = serve(body.clone(), Manner::StallingTwice);
        let started = Instant::now();
        let (result, got, _) = get(&url, 0, body.len());
        result.unwrap();
        assert!(got == body);
        assert!(started.elapsed() < Duration::from_secs(10), "{:?}", started.elapsed());
    }

    /// The console's way of cutting a file up, at a tenth of its times.
    #[test]
    fn a_slow_connection_now_and_then_stops_nothing() {
        let body = body()[..600_000].to_vec();
        let (url, _) = serve(body.clone(), Manner::Uneven);
        let plan = Plan { connections: 32, chunk: 1000, window: 128, patience: Duration::from_millis(300) };
        let (mut got, mut had, mut since, mut longest) = (Vec::new(), 0, Instant::now(), Duration::ZERO);
        let (started, stop) = (Instant::now(), AtomicBool::new(false));
        let result = fetch(&url, &Credentials::default(), 0, body.len() as u64, plan, &[], &stop, &mut |chunk| {
            got.extend_from_slice(chunk);
            Ok(())
        }, &mut |have| {
            // Once the connections are made, and before there is nothing left
            // to ask for.
            if have > had {
                if had > 50_000 && have < 500_000 {
                    longest = longest.max(since.elapsed());
                }
                (had, since) = (have, Instant::now());
            }
            true
        });
        result.unwrap();
        assert!(got == body);
        eprintln!("took {:?}, longest with nothing arriving {longest:?}", started.elapsed());
    }

    #[test]
    fn says_why_it_cannot() {
        let body = body();
        let (url, _) = serve(body.clone(), Manner::Deaf);
        assert!(matches!(get(&url, 0, body.len()).0, Err(Failure::Unranged)));
        let (url, _) = serve(body.clone(), Manner::Refusing);
        assert!(matches!(get(&url, 0, body.len()).0, Err(Failure::Refused(403))));
        // Nothing listening.
        let gone = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        assert!(matches!(get(&format!("http://{gone}/"), 0, 1000).0, Err(Failure::Network(_))));
    }

    #[test]
    fn stopping_keeps_the_start_of_the_file() {
        let body = body();
        let (url, _) = serve(body.clone(), Manner::Good);
        let mut got = Vec::new();
        let stop = AtomicBool::new(false);
        let result = fetch(&url, &Credentials::default(), 0, body.len() as u64, SMALL, &[], &stop, &mut |chunk| {
            got.extend_from_slice(chunk);
            stop.store(got.len() >= 50_000, Ordering::Relaxed);
            Ok(())
        }, &mut |_| true);
        assert!(matches!(result, Err(Failure::Stopped)));
        assert!(got.len() >= 50_000 && got.len() < body.len());
        assert!(got == body[..got.len()]);
    }
}
