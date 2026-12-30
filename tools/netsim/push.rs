// push <buffer bytes> <round trip ms>: a 100 Mbit port with a small buffer, and
// behind it servers that never slow down for lost packets, as the Archive's do
// not: each connection is sent all its window allows. Every address but the
// first of 10.9.0.0/24 is one. It is a TCP of its own (no SACK, one lost packet
// put right each round trip, a timer that doubles), since Linux's own backs off.
//
// WAIT=300 is the milliseconds before each answer, LOSS=0.01 the share of
// packets lost besides, RATE=100 the port's megabits. ORDER=1 has the console
// throw away what comes after a lost packet, so that it is all sent again.
// EVERY=20 OUT=3 loses everything for 3 s in each 20.
//
// The two servers can differ, as the Archive's do. WAIT_MOST=900 makes each
// answer take from WAIT up to that long. WAIT2, WAIT2_MOST and TRIP2 are the
// same and the round trip for the second (10.9.0.3). FROM=40 SILENT=8 has the
// first one's packets all lost for 8 s, 40 s in.
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

extern "C" { fn ioctl(fd: i32, request: u64, ...) -> i32; }

const MSS: u64 = 1460;
const LENGTH: u64 = 8_000_000_000;
type Key = ([u8; 4], [u8; 4], u16, u16);

fn tun(name: &str) -> File {
    let file = File::options().read(true).write(true).open("/dev/net/tun").unwrap();
    let mut request = [0u8; 40];
    request[..name.len()].copy_from_slice(name.as_bytes());
    request[16..18].copy_from_slice(&0x1001u16.to_le_bytes());
    assert!(unsafe { ioctl(file.as_raw_fd(), 0x400454ca, request.as_mut_ptr()) } >= 0);
    file
}

fn sum(parts: &[&[u8]]) -> u16 {
    let mut total = 0u32;
    for part in parts {
        for pair in part.chunks(2) {
            total += u32::from(u16::from_be_bytes([pair[0], *pair.get(1).unwrap_or(&0)]));
        }
    }
    while total >> 16 != 0 { total = (total & 0xffff) + (total >> 16); }
    !(total as u16)
}

/// The port: what does not fit its buffer is gone.
struct Port { free: Instant, rate: f64, buffer: f64, loss: f64, seed: u64, sent: u64, dropped: u64, order: bool, dead: [f64; 2], silent: [f64; 2], begun: Instant, out: Sender<(Instant, Vec<u8>)> }

impl Port {
    fn pass(&mut self, packet: Vec<u8>) -> bool { self.carry(packet, true) }

    /// Takes its time on the port, but is thrown away behind it unless `kept`.
    fn carry(&mut self, packet: Vec<u8>, kept: bool) -> bool {
        let now = Instant::now();
        self.sent += 1;
        self.seed ^= self.seed << 13; self.seed ^= self.seed >> 7; self.seed ^= self.seed << 17;
        self.free = self.free.max(now);
        let queued = (self.free - now).as_secs_f64() * self.rate;
        let dead = self.dead[0] > 0.0 && self.begun.elapsed().as_secs_f64() % self.dead[0] > self.dead[0] - self.dead[1];
        // The first server's way is gone for a while.
        let since = self.begun.elapsed().as_secs_f64();
        let silent = packet[12..16] == [10, 9, 0, 1] && since >= self.silent[0] && since < self.silent[0] + self.silent[1];
        if dead || silent || queued + packet.len() as f64 > self.buffer || ((self.seed >> 11) as f64 / 9007199254740992.0) < self.loss {
            self.dropped += 1;
            return false;
        }
        self.free += Duration::from_secs_f64((packet.len() + 38) as f64 / self.rate);
        if kept { let _ = self.out.send((self.free, packet)); }
        true
    }
}

