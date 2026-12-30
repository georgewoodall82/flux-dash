//! Fetching one file over many connections at once, from every server that has
//! it, and keeping that going at an even pace.
//!
//! A server, or the distance to it, holds each connection to a speed, and
//! several together go that much faster. The file is cut into chunks. Each
//! connection fetches the next one wanted into memory, and the caller's thread
//! is given them in order.
//!
//! A busy server takes seconds over each request before it sends anything. The
//! longer that is, the more is asked for at once, so that connections spend their
//! time receiving and not waiting.
//!
//! More connections are not always faster. What they are sent together must fit
//! the console's network port: servers were seen to send 35 MB/s to 60 of them
//! where the port takes 11, and with most of it lost on the way they all stalled
//! and 2 MB/s came. So it starts with a few, more are added while that makes it
//! faster, and there are fewer as soon as several fall silent (`Crowd`).
//!
//! What would make it falter is seen to here:
//! - A chunk that is slow in coming stops the rest once there is no more room
//!   to wait for it in, so another connection asks for it as well before then.
//!   Not until then: what is fetched twice, and the connection dropped for being
//!   second, are speed lost.
//! - A connection that falls silent is dropped within seconds, and what it had
//!   of its chunk is kept, only the rest being asked for again.
//! - A connection much slower than the rest leaves what is left of its chunk to
//!   another and is made anew.
//! - Connections move from a server that is slow, or in trouble, to another.
//! - The last chunks are smaller and smaller, so that the connections all have
//!   something to do until the end.
//! - Nothing that goes wrong with a server ends the download until nothing at
//!   all has come for minutes.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::io;
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::http::{self, Credentials, Part, Ranges};

/// A server that failed this often, and sent nothing for this long, is used only
/// if there is no other.
const TRIES: u32 = 3;
const FORGOTTEN: Duration = Duration::from_secs(12);
/// A chunk with a silence this long in it says nothing of its server's speed.
const GAP: Duration = Duration::from_secs(2);
/// How often it is decided whether more connections are wanted. A fourth as many
/// again are added at a time at the most, or half when far from enough comes.
const GROW: Duration = Duration::from_secs(4);
/// Close enough to `Plan::enough`: a few too many cost far more than a few too
/// few.
const NEARLY: f64 = 0.94;
/// Once this part of `Plan::enough` has come, how many would bring all of it is
/// known, and there are never more than that and a tenth.
const KNOWN: f64 = 0.8;
/// What comes having fallen to this part of what fewer connections, or as many,
/// got shows that there are too many, if it happens twice running.
const FALLEN: f64 = 0.75;
/// A connection silent this long in the middle of an answer has lost what it was
/// sent, more than once. When this many are, or a fourth of them, too much is
/// being sent.
const QUIET: Duration = Duration::from_millis(1200);
const SEVERAL: usize = 3;
/// How long fewer connections are given to help before there are fewer still,
/// and before any are added.
const EASE: Duration = Duration::from_secs(4);
const REST: Duration = Duration::from_secs(8);
/// Fewer connections that do not get this many times as much show that there were
/// not too many: then it is something else that is slow, and for this long only
/// their falling silent is taken to mean that there are.
const BETTER: f64 = 1.2;
const SURE: Duration = Duration::from_secs(40);
/// As many connections as got nearly enough for this many times running are known
/// to be all right. When they then fall silent it is something passing: they are
/// made fewer only once in so long, and all but a twelfth are back at work soon.
const STEADY: u32 = 3;
const PASSING: Duration = Duration::from_secs(12);
const BACK: Duration = Duration::from_secs(5);
/// Falling silent again this soon after shows that they were not all right.
const AGAIN: Duration = Duration::from_secs(20);
/// A server nobody has been at for this long may have got better.
const RETRY: Duration = Duration::from_secs(20);
/// How long it is left at that when more connections proved no faster.
const CONTENT: Duration = Duration::from_secs(12);
/// There are never fewer at work than this.
const FEWEST: usize = 6;
/// How many chunks' memory may be taken beside the window by second tries.
const SECOND: usize = 16;

/// The most connections on one chunk that is late.
const FETCHERS: u32 = 4;
/// The least a chunk that others wait on is given before it is asked for
/// again.
const SOONEST: Duration = Duration::from_millis(300);
/// Connections change to a somewhat faster server no more often than this, one
/// at a time, so that what one doing so changes is seen before the next does.
const SETTLE: Duration = Duration::from_millis(500);
/// A server this many times slower than another is left at once by all but one
/// connection, which stays to see whether it gets better.
const HOPELESS: u32 = 2;
/// Chunks a server must have been timed over before it is judged by them.
const JUDGED: u32 = 6;
/// Asking for this many times as much as comes during the wait leaves a
/// connection waiting a tenth of its time. A fourth, which was enough on paper,
/// left the console short of 8 MB/s with as many connections as it may have.
const WORTH: f64 = 9.0;
/// The last chunks are down to this part of a whole one.
const LEAST: u64 = 8;
/// A connection this many times slower than is usual leaves its chunk to
/// another and starts anew, but not more than one in this long: if all are slow,
/// it is not for want of new ones.
const CRAWL: f64 = 3.0;
const LEFT_EVERY: Duration = Duration::from_millis(300);
const STACK: usize = 1 << 20;
/// How often the log is told how it is going.
const REPORT: Duration = Duration::from_secs(10);

/// How a file is to be cut up.
#[derive(Clone, Copy)]
pub struct Plan {
    /// Connections open at once to begin with.
    pub connections: usize,
    /// How many it may go up to while less than `enough` bytes come a second
    /// and more of them are faster: a distant or busy server is slow to each.
    pub at_most: usize,
    pub enough: u64,
    /// The unit the file is cut and memory is had in. A connection asks for one
    /// at a time from a server that answers at once.
    pub chunk: u64,
    /// The most of them it asks for at a time from one that does not.
    pub most: u64,
    /// Chunks that may be in memory or on their way, which bounds the memory
    /// used. Nothing is asked for without room for all of it: connections left
    /// full while they waited for room starved the one all else waited for.
    pub window: u64,
    /// The least a chunk is given before another connection asks for it
    /// too.
    pub patience: Duration,
    /// How long a server may take to start answering, and then may pause for,
    /// before the connection is given up.
    pub silence: [Duration; 2],
    /// How long nothing at all may come before the download fails.
    pub give_up: Duration,
}

/// Why a file was not fetched.
#[derive(Debug)]
pub enum Failure {
    Stopped,
    /// No server gives parts of the file.
    Unranged,
    /// The servers answered with this status.
    Refused(u16),
    Network(io::Error),
    Write(io::Error),
}

/// One of the servers that have the file.
struct Source {
    url: String,
    /// Connections that are to it.
    on: usize,
    /// How long a chunk has been taking from it of late, and how many times
    /// that was seen.
    typical: Duration,
    seen: u32,
    /// How long it takes to start answering.
    wait: Duration,
    waits: u32,
    /// When it last sent anything.
    heard: Option<Instant>,
    /// Failures since it last gave anything.
    trouble: u32,
    /// It will not give the file at all.
    dead: bool,
}

/// What a chunk takes of late, one more having taken `took` after `seen`.
fn blend(typical: Duration, seen: u32, took: Duration) -> Duration {
    let weight = seen.min(7);
    (typical * weight + took) / (weight + 1)
}

impl Source {
    fn took(&mut self, took: Duration) {
        self.typical = blend(self.typical, self.seen, took);
        self.seen += 1;
    }

    fn waited(&mut self, wait: Duration) {
        self.wait = blend(self.wait, self.waits, wait);
        self.waits += 1;
    }

    /// What a chunk costs from it, `most` of them being asked for at once at
    /// the most.
    fn cost(&self, most: u64) -> Duration {
        self.typical + self.wait / at_once(self.wait, self.typical, most) as u32
    }

    /// How long a chunk is in coming from it once asked for. The rest stop when
    /// there is no more room to wait for one in, so a server that keeps requests
    /// waiting holds them up however many chunks it is asked for at once.
    fn answer(&self) -> Duration {
        self.typical + self.wait
    }

    /// Nothing has come from it for a while, though it was asked.
    fn failing(&self) -> bool {
        self.trouble >= TRIES && self.heard.is_none_or(|heard| heard.elapsed() > FORGOTTEN)
    }