/// Offsets count from the first byte sent; the sequence number is one more.
struct Conn {
    key: Key, heard: u32, una: u64, next: u64, most: u64, window: u64, scale: u8, cwnd: f64,
    dups: u32, recover: Option<u64>, timer: Option<Instant>, backoff: u32, pace: Instant, trip: Duration,
    end: u64, heads: BTreeMap<u64, Vec<u8>>, asked: Vec<u8>, waiting: VecDeque<(Instant, u64, u64)>,
    /// How far what has come goes with nothing missing, and when it says so of
    /// what it threw away.
    got: u64, thrown: VecDeque<Instant>,
}

impl Conn {
    fn packet(&self, flags: u8, seq: u32, options: &[u8], data: &[u8]) -> Vec<u8> {
        let (here, there, from, to) = (self.key.1, self.key.0, self.key.3, self.key.2);
        let head = 20 + options.len();
        let mut tcp = Vec::with_capacity(head + data.len());
        tcp.extend(from.to_be_bytes()); tcp.extend(to.to_be_bytes());
        tcp.extend(seq.to_be_bytes()); tcp.extend(self.heard.to_be_bytes());
        tcp.extend([(head as u8 / 4) << 4, flags, 0xff, 0xff, 0, 0, 0, 0]);
        tcp.extend(options); tcp.extend(data);
        let length = (tcp.len() as u16).to_be_bytes();
        let check = sum(&[&here, &there, &[0, 6], &length, &tcp]);
        tcp[16..18].copy_from_slice(&check.to_be_bytes());
        let mut ip = vec![0x45, 0]; ip.extend((20 + tcp.len() as u16).to_be_bytes());
        ip.extend([0, 0, 0x40, 0, 64, 6, 0, 0]); ip.extend(here); ip.extend(there);
        let check = sum(&[&ip]); ip[10..12].copy_from_slice(&check.to_be_bytes());
        ip.extend(tcp); ip
    }

    fn segment(&self, at: u64) -> (Vec<u8>, u64) {
        let size = MSS.min(self.end - at);
        let mut data = vec![7u8; size as usize];
        if let Some((start, head)) = self.heads.range(..at + size).next_back() {
            for (i, byte) in head.iter().enumerate() {
                let place = start + i as u64;
                if place >= at && place < at + size { data[(place - at) as usize] = *byte; }
            }
        }
        (self.packet(0x18, 1 + at as u32, &[], &data), size)
    }

    fn rto(&self, trip: Duration) -> Duration { (trip + Duration::from_millis(200)) * (1 << self.backoff.min(6)) }

    fn deliver(&mut self, packet: Vec<u8>, at: u64, size: u64, heard: Instant, port: &mut Port) {
        let kept = !port.order || at <= self.got;
        if port.carry(packet, kept) {
            if at <= self.got { self.got = self.got.max(at + size) } else if !kept { self.thrown.push_back(heard) }
        }
    }

    fn again(&mut self, now: Instant, trip: Duration, port: &mut Port) {
        let (packet, size) = self.segment(self.una);
        self.deliver(packet, self.una, size, now + trip, port);
    }

    fn doubled(&mut self, now: Instant, trip: Duration, port: &mut Port) {
        self.dups += 1;
        if self.dups == 3 && self.recover.is_none() { self.recover = Some(self.next); self.again(now, trip, port); }
    }