    fn judged(&self) -> bool {
        !self.dead && !self.failing() && self.seen >= JUDGED
    }
}

/// How many chunks to ask for at once so that waiting for the answer is a
/// tenth of the time or less.
fn at_once(wait: Duration, typical: Duration, most: u64) -> u64 {
    if typical.is_zero() { 1 } else { ((wait.as_secs_f64() * WORTH / typical.as_secs_f64()).ceil() as u64).clamp(1, most) }
}

/// What there is of a chunk whose connection was lost.
struct Broken {
    bytes: Pieces,
    length: u64,
}

/// Bytes that came one after another, in memory had as it was needed.
#[derive(Default)]
struct Pieces {
    pieces: Vec<Vec<u8>>,
    length: u64,
}

/// A chunk being fetched.
struct Out {
    since: Instant,
    /// The server has sent nothing yet.
    waiting: bool,
    /// Connections at it.
    fetchers: u32,
    length: u64,
}

/// How many connections are at work, and what came of changing that.
struct Crowd {
    allowed: usize,
    /// Since when, and from how much, what comes is being measured.
    since: Instant,
    heard: u64,
    /// How many there were before the last were added, and what came a second.
    before: Option<(usize, f64)>,
    /// The most that came a second since there were last too many, with how
    /// many, and how many times running it has been far less since.
    best: (usize, f64),
    fallen: u32,
    /// Times running that nearly enough came, how many connections last got it
    /// for long, with what came a second, and when they were put back to work.
    steady: u32,
    proven: Option<(usize, f64)>,
    back: Option<Instant>,
    /// How many proved too many.
    ceiling: usize,
    /// When there were last too many.
    cut: Option<Instant>,
    cuts: u32,
    /// The first few seconds are over.
    warm: bool,
    /// None are added until then.
    rest: Instant,
    /// What came before there were made fewer, until it is seen whether that
    /// helped, and until when it is known not to.
    doubt: Option<f64>,
    sure: Option<Instant>,
}

impl Crowd {
    fn new(allowed: usize) -> Crowd {
        Crowd { allowed, since: Instant::now(), heard: 0, before: None, best: (allowed, 0.0), fallen: 0, steady: 0, proven: None, back: None, ceiling: usize::MAX, cut: None, cuts: 0, warm: false, rest: Instant::now(), doubt: None, sure: None }
    }

    /// Decides anew, `heard` bytes having come in all: of the connections in the
    /// middle of an answer, `quiet` out of `busy` have gone silent. `room` is
    /// whether there is any to ask for more in. Says whether it changed.
    fn steer(&mut self, now: Instant, heard: u64, quiet: usize, busy: usize, room: bool, plan: &Plan) -> bool {
        // What was too many once need not be for ever.
        if self.cut.is_some_and(|cut| now - cut >= SURE) {
            self.ceiling = usize::MAX;
        }
        if quiet >= SEVERAL.max(busy.div_ceil(4)) {
            if self.back.is_some_and(|back| now - back < AGAIN) {
                (self.proven, self.back) = (None, None);
            }
            let ease = if self.proven.is_some() { PASSING } else { EASE };
            if self.cut.is_some_and(|cut| now - cut < ease) {
                return false;
            }
            let rate = (heard - self.heard) as f64 / (now - self.since).as_secs_f64().max(0.1);
            (self.since, self.heard) = (now, heard);
            return self.fewer(now, self.allowed * 2 / 3, rate);
        }
        if let Some((with, came)) = self.proven.filter(|(with, _)| self.allowed < with - with / 12 && quiet == 0) {
            if self.cut.is_some_and(|cut| now - cut >= BACK) {
                (self.allowed, self.best, self.fallen) = (with - with / 12, (with, came), 0);
                (self.back, self.before, self.doubt) = (Some(now), None, None);
                // They take a while to get up to speed again.
                (self.since, self.heard, self.warm) = (now, heard, false);
                return true;
            }
        }
        let elapsed = now - self.since;
        if elapsed < GROW {
            return false;
        }
        let rate = (heard - self.heard) as f64 / elapsed.as_secs_f64();
        (self.since, self.heard) = (now, heard);
        // Connections take a few seconds to get up to speed, and without room it
        // is the writing that is slow: neither says anything.
        if !room || !self.warm {
            (self.warm, self.before) = (true, None);
            return false;
        }
        self.steady = if rate >= plan.enough as f64 * KNOWN { self.steady + 1 } else { 0 };
        if self.steady >= STEADY {
            self.proven = Some((self.allowed, rate));
        }
        if rate > self.best.1 {
            self.best = (self.allowed, rate);
        }
        if now >= self.rest {
            if let Some(was) = self.doubt.take() {
                if self.best.1 < was * BETTER {
                    (self.sure, self.ceiling) = (Some(now + SURE), usize::MAX);
                }
            }
        }
        let sure = self.sure.is_some_and(|until| now < until);
        self.fallen = if !sure && rate < self.best.1 * FALLEN { self.fallen + 1 } else { 0 };
        if self.fallen >= 2 {
            let was = self.best.0.min(self.allowed);
            self.proven = None;
            return self.fewer(now, was - was / 8, rate);
        }
        if let Some((fewer, was)) = self.before.take() {
            // A third of what they would bring if each was as fast.
            if !sure && self.allowed > plan.connections && rate < was * (1.0 + (self.allowed as f64 / fewer as f64 - 1.0) / 3.0) {
                self.allowed = fewer;
                self.rest = now + CONTENT;
                return true;
            }
        }
        if now < self.rest || self.allowed >= plan.at_most || (rate >= plan.enough as f64 * NEARLY && self.allowed >= plan.connections) {
            return false;
        }
        // No more than would be enough, and one at a time to where there were
        // too many before.
        let far = sure || rate < plan.enough as f64 / 2.0;
        let most = (self.allowed as f64 / if far { 2.0 } else { 4.0 }).max(1.0);
        let wanted = (self.allowed as f64 * (plan.enough as f64 / rate.max(1.0) - 1.0)).ceil().clamp(1.0, most) as usize;
        // On the console 30 got 9.5 MB/s, and one slow moment after another took
        // them to 46, at which nearly all fell silent.
        let (with, came) = self.best;
        let most = if came >= plan.enough as f64 * KNOWN { (with as f64 * plan.enough as f64 / came * 1.1) as usize } else { plan.at_most };
        if self.allowed >= most.max(plan.connections) {
            return false;
        }
        let wanted = wanted.min(most.max(plan.connections) - self.allowed);
        let more = if (self.allowed + wanted) * 10 > self.ceiling.saturating_mul(9) { 1 } else { wanted };
        if more == 1 && self.ceiling != usize::MAX {
            self.rest = now + REST;
        }
        self.before = Some((self.allowed, rate));
        self.allowed = (self.allowed + more).min(plan.at_most);
        true
    }

    /// There seem to be too many, `rate` bytes a second having come.
    fn fewer(&mut self, now: Instant, allowed: usize, rate: f64) -> bool {
        let allowed = allowed.max(FEWEST.min(self.allowed));
        let changed = allowed != self.allowed;
        if changed {
            self.ceiling = self.allowed;
            self.cuts += 1;
            self.doubt = Some(rate);
        }
        (self.allowed, self.best, self.fallen, self.before, self.steady) = (allowed, (allowed, 0.0), 0, None, 0);
        (self.cut, self.rest) = (Some(now), now + REST);
        changed
    }
}

struct State {
    /// Where the next chunk nobody has asked for starts.
    next: u64,
    /// How much has been handed on.
    written: u64,
    /// Chunks that a connection was lost in, which nobody is fetching.
    again: BTreeMap<u64, Broken>,
    /// Chunks waiting for those before them.
    ready: BTreeMap<u64, Pieces>,
    out: BTreeMap<u64, Out>,
    /// Memory to fetch into, used again and again.
    spare: Vec<Vec<u8>>,
    /// How many pieces of memory are in use.
    held: usize,
    sources: Vec<Source>,
    /// When a connection last changed servers for speed.
    moved: Instant,
    /// How long a chunk has been taking of late, and how many have come.
    typical: Duration,
    seen: u32,
    /// How long servers take to start answering.
    wait: Duration,
    waits: u32,
    crowd: Crowd,
    /// When each connection in the middle of an answer was last sent anything.
    sending: Vec<Option<Instant>>,
    /// Why connections were lost since the last report, and how many for each.
    reasons: BTreeMap<String, u32>,
    /// Times another connection was put on a chunk.
    doubled: u32,
    /// Times a connection was lost.
    lost: u32,
    /// Times one left its chunk to another for being slow, and when it last
    /// happened.
    handed: u32,
    left: Instant,
    /// Connections still at it.
    alive: usize,
    /// Why the last one to fail did.
    last: Option<Failure>,
    /// Why all of them must give up.
    fatal: Option<Failure>,
}

impl State {
    /// Whether the chunk at `at` has been had.
    fn has(&self, at: u64) -> bool {
        at < self.written || self.ready.contains_key(&at)
    }

    /// Of the servers that can be judged, other than `but`, the fastest.
    fn fastest(&self, but: usize, most: u64) -> Option<usize> {
        let judged = self.sources.iter().enumerate().filter(|(number, source)| *number != but && source.judged());
        judged.min_by_key(|(_, source)| source.cost(most)).map(|(number, _)| number)
    }

    /// Whether another server is so much faster that `from` is best left.
    fn hopeless(&self, from: usize, most: u64) -> bool {
        let current = &self.sources[from];
        current.judged() && self.fastest(from, most).is_some_and(|best| self.sources[best].cost(most) * HOPELESS < current.cost(most))
    }

    /// The server a new connection should go to: one that works, with the
    /// fewest on it. `but` is the one that has just failed it.
    fn choose(&self, but: Option<usize>, most: u64) -> Option<usize> {
        let usable = self.sources.iter().enumerate().filter(|(_, source)| !source.dead);
        // The way to all of them may fall silent for some seconds, and every
        // connection be lost at once: that is no reason to leave a good server
        // for a hopeless one.
        usable.min_by_key(|(number, source)| (source.failing(), self.hopeless(*number, most), Some(*number) == but, source.on)).map(|(number, _)| number)
    }

    /// Another server for a connection that is to `from`, if that one is
    /// clearly the slower.
    fn faster(&mut self, from: usize, most: u64) -> Option<usize> {
        let current = &self.sources[from];
        if !current.judged() || current.on < 2 {
            return None;
        }
        let others = self.sources.iter().enumerate().filter(|(number, source)| *number != from && source.judged());
        let to = others.min_by_key(|(_, source)| source.answer()).map(|(number, _)| number)?;
        let clearly = self.sources[to].answer() * 3 < current.answer() * 2 && self.moved.elapsed() >= SETTLE;
        if !(clearly || self.hopeless(from, most)) {
            return None;
        }
        self.moved = Instant::now();
        Some(to)
    }

    fn take_back(&mut self, bytes: Pieces) {
        self.held -= bytes.pieces.len();
        self.spare.extend(bytes.pieces);
    }
}

/// A chunk a connection is to fetch.
struct Task {
    at: u64,
    length: u64,
    /// What of it is there already.
    bytes: Pieces,
    /// Two others have already been too slow with it.
    rescue: bool,
}