    /// Sends what it may now; says when to look again.
    fn work(&mut self, now: Instant, trip: Duration, port: &mut Port) -> Option<Instant> {
        while let Some(&(at, from, to)) = self.waiting.front().filter(|w| w.0 <= now) {
            let _ = at; self.waiting.pop_front();
            let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{to}/{LENGTH}\r\n\r\n", to - from + 1).into_bytes();
            let start = self.end;
            self.end += head.len() as u64 + to - from + 1;
            self.heads.insert(start, head);
        }
        while self.thrown.front().is_some_and(|t| *t <= now) { self.thrown.pop_front(); if self.una < self.most { self.doubled(now, trip, port) } }
        if self.timer.is_some_and(|t| t <= now) {
            self.next = self.una; self.cwnd = 1.0; self.backoff += 1; self.recover = None; self.dups = 0;
            self.timer = Some(now + self.rto(trip)); self.pace = now;
        }
        let allowed = self.window.min((self.cwnd * MSS as f64) as u64);
        let rate = 1.25 * allowed.max(10 * MSS) as f64 / trip.as_secs_f64();
        while self.next < self.end && self.next + MSS.min(self.end - self.next) <= self.una + allowed && self.pace <= now {
            let (packet, size) = self.segment(self.next);
            self.deliver(packet, self.next, size, now + trip, port);
            self.next += size; self.most = self.most.max(self.next);
            self.pace = self.pace.max(now - Duration::from_millis(2)) + Duration::from_secs_f64(size as f64 / rate);
            if self.timer.is_none() { self.timer = Some(now + self.rto(trip)); }
        }
        let paced = (self.next < self.end && self.next + MSS <= self.una + allowed).then_some(self.pace);
        [self.timer, paced, self.waiting.front().map(|w| w.0), self.thrown.front().copied()].into_iter().flatten().min()
    }

    fn acked(&mut self, ack: u32, bare: bool, now: Instant, trip: Duration, port: &mut Port) {
        let gone = ack.wrapping_sub(1 + self.una as u32);
        if gone > 0 && gone < 1 << 30 {
            self.una += u64::from(gone); self.next = self.next.max(self.una);
            self.cwnd = (self.cwnd + gone as f64 / MSS as f64).min(200.0);
            self.backoff = 0; self.dups = 0;
            self.timer = (self.una < self.most).then(|| now + self.rto(trip));
            match self.recover {
                Some(until) if self.una < until => self.again(now, trip, port),
                _ => self.recover = None,
            }
        } else if gone == 0 && bare && self.una < self.most {
            self.doubled(now, trip, port);
        }
    }
}