struct Shared {
    credentials: Credentials,
    total: u64,
    plan: Plan,
    state: Mutex<State>,
    changed: Condvar,
    /// Bytes of the file fetched or on their way in, each counted once.
    received: AtomicU64,
    /// All that has come, whether of use or not.
    heard: AtomicU64,
    over: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>) -> MutexGuard<'a, State> {
        self.changed.wait_timeout(state, Duration::from_millis(200)).unwrap_or_else(PoisonError::into_inner).0
    }

    /// What a connection to the server `to` is to fetch next, waiting for there
    /// to be something. It may be turned to another server meanwhile.
    fn take(&self, number: usize, to: &mut usize) -> Option<Task> {
        let mut state = self.lock();
        loop {
            if self.over.load(Ordering::Relaxed) || state.fatal.is_some() {
                return None;
            }
            // The later connections work only while they are wanted.
            if number >= state.crowd.allowed {
                state.sources[*to].on -= 1;
                while number >= state.crowd.allowed && !self.over.load(Ordering::Relaxed) && state.fatal.is_none() {
                    state = self.wait(state);
                }
                // It may be wanted at another server by now.
                if let Some(better) = state.choose(None, self.plan.most).filter(|_| state.fatal.is_none()) {
                    *to = better;
                }
                state.sources[*to].on += 1;
                continue;
            }
            // One nobody is fetching goes first: it is among the next wanted.
            if let Some((at, Broken { bytes, length })) = state.again.pop_first() {
                if state.has(at) {
                    self.received.fetch_sub(bytes.length, Ordering::Relaxed);
                    state.take_back(bytes);
                    continue;
                }
                state.out.insert(at, Out { since: Instant::now(), waiting: true, fetchers: 1, length });
                return Some(Task { at, length, bytes, rescue: false });
            }
            if let Some((at, fetchers, length)) = self.late(&state) {
                if let Some(out) = state.out.get_mut(&at) {
                    out.fetchers += 1;
                }
                state.doubled += 1;
                return Some(Task { at, length, bytes: Pieces::default(), rescue: fetchers > 1 });
            }
            if state.next < self.total && state.next < state.written + self.window() {
                let (at, length) = (state.next, self.length(&state, *to));
                state.next += length;
                state.out.insert(at, Out { since: Instant::now(), waiting: true, fetchers: 1, length });
                return Some(Task { at, length, bytes: Pieces::default(), rescue: false });
            }
            state = self.wait(state);
        }
    }

    fn window(&self) -> u64 {
        self.plan.window * self.plan.chunk
    }

    /// How much a connection to the server `to` is to ask for next. The last
    /// are smaller, so that none is left with much to do when the rest are done,
    /// but not so small that waiting for them takes longer than they do.
    fn length(&self, state: &State, to: usize) -> u64 {
        let (left, chunk, least) = (self.total - state.next, self.plan.chunk, self.plan.chunk.div_ceil(LEAST));
        let source = &state.sources[to];
        let usual = at_once(source.wait, source.typical, self.plan.most) * chunk;
        let worth = if source.seen == 0 { least } else { (chunk as f64 * source.wait.as_secs_f64() / source.typical.as_secs_f64().max(0.001)) as u64 };
        let share = left / (2 * state.crowd.allowed as u64);
        // It leaves room for others in the window.
        let room = (state.written + self.window() - state.next).max(chunk);
        usual.min(share.max(worth.clamp(least, chunk))).min(room).min(left)
    }

    /// Puts `bytes` with what there is of a chunk.
    fn keep(&self, into: &mut Pieces, mut bytes: &[u8]) {
        let size = self.plan.chunk as usize;
        while !bytes.is_empty() {
            if into.pieces.last().is_none_or(|piece| piece.len() == size) {
                let mut state = self.lock();
                state.held += 1;
                let mut piece = state.spare.pop().unwrap_or_else(|| Vec::with_capacity(size));
                piece.clear();
                into.pieces.push(piece);
            }
            let Some(piece) = into.pieces.last_mut() else { return };
            let (now, later) = bytes.split_at(bytes.len().min(size - piece.len()));
            piece.extend_from_slice(now);
            into.length += now.len() as u64;
            bytes = later;
        }
    }

    /// A chunk that is late, to be asked for on a connection that has just
    /// shown itself good, with how many are at it and its length. It is late
    /// once it has taken longer than they do and the rest would soon have to
    /// stop for it: in the time one more try takes, and half as long again.
    /// When none are left to start, there is nothing better to do than to try.
    fn late(&self, state: &State) -> Option<(u64, u32, u64)> {
        // What others get through meanwhile.
        let again = 1.0 + if state.seen == 0 { 0.0 } else { state.wait.as_secs_f64() / state.typical.as_secs_f64().max(0.001) };
        let soon = ((self.plan.chunk * state.crowd.allowed as u64) as f64 * 1.5 * again) as u64;
        let ended = state.next >= self.total;
        state.out.iter().take_while(|&(&at, _)| ended || at + self.window() <= state.next + soon.min(self.window() * 5 / 8)).find_map(|(&at, out)| {
            let usual = self.usual(state, out.length) + state.wait * if out.waiting { 2 } else { 1 };
            // Second tries take memory beside the window's: only the chunk all
            // else waits for may always have them.
            let room = at <= state.written || state.held < self.plan.window as usize + SECOND;
            (room && out.fetchers < FETCHERS && out.since.elapsed() > usual * out.fetchers).then_some((at, out.fetchers, out.length))
        })
    }

    /// How long a chunk of this length may be expected to take to come.
    fn usual(&self, state: &State, length: u64) -> Duration {
        if state.seen == 0 {
            return self.plan.patience;
        }
        state.typical.mul_f64((length as f64 / self.plan.chunk as f64).max(0.25)).max(SOONEST)
    }

    /// Whether a connection to `to` that has had `got` bytes of the chunk at
    /// `at` in `taken` is to leave the rest to another: it is by far slower
    /// than others are, and than its server is, and nobody else is at the chunk.
    fn crawling(&self, state: &mut State, to: usize, at: u64, got: u64, taken: Duration) -> bool {
        if state.out.get(&at).is_none_or(|out| out.fetchers != 1) {
            return false;
        }
        let usual = self.usual(state, self.plan.chunk).max(state.sources[to].typical);
        if taken < usual || got as f64 / self.plan.chunk as f64 * CRAWL > taken.as_secs_f64() / usual.as_secs_f64() || state.left.elapsed() < LEFT_EVERY {
            return false;
        }
        state.left = Instant::now();
        state.handed += 1;
        true
    }

    /// Sees to there being as many connections at work as is best.
    fn steer(&self, state: &mut State) {
        for source in &mut state.sources {
            if source.on == 0 && source.judged() && source.heard.is_some_and(|heard| heard.elapsed() > RETRY) {
                (source.seen, source.waits) = (0, 0);
            }
        }
        let (now, busy) = (Instant::now(), state.sending.iter().flatten().count());
        let quiet = state.sending.iter().flatten().filter(|last| now.saturating_duration_since(**last) > QUIET).count();
        let room = state.next < state.written + self.window();
        if state.crowd.steer(now, self.heard.load(Ordering::Relaxed), quiet, busy, room, &self.plan) {
            self.changed.notify_all();
        }
    }

    /// Lets a while go by before another try, longer after each failure.
    fn pause(&self, failed: u32) {
        // One lost connection says nothing of the next.
        let tenths = if failed < 2 { 0 } else { 5 << (failed - 2).min(4) };
        for _ in 0..tenths {
            if self.over.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// One connection: fetches chunks until there are no more.
    fn connection(&self, number: usize) {
        let Some((mut to, url)) = ({
            let mut state = self.lock();
            while number >= state.crowd.allowed && !self.over.load(Ordering::Relaxed) && state.fatal.is_none() {
                state = self.wait(state);
            }
            let to = state.choose(None, self.plan.most);
            to.map(|to| {
                state.sources[to].on += 1;
                (to, state.sources[to].url.clone())
            })
        }) else {
            return;
        };
        let mut ranges = Ranges::new(&url, &self.credentials).impatient(self.plan.silence[0], self.plan.silence[1]);
        let mut failed = 0;
        loop {
            let was = to;
            let Some(Task { at, length, mut bytes, rescue }) = self.take(number, &mut to) else { break };
            if to != was {
                let url = self.lock().sources[to].url.clone();
                ranges.turn_to(&url);
            }
            // Where a second try was no better either, a new connection may be.
            if rescue {
                ranges.reconnect();
            }
            let (had, asked) = (bytes.length, Instant::now());
            let (mut beaten, mut crawling, began) = (false, false, Cell::new(None::<Instant>));
            let (mut last, mut gap) = (None::<Instant>, Duration::ZERO);
            let fetched = ranges.stream(at + had, length - had, &mut || {
                began.set(Some(Instant::now()));
                let mut state = self.lock();
                let wait = asked.elapsed();
                state.wait = blend(state.wait, state.waits, wait);
                state.waits += 1;
                state.sources[to].waited(wait);
                state.sending[number] = began.get();
                if let Some(out) = state.out.get_mut(&at).filter(|out| out.waiting) {
                    (out.waiting, out.since) = (false, Instant::now());
                }
            }, &mut |lot| {
                self.received.fetch_add(lot.len() as u64, Ordering::Relaxed);
                self.heard.fetch_add(lot.len() as u64, Ordering::Relaxed);
                self.keep(&mut bytes, lot);
                let now = Instant::now();
                gap = gap.max(last.map_or(Duration::ZERO, |last| now - last));
                last = Some(now);
                let mut state = self.lock();
                state.sources[to].heard = Some(now);
                state.sending[number] = Some(now);
                self.steer(&mut state);
                beaten = state.has(at);
                // Since this answer began: servers differ in how long they take to.
                let taken = began.get().map_or(Duration::ZERO, |began| began.elapsed());
                crawling = !beaten && bytes.length < length && self.crawling(&mut state, to, at, bytes.length - had, taken);
                !beaten && !crawling && !self.over.load(Ordering::Relaxed)
            });
            // How long a whole chunk would have taken.
            let took = began.get().filter(|_| gap < GAP).map(|began| began.elapsed().mul_f64(self.plan.chunk as f64 / (bytes.length - had).max(1) as f64));
            let mut state = self.lock();
            state.sending[number] = None;
            // Another connection got there first: nothing has gone wrong.
            if beaten || state.has(at) {
                // From a few bytes there is no telling, unless it was at it for
                // far longer than others are.
                let enough = bytes.length - had >= self.plan.chunk / 4 || began.get().is_some_and(|began| began.elapsed() > state.typical * HOPELESS);
                self.received.fetch_sub(bytes.length, Ordering::Relaxed);
                state.take_back(bytes);
                // A server too slow ever to be first must be seen to be.
                match took {
                    Some(took) if enough && took > state.sources[to].typical => state.sources[to].took(took),
                    None if began.get().is_none() => state.sources[to].waited(asked.elapsed()),
                    _ => {}
                }
                if let Some(better) = state.faster(to, self.plan.most) {
                    self.turn(&mut state, &mut ranges, &mut to, better);
                }
                drop(state);
                self.changed.notify_all();
                continue;
            }
            if crawling {
                if let Some(took) = took {
                    state.sources[to].took(took);
                }
                if let Some(better) = state.faster(to, self.plan.most) {
                    self.turn(&mut state, &mut ranges, &mut to, better);
                }
                state.out.remove(&at);
                state.again.insert(at, Broken { bytes, length });
                drop(state);
                self.changed.notify_all();
                continue;
            }
            let why = match fetched {
                Ok(Part::Had) => {
                    failed = 0;
                    state.sources[to].trouble = 0;
                    if let Some(took) = took.filter(|_| length - had >= self.plan.chunk) {
                        state.typical = blend(state.typical, state.seen, took);
                        state.seen += 1;
                        state.sources[to].took(took);
                    }
                    state.out.remove(&at);
                    state.ready.insert(at, bytes);
                    if let Some(better) = state.faster(to, self.plan.most) {
                        self.turn(&mut state, &mut ranges, &mut to, better);
                    }
                    drop(state);
                    self.changed.notify_all();
                    continue;
                }
                Ok(Part::Whole) => Failure::Unranged,
                Ok(Part::Refused(status)) => Failure::Refused(status),
                Err(error) => Failure::Network(error),
            };
            failed += 1;
            state.lost += 1;
            let reason = format!("{} {} after {:.0} s: {}", server(&state.sources[to].url), if began.get().is_some() { "sending" } else { "silent" }, asked.elapsed().as_secs_f32(), match &why {
                Failure::Network(error) => format!("{:?} {error}", error.kind()),
                Failure::Refused(status) => status.to_string(),
                _ => "whole".to_string(),
            });
            *state.reasons.entry(reason).or_default() += 1;
            state.sources[to].trouble += 1;
            // What came of it is kept, unless another connection is still on
            // it.
            let alone = state.out.get_mut(&at).is_none_or(|out| {
                out.fetchers -= 1;
                out.fetchers == 0
            });
            if alone {
                state.out.remove(&at);
                state.again.insert(at, Broken { bytes, length });
            } else {
                self.received.fetch_sub(bytes.length, Ordering::Relaxed);
                state.take_back(bytes);
            }
            if matches!(why, Failure::Unranged | Failure::Refused(401 | 403 | 404 | 416)) {
                state.sources[to].dead = true;
            }
            match state.choose(Some(to), self.plan.most) {
                Some(next) => {
                    state.last = Some(why);
                    self.turn(&mut state, &mut ranges, &mut to, next);
                }
                None => state.fatal = Some(why),
            }
            drop(state);
            self.changed.notify_all();
            self.pause(failed);
        }
        let mut state = self.lock();
        state.sources[to].on -= 1;
        state.alive -= 1;
        drop(state);
        self.changed.notify_all();
    }

    /// Turns a connection from one server to another, or to the same anew.
    fn turn(&self, state: &mut State, ranges: &mut Ranges, from: &mut usize, to: usize) {
        state.sources[*from].on -= 1;
        state.sources[to].on += 1;
        *from = to;
        ranges.turn_to(&state.sources[to].url);
    }
}

/// Fetches the file that is at each of `urls`, from byte `from` up to `to`,
/// handing it to `write` in order, which may say that it wants no more. The
/// connections' threads each first run one of `places`, in turn, which puts it
/// on a processor. `progress` is told how far into the file what has come
/// reaches, and ends it by answering `false`, as setting `stop` does.
#[allow(clippy::too_many_arguments)]
pub fn fetch(
    urls: &[String],
    credentials: &Credentials,
    from: u64,
    to: u64,
    plan: Plan,
    places: &[fn()],
    stop: &AtomicBool,
    write: &mut dyn FnMut(&[u8]) -> io::Result<ControlFlow<()>>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<(), Failure> {
    let sources = urls.iter().map(|url| Source { url: url.clone(), on: 0, typical: Duration::ZERO, seen: 0, wait: Duration::ZERO, waits: 0, heard: None, trouble: 0, dead: false }).collect();
    let state = State {
        next: from,
        written: from,
        again: BTreeMap::new(),
        ready: BTreeMap::new(),
        out: BTreeMap::new(),
        spare: Vec::new(),
        held: 0,
        sources,
        moved: Instant::now(),
        typical: Duration::ZERO,
        seen: 0,
        wait: Duration::ZERO,
        waits: 0,
        doubled: 0,
        lost: 0,
        crowd: Crowd::new(plan.connections),
        sending: vec![None; plan.at_most],
        reasons: BTreeMap::new(),
        handed: 0,
        left: Instant::now(),
        alive: 0,
        last: None,
        fatal: None,
    };
    let shared = Arc::new(Shared { credentials: credentials.clone(), total: to, plan, state: Mutex::new(state), changed: Condvar::new(), received: AtomicU64::new(0), heard: AtomicU64::new(0), over: AtomicBool::new(false) });
    let wanted = to.saturating_sub(from).div_ceil(plan.chunk).min(plan.at_most as u64);
    for number in 0..wanted as usize {
        let of = shared.clone();
        let place = places.get(number % places.len().max(1)).copied();
        shared.lock().alive += 1;
        let spawned = std::thread::Builder::new().stack_size(STACK).spawn(move || {
            if let Some(place) = place {
                place();
            }
            of.connection(number);
        });
        if let Err(error) = spawned {
            let mut state = shared.lock();
            state.alive -= 1;
            state.last = Some(Failure::Network(error));
        }
    }

    // The threads are not waited for: one may be deep in a read that takes a
    // while to give up, and stopping should not.
    let result = hand_on(&shared, stop, write, progress);
    shared.over.store(true, Ordering::Relaxed);
    shared.changed.notify_all();
    result
}

fn hand_on(shared: &Shared, stop: &AtomicBool, write: &mut dyn FnMut(&[u8]) -> io::Result<ControlFlow<()>>, progress: &mut dyn FnMut(u64) -> bool) -> Result<(), Failure> {
    let mut state = shared.lock();
    let from = state.written;
    let mut report = Report::new(shared);
    let (mut heard, mut since) = (0, Instant::now());
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Failure::Stopped);
        }
        let written = state.written;
        if written >= shared.total {
            return Ok(());
        }
        if let Some(chunk) = state.ready.remove(&written) {
            // Its place in the window is given up before it is used, so that
            // the connections go on meanwhile.
            state.written += chunk.length;
            drop(state);
            shared.changed.notify_all();
            for piece in chunk.pieces {
                if stop.load(Ordering::Relaxed) {
                    return Err(Failure::Stopped);
                }
                let began = Instant::now();
                let more = write(&piece).map_err(Failure::Write)?;
                report.writing += began.elapsed();
                if more.is_break() {
                    return Ok(());
                }
                since = Instant::now();
                shared.lock().take_back(Pieces { length: 0, pieces: vec![piece] });
                shared.changed.notify_all();
            }
            state = shared.lock();
        } else if let Some(why) = state.fatal.take() {
            return Err(why);
        } else if state.alive == 0 || since.elapsed() > shared.plan.give_up {
            return Err(state.last.take().unwrap_or_else(|| Failure::Network(io::Error::other("no connection could be made"))));
        } else {
            state = shared.wait(state);
        }
        let now = shared.heard.load(Ordering::Relaxed);
        if now != heard {
            (heard, since) = (now, Instant::now());
        }
        shared.steer(&mut state);
        if let Some(out) = state.out.get(&state.written) {
            report.waited = report.waited.max(out.since.elapsed());
        }
        let have = (from + shared.received.load(Ordering::Relaxed)).min(shared.total);
        report.tell(shared, &mut state);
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
    /// The longest the next chunk to be handed on was waited for.
    waited: Duration,
    doubled: u32,
    handed: u32,
    lost: u32,
}