fn main() {
    let argument = |n: usize| std::env::args().nth(n).unwrap().parse::<f64>().unwrap();
    let setting = |name: &str, usual: f64| std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(usual);
    let trip = Duration::from_secs_f64(argument(2) / 1000.0);
    let wait = setting("WAIT", 300.0);
    // Each server's answers take from and to this long, in ms.
    let waits = [[wait, setting("WAIT_MOST", wait)], [setting("WAIT2", wait), setting("WAIT2_MOST", setting("WAIT2", wait))]];
    let trips = [trip, Duration::from_secs_f64(setting("TRIP2", argument(2)) / 1000.0)];
    let mut dice = 0x2545_f491_4f6c_dd1du64;
    let (mut back, mut from) = { let t = tun("tb"); (t.try_clone().unwrap(), t) };
    let (out, queue) = channel::<(Instant, Vec<u8>)>();
    std::thread::spawn(move || for (at, packet) in queue {
        std::thread::sleep(at.saturating_duration_since(Instant::now()));
        let _ = back.write(&packet);
    });
    let (heard, inbox) = channel::<(Instant, Vec<u8>)>();
    std::thread::spawn(move || { let mut packet = [0; 2000]; loop { let n = from.read(&mut packet).unwrap(); heard.send((Instant::now() + trips[usize::from(n > 19 && packet[19] == 3)], packet[..n].to_vec())).unwrap(); } });
    let mut port = Port { free: Instant::now(), rate: setting("RATE", 100.0) * 1e6 / 8.0, buffer: argument(1), loss: setting("LOSS", 0.0), seed: 88172645463325252, sent: 0, dropped: 0, order: setting("ORDER", 0.0) > 0.0, dead: [setting("EVERY", 0.0), setting("OUT", 0.0)], silent: [setting("FROM", 0.0), setting("SILENT", 0.0)], begun: Instant::now(), out };
    let mut conns: HashMap<Key, Conn> = HashMap::new();
    let (mut coming, mut told) = (VecDeque::new(), Instant::now());
    let mut due = Instant::now();
    loop {
        match inbox.recv_timeout(due.saturating_duration_since(Instant::now()).min(Duration::from_millis(50))) {
            Ok(packet) => { coming.push_back(packet); while let Ok(more) = inbox.try_recv() { coming.push_back(more) } }
            Err(RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
        let now = Instant::now();
        // The nearer server's packets overtake the farther one's.
        while let Some(due) = coming.iter().position(|(at, _)| *at <= now) {
            let p = coming.remove(due).unwrap().1;
            if p.len() < 40 || p[0] >> 4 != 4 || p[9] != 6 { continue }
            let t = &p[(p[0] & 15) as usize * 4..];
            let short = |i: usize| u16::from_be_bytes([t[i], t[i + 1]]);
            let long = |i: usize| u32::from_be_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
            let key: Key = (p[12..16].try_into().unwrap(), p[16..20].try_into().unwrap(), short(0), short(2));
            let (head, flags) = ((t[12] >> 4) as usize * 4, t[13]);
            if flags & 4 != 0 { conns.remove(&key); continue }
            if flags & 2 != 0 {
                let (mut scale, mut i) = (0, 20);
                while i < head { match t[i] { 0 => break, 1 => i += 1, kind => { if kind == 3 { scale = t[i + 2] } i += t[i + 1].max(2) as usize } } }
                let conn = Conn { key, heard: long(4).wrapping_add(1), una: 0, next: 0, most: 0, window: u64::from(short(14)), scale, cwnd: 10.0, dups: 0, recover: None, timer: None, backoff: 0, pace: now, trip: trips[usize::from(p[19] == 3)], end: 0, heads: BTreeMap::new(), asked: Vec::new(), waiting: VecDeque::new(), got: 0, thrown: VecDeque::new() };
                port.pass(conn.packet(0x12, 0, &[2, 4, 5, 0xb4, 1, 3, 3, 0], &[]));
                conns.insert(key, conn);
                continue;
            }
            let Some(conn) = conns.get_mut(&key) else { continue };
            let trip = conn.trip;
            let data = &t[head..];
            let (before, window) = (conn.window, u64::from(short(14)) << conn.scale);
            conn.window = window;
            conn.acked(long(8), data.is_empty() && window == before, now, trip, &mut port);
            if !data.is_empty() && long(4) == conn.heard {
                conn.heard = conn.heard.wrapping_add(data.len() as u32);
                conn.asked.extend(data);
                while let Some(end) = conn.asked.windows(4).position(|w| w == b"\r\n\r\n") {
                    let text = String::from_utf8_lossy(&conn.asked.drain(..end + 4).collect::<Vec<_>>()).to_lowercase();
                    let range = text.lines().find_map(|l| l.strip_prefix("range: bytes=")).and_then(|r| r.split_once('-')).unwrap();
                    dice ^= dice << 13;
                    dice ^= dice >> 7;
                    dice ^= dice << 17;
                    let [least, most] = waits[usize::from(key.1[3] == 3)];
                    let wait = Duration::from_secs_f64((least + (most - least).max(0.0) * (dice % 1000) as f64 / 1000.0) / 1000.0);
                    conn.waiting.push_back((now + wait, range.0.trim().parse().unwrap(), range.1.trim().parse().unwrap_or(LENGTH - 1)));
                }
            }
            if !data.is_empty() { let ack = conn.packet(0x10, 1 + conn.next as u32, &[], &[]); port.pass(ack); }
            if flags & 1 != 0 { let reset = conn.packet(4, 1 + conn.next as u32, &[], &[]); port.pass(reset); conns.remove(&key); }
        }
        due = now + Duration::from_millis(50);
        for conn in conns.values_mut() { if let Some(at) = conn.work(now, conn.trip, &mut port) { due = due.min(at) } }
        if let Some(at) = coming.iter().map(|(at, _)| *at).min() { due = due.min(at) }
        due = due.max(now + Duration::from_micros(300));
        if told.elapsed() > Duration::from_secs(5) {
            eprintln!("  port: {} of {} packets dropped, {} connections", port.dropped, port.sent, conns.len());
            (port.dropped, port.sent, told) = (0, 0, Instant::now());
        }
    }
}