/// A server's name as the log has it.
fn server(url: &str) -> &str {
    url.split("://").nth(1).and_then(|rest| rest.split(['.', '/', ':']).next()).unwrap_or(url)
}

impl Report {
    fn new(shared: &Shared) -> Report {
        Report { since: Instant::now(), received: shared.received.load(Ordering::Relaxed), working: xbox360_tls::spent().1, writing: Duration::ZERO, waited: Duration::ZERO, doubled: 0, handed: 0, lost: 0 }
    }

    fn tell(&mut self, shared: &Shared, state: &mut State) {
        let seconds = self.since.elapsed().as_secs_f32();
        if seconds < REPORT.as_secs_f32() {
            return;
        }
        let received = shared.received.load(Ordering::Relaxed);
        let working = xbox360_tls::spent().1;
        let sources: Vec<_> = state.sources.iter().map(|source| format!("{} {}{} at {:.1} s after {:.1} s", server(&source.url), source.on, if source.dead { " (refused)" } else { "" }, source.typical.as_secs_f32(), source.wait.as_secs_f32())).collect();
        http::remember(&format!(
            "archive: {:.0} KB/s over {}; in {seconds:.1} s, decrypting {:.1} s, unpacking {:.1} s, {} late chunks asked for again, {} slow connections made anew, {} lost, {} connections allowed after {} cuts, {} on their way and {} waiting, {} MB held, {:.1} s the longest wait for the next (cipher {:#06x})",
            received.saturating_sub(self.received) as f32 / seconds / 1024.0,
            sources.join(", "),
            working.saturating_sub(self.working).as_secs_f32(),
            self.writing.as_secs_f32(),
            state.doubled - self.doubled,
            state.handed - self.handed,
            state.lost - self.lost,
            state.crowd.allowed,
            state.crowd.cuts,
            state.out.len(),
            state.ready.len(),
            state.held as u64 * shared.plan.chunk >> 20,
            self.waited.as_secs_f32(),
            xbox360_tls::last_suite(),
        ));
        let mut reasons: Vec<_> = std::mem::take(&mut state.reasons).into_iter().collect();
        reasons.sort_by_key(|&(_, count)| std::cmp::Reverse(count));
        if !reasons.is_empty() {
            let most: Vec<_> = reasons.iter().take(6).map(|(why, count)| format!("{count} {why}")).collect();
            http::remember(&format!("archive: lost: {}", most.join("; ")));
        }
        *self = Report { since: Instant::now(), received, working, writing: Duration::ZERO, waited: Duration::ZERO, doubled: state.doubled, handed: state.handed, lost: state.lost };
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::AtomicUsize;

    /// How the pretend server treats a part asked for.
    #[derive(Clone, Copy, PartialEq)]
    pub enum Manner {
        Good,
        /// Breaks off every third reply half way.
        Flaky,
        /// Closes after each reply without saying so.
        Forgetful,
        Deaf,
        Refusing,
        /// Is very slow over the first replies for the start of the file, this
        /// many.
        Stalling(usize),
        /// Takes a moment over every reply, and now and then a long while.
        Uneven,
        /// Sends each reply at this many bytes a second.
        Paced(u64),
        /// Paced, and once this long has gone by every connection there is
        /// falls silent in the middle of what it is sending. New ones are fine.
        Silenced(u64, Duration),
        /// Paced, and one reply in this many begins this long after it is asked
        /// for.
        Late(u64, usize, Duration),
        /// Sends the end of the file, and nothing once this much has gone out.
        GoneAfter(u64),
        /// As the Archive is over the internet: half a second to connect and a
        /// sixth to answer, each reply at its own speed about this many bytes a
        /// second, now and then a fifth of it, and all through one port.
        Far(u64, &'static Port),
    }

    /// The console's network port, which all the servers' bytes come through.
    pub struct Port {
        rate: f64,
        /// Sets which replies are slow.
        luck: u32,
        /// How long a request is kept waiting.
        wait: Duration,
        free: Mutex<Instant>,
    }

    impl PartialEq for Port {
        fn eq(&self, other: &Port) -> bool {
            std::ptr::eq(self, other)
        }
    }

    impl Port {
        fn new(rate: f64, luck: u32, wait: Duration) -> &'static Port {
            Box::leak(Box::new(Port { rate, luck, wait, free: Mutex::new(Instant::now()) }))
        }

        fn pass(&self, count: usize) {
            let mut free = self.free.lock().unwrap();
            *free = (*free).max(Instant::now()) + Duration::from_secs_f64(count as f64 / self.rate);
            let until = *free;
            drop(free);
            std::thread::sleep(until.saturating_duration_since(Instant::now()));
        }
    }

    /// A pretend server.
    pub struct Server {
        pub origin: String,
        connections: Arc<AtomicUsize>,
        sent: Arc<AtomicU64>,
        least: Arc<AtomicU64>,
    }

    impl Server {
        fn url(&self) -> String {
            format!("{}/file", self.origin)
        }

        fn connections(&self) -> usize {
            self.connections.load(Ordering::SeqCst)
        }

        pub fn sent(&self) -> u64 {
            self.sent.load(Ordering::SeqCst)
        }

        /// The first byte that was asked for.
        pub fn least_asked(&self) -> u64 {
            self.least.load(Ordering::SeqCst)
        }
    }

    /// Bytes that do not pack.
    pub fn noise(length: u32) -> Vec<u8> {
        let mut state = 0x9e37_79b9u32;
        (0..length)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect()
    }

    /// Serves parts of `body`, keeping connections open.
    pub fn serve(body: Vec<u8>, manner: Manner) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let server = Server { origin: format!("http://{}", listener.local_addr().unwrap()), connections: Arc::default(), sent: Arc::default(), least: Arc::new(AtomicU64::new(u64::MAX)) };
        let (made, sent, least) = (server.connections.clone(), server.sent.clone(), server.least.clone());
        let (replies, stalled, began) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Instant::now());
        let body = Arc::new(body);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                made.fetch_add(1, Ordering::SeqCst);
                let (body, replies, stalled, sent, least) = (body.clone(), replies.clone(), stalled.clone(), sent.clone(), least.clone());
                let opened = Instant::now();
                let mut fresh = true;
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
                    let range = text.lines().find_map(|l| l.strip_prefix("Range: bytes=")).and_then(|range| range.split_once('-')).map(|(from, to)| (from.parse::<usize>().unwrap(), to.parse::<usize>().unwrap()));
                    let Some((from, to)) = range else {
                        let _ = stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
                        continue;
                    };
                    let part = &body[from..=to];
                    if manner == Manner::Refusing {
                        let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n");
                        return;
                    }
                    if manner == Manner::Deaf {
                        let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).as_bytes());
                        return;
                    }
                    // What a zip's list is read from is not part of the file.
                    let list = to + 1 == body.len() && part.len() > 60_000;
                    if !list {
                        least.fetch_min(from as u64, Ordering::SeqCst);
                    }
                    if let Manner::Stalling(times) = manner {
                        if from == 0 && stalled.fetch_add(1, Ordering::SeqCst) < times {
                            std::thread::sleep(Duration::from_secs(20));
                        }
                    }
                    if manner == Manner::Uneven {
                        let slow = replies.fetch_add(1, Ordering::SeqCst) % 90 == 45;
                        std::thread::sleep(Duration::from_millis(if slow { 2000 } else { 180 }));
                    }
                    if let Manner::GoneAfter(most) = manner {
                        if !list && sent.fetch_add(part.len() as u64, Ordering::SeqCst) > most {
                            return;
                        }
                    }
                    if let Manner::Late(_, one_in, wait) = manner {
                        if replies.fetch_add(1, Ordering::SeqCst) % one_in == one_in - 1 {
                            std::thread::sleep(wait);
                        }
                    }
                    if let Manner::Far(_, port) = manner {
                        std::thread::sleep(Duration::from_millis(if fresh { 700 } else { 160 }) + port.wait);
                        fresh = false;
                    }
                    let _ = stream.write_all(format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{}\r\n\r\n", part.len(), body.len()).as_bytes());
                    if manner == Manner::Flaky && replies.fetch_add(1, Ordering::SeqCst) % 3 == 1 {
                        let _ = stream.write_all(&part[..part.len() / 2]);
                        return;
                    }
                    match manner {
                        Manner::Far(rate, port) => {
                            let number = replies.fetch_add(1, Ordering::SeqCst) as u32;
                            let dice = (number.wrapping_mul(2654435761) ^ from as u32 ^ port.luck.wrapping_mul(0x85EB_CA6B)).wrapping_mul(0x9E37_79B1) >> 16;
                            let speed = rate as f64 * if dice % 25 == 0 { 0.2 } else { 0.6 + f64::from(dice % 1000) / 1250.0 };
                            let started = Instant::now();
                            let mut gone = 0;
                            for piece in part.chunks(8 << 10) {
                                port.pass(piece.len());
                                if stream.write_all(piece).is_err() {
                                    return;
                                }
                                sent.fetch_add(piece.len() as u64, Ordering::SeqCst);
                                gone += piece.len();
                                std::thread::sleep(Duration::from_secs_f64(gone as f64 / speed).saturating_sub(started.elapsed()));
                            }
                        }
                        Manner::Paced(rate) | Manner::Silenced(rate, _) | Manner::Late(rate, ..) => {
                            let started = Instant::now();
                            for (number, piece) in part.chunks((rate / 50).max(1) as usize).enumerate() {
                                if let Manner::Silenced(_, after) = manner {
                                    if opened.duration_since(began) < after && began.elapsed() > after {
                                        std::thread::sleep(Duration::from_secs(60));
                                        return;
                                    }
                                }
                                if stream.write_all(piece).is_err() {
                                    return;
                                }
                                std::thread::sleep((Duration::from_millis(20) * (number as u32 + 1)).saturating_sub(started.elapsed()));
                            }
                        }
                        _ => {
                            let _ = stream.write_all(part);
                        }
                    }
                    if !matches!(manner, Manner::GoneAfter(_) | Manner::Far(..)) {
                        sent.fetch_add(part.len() as u64, Ordering::SeqCst);
                    }
                    if manner == Manner::Forgetful {
                        return;
                    }
                });
            }
        });
        server
    }

    const SMALL: Plan = Plan { connections: 4, at_most: 4, enough: 0, chunk: 10_000, most: 2, window: 6, patience: Duration::from_millis(200), silence: [Duration::from_secs(5), Duration::from_secs(1)], give_up: Duration::from_secs(2) };
    /// The console's way of cutting a file up, at a tenth of its times.
    const CONSOLE: Plan = Plan { connections: 32, at_most: 32, enough: 0, chunk: 1000, most: 4, window: 128, patience: Duration::from_millis(300), silence: [Duration::from_secs(1), Duration::from_millis(400)], give_up: Duration::from_secs(18) };

    fn body() -> Vec<u8> {
        (0..1_234_567u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect()
    }

    /// What was fetched, how far the last progress said it was, and the longest
    /// that nothing came between the first tenth of it and the last.
    struct Got {
        result: Result<(), Failure>,
        bytes: Vec<u8>,
        last: u64,
        gap: Duration,
    }

    fn get(servers: &[&Server], plan: Plan, from: u64, total: usize) -> Got {
        let urls: Vec<String> = servers.iter().map(|server| server.url()).collect();
        let mut bytes = Vec::new();
        let (mut last, mut since, mut gap) = (0, Instant::now(), Duration::ZERO);
        let whole = total as u64;
        let result = fetch(&urls, &Credentials::default(), from, whole, plan, &[], &AtomicBool::new(false), &mut |chunk| {
            bytes.extend_from_slice(chunk);
            Ok(ControlFlow::Continue(()))
        }, &mut |have| {
            if have > last {
                if (whole / 10..whole * 9 / 10).contains(&have) {
                    gap = gap.max(since.elapsed());
                }
                (last, since) = (have, Instant::now());
            }
            true
        });
        Got { result, bytes, last, gap }
    }

    #[test]
    fn puts_the_parts_back_in_order_over_a_few_connections() {
        let body = body();
        let server = serve(body.clone(), Manner::Good);
        let got = get(&[&server], SMALL, 0, body.len());
        got.result.unwrap();
        assert!(got.bytes == body);
        assert_eq!(got.last, body.len() as u64);
        assert_eq!(server.connections(), SMALL.connections);

        // Carrying on fetches only the rest.
        let got = get(&[&server], SMALL, 200_001, body.len());
        got.result.unwrap();
        assert!(got.bytes == body[200_001..]);
    }

    #[test]
    fn gets_past_connections_that_drop() {
        let body = body();
        for manner in [Manner::Flaky, Manner::Forgetful] {
            let server = serve(body[..150_000].to_vec(), manner);
            let got = get(&[&server], SMALL, 0, 150_000);
            got.result.unwrap();
            assert!(got.bytes == body[..150_000]);
            // What came before a connection broke is not asked for again.
            assert_eq!(got.last, 150_000);
        }
    }

    #[test]
    fn slow_connections_asked_for_the_same_part_do_not_hold_up_the_rest() {
        let body = body();
        for times in [1, 2] {
            let server = serve(body.clone(), Manner::Stalling(times));
            let started = Instant::now();
            let got = get(&[&server], SMALL, 0, body.len());
            got.result.unwrap();
            assert!(got.bytes == body);
            assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
        }
    }

    #[test]
    fn what_all_else_waits_on_is_asked_for_again_without_delay() {
        let body = body()[..600_000].to_vec();
        let server = serve(body.clone(), Manner::Uneven);
        // Patience far past how long the slow replies take, so only being
        // waited on gets them asked for again.
        let got = get(&[&server], Plan { patience: Duration::from_secs(10), silence: [Duration::from_secs(10); 2], ..CONSOLE }, 0, body.len());
        got.result.unwrap();
        assert!(got.bytes == body);
        // The slow replies take two seconds.
        assert!(got.gap < Duration::from_millis(800), "nothing arrived for {:?}", got.gap);
    }

    /// All the connections dying at once leaves none to ask again with, which
    /// is what stopped the console for half a minute and more.
    #[test]
    fn every_connection_falling_silent_is_soon_got_over() {
        let body = noise(3_000_000);
        let server = serve(body.clone(), Manner::Silenced(50_000, Duration::from_millis(900)));
        let started = Instant::now();
        let got = get(&[&server], Plan { chunk: 25_000, ..CONSOLE }, 0, body.len());
        got.result.unwrap();
        assert!(got.bytes == body);
        assert!(got.gap < Duration::from_millis(900), "nothing arrived for {:?}", got.gap);
        assert!(started.elapsed() < Duration::from_secs(6), "{:?}", started.elapsed());
        eprintln!("all silenced: nothing arrived for {:?}, {:?} in all", got.gap, started.elapsed());
    }

    #[test]
    fn a_slow_server_is_left_for_a_faster_one() {
        let body = noise(4_000_000);
        let (slow, fast) = (serve(body.clone(), Manner::Paced(20_000)), serve(body.clone(), Manner::Paced(100_000)));
        let got = get(&[&slow, &fast], Plan { chunk: 10_000, ..CONSOLE }, 0, body.len());
        got.result.unwrap();
        assert!(got.bytes == body);
        assert!(fast.sent() > slow.sent() * 4, "{} and {}", fast.sent(), slow.sent());
    }

    /// None of its chunks ever come first, so there is no telling from those
    /// that do how slow it is.
    #[test]
    fn a_hopeless_server_is_left_at_once() {
        let body = noise(6_000_000);
        let (hopeless, good) = (serve(body.clone(), Manner::Paced(1000)), serve(body.clone(), Manner::Paced(100_000)));
        let started = Instant::now();
        let got = get(&[&hopeless, &good], Plan { chunk: 10_000, ..CONSOLE }, 0, body.len());
        got.result.unwrap();
        assert!(got.bytes == body);
        // Two seconds on the good one alone, with every connection to it.
        assert!(started.elapsed() < Duration::from_millis(4500), "{:?}", started.elapsed());
        eprintln!("beside a hopeless server: {:?}", started.elapsed());
    }

    /// An answer slow to begin is no sign of a slow connection: ones judged by
    /// the usual wait were dropped, and made again and again.
    #[test]
    fn an_answer_slow_to_begin_does_not_lose_its_connection() {
        let body = noise(2_000_000);
        let server = serve(body.clone(), Manner::Late(100_000, 9, Duration::from_millis(800)));
        let got = get(&[&server], Plan { chunk: 10_000, most: 1, connections: 8, at_most: 8, silence: [Duration::from_secs(5); 2], ..CONSOLE }, 0, body.len());
        got.result.unwrap();
        assert!(got.bytes == body);
        eprintln!("replies slow to begin: {} connections made", server.connections());
        assert!(server.connections() <= 10, "{}", server.connections());
    }

    /// The console's own plan at its own speed, with two good servers and a
    /// slow one, as it met them: how much of what the port can carry is had.
    /// Prints it; run it before and after changing how chunks are shared out.
    #[test]
    #[ignore]
    fn like_the_console() {
        // Its length, how many servers are slow, and how long they keep a
        // request waiting.
        let runs = [(174_000_000, 1, 0.0), (174_000_000, 2, 0.0), (174_000_000, 1, 2.0), (174_000_000, 1, 3.0)].map(|(length, slow, wait)| {
            std::thread::spawn(move || {
                let body = noise(length);
                let port = Port::new(11_500_000.0, slow as u32, Duration::from_secs_f64(wait));
                let servers: Vec<Server> = (0..3).map(|n| serve(body.clone(), Manner::Far(if n < slow { 140_000 } else { 420_000 }, port))).collect();
                let started = Instant::now();
                let plan = Plan { connections: 40, at_most: 40, enough: 0, chunk: 512 << 10, most: 4, window: 160, patience: Duration::from_secs(2), silence: [Duration::from_secs(10), Duration::from_secs(4)], give_up: Duration::from_secs(180) };
                let got = get(&servers.iter().collect::<Vec<_>>(), plan, 0, body.len());
                got.result.unwrap();
                assert!(got.bytes == body);
                let (took, sent) = (started.elapsed().as_secs_f64(), servers.iter().map(Server::sent).sum::<u64>());
                eprintln!("{} MB, {slow} slow, {wait} s wait: {took:.1} s, {:.1} MB/s, {:.0}% sent for nothing", length / 1_000_000, f64::from(length) / took / 1e6, (sent as f64 / f64::from(length) - 1.0) * 100.0);
            })
        });
        for run in runs {
            run.join().unwrap();
        }
        eprintln!("{}", crate::http::take_trace().unwrap_or_default());
    }

    /// Fetches `FLUX_NET_URLS` over `FLUX_NET_CONNECTIONS` for `FLUX_NET_SECONDS`, to be run
    /// in a network made like the console's, and prints how the speed held.
    #[test]
    #[ignore]
    fn through_a_network() {
        let Ok(urls) = std::env::var("FLUX_NET_URLS") else { return };
        let urls: Vec<String> = urls.split(',').map(str::to_string).collect();
        let connections = std::env::var("FLUX_NET_CONNECTIONS").ok().and_then(|n| n.parse().ok()).unwrap_or(40);
        let number = |name: &str, usual: usize| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(usual);
        let plan = Plan { connections, at_most: number("FLUX_NET_MOST", connections), enough: number("FLUX_NET_ENOUGH", 11_400_000) as u64, chunk: 512 << 10, most: 4, window: 160, patience: Duration::from_secs(2), silence: [Duration::from_secs(10), Duration::from_secs(number("FLUX_NET_SILENCE", 4) as u64)], give_up: Duration::from_secs(180) };
        let seconds = std::env::var("FLUX_NET_SECONDS").ok().and_then(|n| n.parse().ok()).unwrap_or(40.0);
        let (started, mut had, mut lots, mut wrote) = (Instant::now(), 0, vec![0; (seconds / 2.0) as usize], 0.0);
        let _ = fetch(&urls, &Credentials::default(), 0, 2_900_000_000, plan, &[], &AtomicBool::new(false), &mut |lot| {
            // No faster than the console's port.
            wrote += lot.len() as f64 / 11.5e6;
            std::thread::sleep(Duration::from_secs_f64((wrote - started.elapsed().as_secs_f64()).max(0.0)));
            Ok(ControlFlow::Continue(()))
        }, &mut |so_far| {
            let now = started.elapsed().as_secs_f64();
            if let Some(lot) = lots.get_mut((now / 2.0) as usize) {
                *lot += so_far.saturating_sub(had);
            }
            had = had.max(so_far);
            now < seconds
        });
        let lots: Vec<String> = lots.iter().map(|lot| format!("{:.1}", *lot as f64 / 2e6)).collect();
        eprintln!("{connections} connections: {:.1} MB/s; each 2 s: {}", had as f64 / started.elapsed().as_secs_f64() / 1e6, lots.join(" "));
        eprintln!("{}", crate::http::take_trace().unwrap_or_default());
    }

    /// How many connections are at work at the end of `seconds`, `rate` being
    /// what comes a second to so many of them and how many of them are silent.
    fn settles(seconds: u64, rate: impl Fn(usize) -> (f64, usize)) -> (usize, u32) {
        let plan = Plan { connections: 16, at_most: 60, enough: 9_500_000, ..SMALL };
        let mut crowd = Crowd::new(plan.connections);
        let (began, mut heard) = (crowd.since, 0.0);
        for tenths in 1..=seconds * 10 {
            let (comes, quiet) = rate(crowd.allowed);
            heard += comes / 10.0;
            crowd.steer(began + Duration::from_millis(tenths * 100), heard as u64, quiet, crowd.allowed, true, &plan);
        }
        (crowd.allowed, crowd.cuts)
    }

    #[test]
    fn as_many_connections_work_as_are_of_use() {
        // Each gets 350 KB/s: enough comes to 26 of them.
        let (most, cuts) = settles(60, |on| (on as f64 * 350e3, 0));
        assert!((26..=28).contains(&most) && cuts == 0, "{most} after {cuts} cuts");
        // Enough comes to those there are.
        assert_eq!(settles(60, |on| (on as f64 * 600e3, 0)), (16, 0));
        // Each gets next to nothing.
        assert_eq!(settles(120, |on| (on as f64 * 50e3, 0)).0, 60);
        // The line takes no more than 5 MB/s, however many there are.
        let (most, _) = settles(60, |on| ((on as f64 * 600e3).min(5e6), 0));
        assert!(most <= 24, "{most}");
    }

    #[test]
    fn a_slow_moment_does_not_add_many_connections() {
        // Each gets 315 KB/s, but what comes goes up and down by a fifth.
        let dice = std::cell::Cell::new(7u32);
        let (most, cuts) = settles(300, |on| {
            dice.set(dice.get().wrapping_mul(1_664_525).wrapping_add(1_013_904_223));
            let luck = 0.8 + 0.4 * f64::from(dice.get() >> 16) / 65536.0;
            ((on as f64 * 315e3).min(9.3e6) * luck, if on > 40 { on / 2 } else { 0 })
        });
        assert!((26..=37).contains(&most) && cuts == 0, "{most} after {cuts} cuts");
    }

    #[test]
    fn they_are_back_soon_after_a_silence() {
        // As on the console: 28 did well for a minute, all fell silent for some
        // seconds, and it took minutes to have as many again.
        for spell in [20, 40, 60] {
            let tenths = std::cell::Cell::new(0);
            let line = |on: usize| {
                tenths.set(tenths.get() + 1);
                if (800..800 + spell).contains(&tenths.get()) { (0.0, on) } else { (on as f64 * 360e3, 0) }
            };
            let (most, cuts) = settles(80 + 14, line);
            assert!((22..=30).contains(&most) && cuts == 1, "{most} after {cuts} cuts");
        }
    }

    #[test]
    fn what_was_too_many_once_is_forgotten_after_a_while() {
        let plan = Plan { connections: 16, at_most: 60, enough: 9_500_000, ..SMALL };
        let mut crowd = Crowd::new(24);
        let began = crowd.since;
        // Several fall silent.
        crowd.steer(began + Duration::from_secs(10), 90_000_000, 12, 24, true, &plan);
        assert_eq!(crowd.ceiling, 24);
        crowd.steer(began + Duration::from_secs(20), 180_000_000, 0, 16, true, &plan);
        assert_eq!(crowd.ceiling, 24);
        // Fewer got more, so only time forgets it.
        crowd.steer(began + Duration::from_secs(10) + SURE, 900_000_000, 0, 16, true, &plan);
        assert_eq!(crowd.ceiling, usize::MAX);
    }

    #[test]
    fn there_are_fewer_once_they_fall_silent() {
        // Above 12 it all goes to pieces, as it did on the console.
        let port = |on: usize| if on > 12 { (2e6, on / 2) } else { (on as f64 * 700e3, 0) };
        let (most, cuts) = settles(30, port);
        assert!((8..=13).contains(&most) && cuts >= 1, "{most} after {cuts} cuts");
        // Without going silent, but getting less together than fewer did.
        let slump = |on: usize| if on > 18 { (4e6, 0) } else { (on as f64 * 500e3, 0) };
        let (most, _) = settles(60, slump);
        assert!((14..=19).contains(&most), "{most}");
    }

    #[test]
    fn one_server_is_enough_when_another_fails() {
        let body = body();
        for manner in [Manner::Refusing, Manner::Deaf, Manner::GoneAfter(100_000)] {
            let (bad, good) = (serve(body.clone(), manner), serve(body.clone(), Manner::Good));
            let got = get(&[&bad, &good], SMALL, 0, body.len());
            got.result.unwrap();
            assert!(got.bytes == body);
        }
    }

    #[test]
    fn says_why_it_cannot() {
        let body = body();
        let failure = |server: &Server| get(&[server], SMALL, 0, body.len()).result.unwrap_err();
        assert!(matches!(failure(&serve(body.clone(), Manner::Deaf)), Failure::Unranged));
        assert!(matches!(failure(&serve(body.clone(), Manner::Refusing)), Failure::Refused(403)));
        // Nothing listening.
        let gone = Server { origin: format!("http://{}", TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()), connections: Arc::default(), sent: Arc::default(), least: Arc::default() };
        assert!(matches!(failure(&gone), Failure::Network(_)));
    }

    #[test]
    fn it_ends_when_told_to_or_when_no_more_is_wanted() {
        let body = body();
        let server = serve(body.clone(), Manner::Good);
        for enough in [false, true] {
            let mut got = Vec::new();
            let stop = AtomicBool::new(false);
            let result = fetch(&[server.url()], &Credentials::default(), 0, body.len() as u64, SMALL, &[], &stop, &mut |chunk| {
                got.extend_from_slice(chunk);
                let done = got.len() >= 50_000;
                stop.store(done && !enough, Ordering::Relaxed);
                Ok(if done && enough { ControlFlow::Break(()) } else { ControlFlow::Continue(()) })
            }, &mut |_| true);
            assert_eq!(result.is_ok(), enough);
            assert_eq!(got.len(), 50_000);
            assert!(got == body[..got.len()]);
        }
    }
}
