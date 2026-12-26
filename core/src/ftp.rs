//! An FTP server, so that games and files can be sent to the console.
//!
//! Above all it must not damage what is on the drives:
//!
//! - Bytes are stored as they arrive. ASCII mode is accepted and ignored, for
//!   turning line endings about is how an executable gets ruined.
//! - An upload is written to a file of its own, and takes the place of the one
//!   named only once it has all arrived, is on the drive, and is the length it
//!   should be. One that is cut short leaves what was there as it was.
//! - An upload is never carried on from part of the way. What was cut short is
//!   not kept, so the client's idea of where it had got to could only be of the
//!   old file, and the two spliced together would be neither.
//! - A name the drive cannot keep is refused, never shortened or altered.
//! - A rename never lands on something that is already there.

use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The only name that may log in.
pub const USER: &str = "xboxftp";
/// What the password is until it is changed.
pub const PASSWORD: &str = "xboxftp";
/// The port FTP clients try first.
pub const PORT: u16 = 21;

/// How much of a file is in hand at once.
const PIECE: usize = 256 << 10;
const CLIENTS: usize = 8;
/// How long a client may say nothing.
const IDLE: Duration = Duration::from_secs(600);
/// How long a transfer may stand still, or a data connection take to be made.
const STALL: Duration = Duration::from_secs(60);
const CONNECT: Duration = Duration::from_secs(20);
/// The longest line a client may send.
const LINE: usize = 4096;
/// The ports data is moved over, used in turn.
const DATA_PORTS: std::ops::Range<u16> = 50000..50064;

/// What the server and the dashboard both see.
struct Shared {
    password: Mutex<String>,
    /// The drives, each under the name it has at the top of the server.
    drives: Mutex<Vec<(String, PathBuf)>>,
    stop: AtomicBool,
    clients: AtomicUsize,
    transfers: AtomicUsize,
    sessions: AtomicUsize,
    port: AtomicU16,
    notes: Mutex<Vec<String>>,
    /// The console's address, for a socket that cannot say its own.
    address: Option<Ipv4Addr>,
}

impl Shared {
    fn note(&self, line: String) {
        if let Ok(mut notes) = self.notes.lock() {
            // Nobody reading must not let them grow without end.
            if notes.len() < 200 {
                notes.push(line);
            }
        }
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Counts something for as long as it is held.
struct Counted<'a>(&'a AtomicUsize);

impl<'a> Counted<'a> {
    fn new(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(count)
    }
}

impl Drop for Counted<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The server, which runs until this is dropped.
pub struct Server {
    shared: Arc<Shared>,
    port: u16,
    listening: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens on `port`. `worker` is called first on each of its threads.
    pub fn start(port: u16, password: &str, drives: Vec<(String, PathBuf)>, address: Option<Ipv4Addr>, worker: fn()) -> io::Result<Self> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr().map_or(port, |a| if a.port() == 0 { port } else { a.port() });
        let shared = Arc::new(Shared {
            password: Mutex::new(password.to_string()),
            drives: Mutex::new(drives),
            stop: AtomicBool::new(false),
            clients: AtomicUsize::new(0),
            transfers: AtomicUsize::new(0),
            sessions: AtomicUsize::new(0),
            port: AtomicU16::new(DATA_PORTS.start),
            notes: Mutex::new(Vec::new()),
            address,
        });
        let theirs = shared.clone();
        let listening = std::thread::Builder::new().stack_size(128 << 10).spawn(move || {
            worker();
            accept(&listener, &theirs, worker);
        })?;
        Ok(Self { shared, port, listening: Some(listening) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set_password(&self, password: &str) {
        if let Ok(mut held) = self.shared.password.lock() {
            *held = password.to_string();
        }
    }

    pub fn set_drives(&self, drives: Vec<(String, PathBuf)>) {
        if let Ok(mut held) = self.shared.drives.lock() {
            *held = drives;
        }
    }

    /// Whether a file is on its way in or out.
    pub fn transferring(&self) -> bool {
        self.shared.transfers.load(Ordering::SeqCst) > 0
    }

    /// What has happened since this was last asked.
    pub fn notes(&self) -> Vec<String> {
        self.shared.notes.lock().map(|mut notes| std::mem::take(&mut *notes)).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // The port is free once this returns.
        if let Some(listening) = self.listening.take() {
            let _ = listening.join();
        }
    }
}

/// The name a drive has at the top of the server, as other dashboards' servers
/// call them.
pub fn drive_name(volume: &str) -> Option<String> {
    Some(match volume {
        "Hard drive" => "Hdd1".into(),
        "USB 1" => "Usb0".into(),
        "USB 2" => "Usb1".into(),
        "USB 3" => "Usb2".into(),
        "Memory unit" => "Mu0".into(),
        // A folder on one of the others.
        "Dashboard folder" => return None,
        other => other.replace(' ', ""),
    })
}

fn accept(listener: &TcpListener, shared: &Arc<Shared>, worker: fn()) {
    while !shared.stopped() {
        match listener.accept() {
            Ok((control, from)) => {
                if shared.clients.load(Ordering::SeqCst) >= CLIENTS {
                    let _ = (&control).write_all(b"421 Too many connections\r\n");
                    continue;
                }
                shared.clients.fetch_add(1, Ordering::SeqCst);
                let theirs = shared.clone();
                let started = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
                    worker();
                    theirs.note(format!("ftp: {} connected", from.ip()));
                    match Session::new(&theirs, control, from) {
                        Ok(mut session) => session.run(),
                        Err(error) => theirs.note(format!("ftp: the connection could not be set up: {error}")),
                    }
                    theirs.clients.fetch_sub(1, Ordering::SeqCst);
                });
                if started.is_err() {
                    shared.clients.fetch_sub(1, Ordering::SeqCst);
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn timed_out(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

/// How data is to be moved next.
enum Data {
    Unset,
    /// The client connects to us.
    Listening(TcpListener),
    /// We connect to the client.
    Connect(SocketAddr),
}

struct Session<'a> {
    shared: &'a Shared,
    control: TcpStream,
    peer: SocketAddr,
    /// What has been read from the client and not yet taken as a line.
    pending: Vec<u8>,
    id: usize,
    user: bool,
    known: bool,
    failures: u32,
    /// The folder the client is in: nothing at all is the list of drives.
    at: Vec<String>,
    data: Data,
    /// Where the next transfer starts, from `REST`.
    rest: u64,
    /// How long the next upload says it is, from `ALLO`.
    expected: Option<u64>,
    renaming: Option<PathBuf>,
}

/// Why an upload did not take its place.
struct Refused(u16, String);

fn refused(code: u16) -> impl Fn(io::Error) -> Refused {
    move |error| Refused(code, error.to_string())
}

impl<'a> Session<'a> {
    fn new(shared: &'a Shared, control: TcpStream, peer: SocketAddr) -> io::Result<Self> {
        // Accepted from a listener that does not wait, it may not either.
        control.set_nonblocking(false)?;
        // Where there are no timeouts, a read waits for as long as it takes:
        // the server works, but cannot tell a client that has stopped talking.
        let _ = control.set_read_timeout(Some(Duration::from_secs(1)));
        let _ = control.set_write_timeout(Some(STALL));
        let id = shared.sessions.fetch_add(1, Ordering::SeqCst);
        Ok(Self { shared, control, peer, pending: Vec::new(), id, user: false, known: false, failures: 0, at: Vec::new(), data: Data::Unset, rest: 0, expected: None, renaming: None })
    }

    fn reply(&mut self, code: u16, text: &str) -> io::Result<()> {
        self.control.write_all(format!("{code} {text}\r\n").as_bytes())
    }

    /// The next line from the client, or `None` once it is time to go.
    fn line(&mut self) -> Option<Vec<u8>> {
        let since = Instant::now();
        loop {
            if let Some(end) = self.pending.iter().position(|&b| b == b'\n') {
                let mut line: Vec<u8> = self.pending.drain(..=end).collect();
                while matches!(line.last(), Some(b'\r' | b'\n')) {
                    line.pop();
                }
                // Telnet's signals, which come ahead of `ABOR`.
                let start = line.iter().position(|&b| b < 0xf0).unwrap_or(line.len());
                line.drain(..start);
                return Some(line);
            }
            if self.pending.len() > LINE || self.shared.stopped() {
                return None;
            }
            let mut piece = [0; 512];
            match self.control.read(&mut piece) {
                Ok(0) => return None,
                Ok(read) => self.pending.extend_from_slice(&piece[..read]),
                Err(error) if timed_out(&error) => {
                    if since.elapsed() > IDLE {
                        let _ = self.reply(421, "Nothing heard for too long");
                        return None;
                    }
                }
                Err(error) => {
                    self.shared.note(format!("ftp: reading from {} failed: {error} ({:?})", self.peer.ip(), error.kind()));
                    return None;
                }
            }
        }
    }

    fn run(&mut self) {
        if self.reply(220, "Flux FTP server").is_err() {
            return;
        }
        while let Some(line) = self.line() {
            // A name that cannot be read exactly is not one to guess at.
            let Ok(line) = String::from_utf8(line) else {
                if self.reply(501, "Names must be UTF-8").is_err() {
                    return;
                }
                continue;
            };
            let (command, argument) = line.split_once(' ').unwrap_or((&line, ""));
            if !self.obey(&command.to_ascii_uppercase(), argument).unwrap_or(false) {
                return;
            }
        }
    }

    /// Carries out one command. False ends the session.
    fn obey(&mut self, command: &str, argument: &str) -> io::Result<bool> {
        match command {
            "USER" => {
                (self.user, self.known) = (argument == USER, false);
                self.reply(331, "Password, please")?;
            }
            "PASS" => {
                let right = self.shared.password.lock().is_ok_and(|password| *password == argument);
                if self.user && right {
                    self.known = true;
                    self.reply(230, "Logged in")?;
                } else {
                    // Guessing is made slow.
                    std::thread::sleep(Duration::from_secs(1));
                    self.failures += 1;
                    self.shared.note(format!("ftp: {} gave a wrong name or password", self.peer.ip()));
                    self.reply(530, "Wrong name or password")?;
                    return Ok(self.failures < 3);
                }
            }
            "QUIT" => {
                self.reply(221, "Goodbye")?;
                return Ok(false);
            }
            "SYST" => self.reply(215, "UNIX Type: L8")?,
            "FEAT" => self.control.write_all(b"211-Features:\r\n SIZE\r\n MDTM\r\n REST STREAM\r\n MLST type*;size*;modify*;\r\n UTF8\r\n EPSV\r\n211 End\r\n")?,
            "OPTS" | "CLNT" | "NOOP" => self.reply(200, "OK")?,
            _ if !self.known => self.reply(530, "Log in first")?,
            // Whatever the type asked for, bytes go as they are.
            "TYPE" | "MODE" | "STRU" => self.reply(200, "OK")?,
            "PWD" | "XPWD" => {
                let text = format!("\"/{}\" is here", self.at.join("/").replace('"', "\"\""));
                self.reply(257, &text)?;
            }
            "CWD" | "XCWD" | "CDUP" | "XCUP" => {
                let argument = if command.ends_with("UP") || command == "CDUP" { ".." } else { argument };
                match self.parts(argument) {
                    Some(parts) if parts.is_empty() || self.real(&parts).is_some_and(|path| path.is_dir()) => {
                        self.at = parts;
                        self.reply(250, "OK")?;
                    }
                    _ => self.reply(550, "No such folder")?,
                }
            }
            "PASV" | "EPSV" => self.passive(command == "EPSV")?,
            "PORT" => self.port(argument)?,
            "LIST" | "NLST" | "MLSD" => self.list(command, argument)?,
            "MLST" => {
                let parts = self.parts(argument);
                let found = parts.as_ref().and_then(|parts| self.real(parts)).and_then(|path| fs::metadata(path).ok());
                match (parts, found) {
                    (Some(parts), Some(found)) => {
                        let line = format!("250-Listing\r\n {} /{}\r\n250 End\r\n", facts(&found), parts.join("/"));
                        self.control.write_all(line.as_bytes())?;
                    }
                    _ => self.reply(550, "No such file")?,
                }
            }
            "SIZE" => match self.found(argument).filter(|found| found.is_file()) {
                Some(found) => self.reply(213, &found.len().to_string())?,
                None => self.reply(550, "No such file")?,
            },
            "MDTM" => match self.found(argument).and_then(|found| found.modified().ok()) {
                Some(when) => {
                    let text = stamp(when);
                    self.reply(213, &text)?;
                }
                None => self.reply(550, "No such file")?,
            },
            "REST" => match argument.parse() {
                Ok(at) => {
                    self.rest = at;
                    self.reply(350, "Will start there")?;
                }
                Err(_) => self.reply(501, "Not a place in a file")?,
            },
            "ALLO" => {
                self.expected = argument.split_whitespace().next().and_then(|n| n.parse().ok());
                self.reply(200, "OK")?;
            }
            "RETR" => self.send(argument)?,
            "STOR" => self.receive(argument, false)?,
            // The same as `STOR`, where there is nothing yet to add to.
            "APPE" => self.receive(argument, true)?,
            "ABOR" => self.reply(226, "Nothing left to stop")?,
            "DELE" => match self.changeable(argument) {
                Some(path) => match fs::remove_file(&path) {
                    Ok(()) => {
                        self.shared.note(format!("ftp: deleted {}", path.display()));
                        self.reply(250, "Deleted")?;
                    }
                    Err(error) => self.reply(550, &error.to_string())?,
                },
                None => self.reply(550, "That cannot be deleted")?,
            },
            // An empty folder only: clients empty one before removing it.
            "RMD" | "XRMD" => match self.changeable(argument) {
                Some(path) => match fs::remove_dir(&path) {
                    Ok(()) => self.reply(250, "Removed")?,
                    Err(error) => self.reply(550, &error.to_string())?,
                },
                None => self.reply(550, "That cannot be removed")?,
            },
            "MKD" | "XMKD" => match self.changeable(argument) {
                Some(path) => match fs::create_dir(&path) {
                    Ok(()) => self.reply(257, "Made")?,
                    Err(error) => self.reply(550, &error.to_string())?,
                },
                None => self.reply(553, "The drive cannot keep that name")?,
            },
            "RNFR" => {
                self.renaming = self.changeable(argument).filter(|path| path.exists());
                match self.renaming {
                    Some(_) => self.reply(350, "What to?")?,
                    None => self.reply(550, "No such file")?,
                }
            }
            "RNTO" => match (self.renaming.take(), self.changeable(argument)) {
                (Some(from), Some(to)) => {
                    // Changing only the capitals of a name finds itself there.
                    let same = from.to_string_lossy().eq_ignore_ascii_case(&to.to_string_lossy());
                    if !same && to.exists() {
                        self.reply(550, "Something already has that name")?;
                    } else {
                        match fs::rename(&from, &to) {
                            Ok(()) => {
                                self.shared.note(format!("ftp: renamed {} to {}", from.display(), to.display()));
                                self.reply(250, "Renamed")?;
                            }
                            Err(error) => self.reply(550, &error.to_string())?,
                        }
                    }
                }
                (None, _) => self.reply(503, "Say what to rename first")?,
                (_, None) => self.reply(553, "The drive cannot keep that name")?,
            },
            _ => self.reply(502, "Not something this server does")?,
        }
        Ok(true)
    }

    /// `argument` as the folders and name it leads to from where the client
    /// is, or `None` if it holds what no drive can.
    fn parts(&self, argument: &str) -> Option<Vec<String>> {
        let from_top = argument.starts_with(['/', '\\']);
        let mut parts = if from_top { Vec::new() } else { self.at.clone() };
        for part in argument.split(['/', '\\']) {
            match part {
                "" | "." => {}
                ".." => {
                    parts.pop();
                }
                _ if part.chars().any(|c| c.is_control() || ":*?\"<>|".contains(c)) => return None,
                _ => parts.push(part.to_string()),
            }
        }
        Some(parts)
    }

    /// Where on the drives `parts` is. `None` for the top, or a drive that is
    /// not there.
    fn real(&self, parts: &[String]) -> Option<PathBuf> {
        let (drive, rest) = parts.split_first()?;
        let drives = self.shared.drives.lock().ok()?;
        let (_, root) = drives.iter().find(|(name, _)| name.eq_ignore_ascii_case(drive))?;
        Some(rest.iter().fold(root.clone(), |path, part| path.join(part)))
    }

    fn found(&self, argument: &str) -> Option<fs::Metadata> {
        fs::metadata(self.real(&self.parts(argument)?)?).ok()
    }

    /// The path `argument` names, if it may be written, renamed or removed:
    /// not the top, nor a drive itself.
    fn changeable(&self, argument: &str) -> Option<PathBuf> {
        let parts = self.parts(argument)?;
        (parts.len() > 1).then(|| self.real(&parts))?
    }

    fn passive(&mut self, extended: bool) -> io::Result<()> {
        let span = DATA_PORTS.end - DATA_PORTS.start;
        // One just used may not be free yet: the next, then.
        let listener = (0..span).find_map(|_| {
            let turn = self.shared.port.fetch_add(1, Ordering::SeqCst);
            let port = DATA_PORTS.start + (turn - DATA_PORTS.start) % span;
            TcpListener::bind(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port)).ok().map(|l| (l, port))
        });
        let Some((listener, port)) = listener else {
            return self.reply(425, "No port is free");
        };
        listener.set_nonblocking(true)?;
        self.data = Data::Listening(listener);
        if extended {
            return self.reply(229, &format!("Entering extended passive mode (|||{port}|)"));
        }
        let own = match self.control.local_addr() {
            Ok(SocketAddr::V4(a)) if !a.ip().is_unspecified() => Some(*a.ip()),
            _ => self.shared.address,
        };
        let Some(ip) = own else {
            return self.reply(425, "The console does not know its address");
        };
        let [a, b, c, d] = ip.octets();
        self.reply(227, &format!("Entering Passive Mode ({a},{b},{c},{d},{},{})", port >> 8, port & 0xff))
    }

    fn port(&mut self, argument: &str) -> io::Result<()> {
        let numbers: Vec<u8> = argument.split(',').filter_map(|n| n.trim().parse().ok()).collect();
        match numbers[..] {
            // Only back to whoever is asking.
            [a, b, c, d, high, low] if std::net::IpAddr::V4(Ipv4Addr::new(a, b, c, d)) == self.peer.ip() => {
                let port = u16::from(high) << 8 | u16::from(low);
                self.data = Data::Connect(SocketAddr::from((Ipv4Addr::new(a, b, c, d), port)));
                self.reply(200, "OK")
            }
            _ => self.reply(501, "Not an address to connect to"),
        }
    }

    /// The connection data is to go over.
    fn connect(&mut self) -> io::Result<TcpStream> {
        let stream = match std::mem::replace(&mut self.data, Data::Unset) {
            Data::Unset => return Err(io::Error::other("no data connection was arranged")),
            Data::Connect(to) => TcpStream::connect_timeout(&to, CONNECT)?,
            Data::Listening(listener) => {
                let since = Instant::now();
                loop {
                    match listener.accept() {
                        Ok((stream, from)) if from.ip() == self.peer.ip() => break stream,
                        Ok(_) => {}
                        // Nobody yet, whatever way that is said.
                        Err(_) => std::thread::sleep(Duration::from_millis(5)),
                    }
                    if since.elapsed() > CONNECT || self.shared.stopped() {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
            }
        };
        stream.set_nonblocking(false)?;
        let _ = stream.set_read_timeout(Some(STALL));
        let _ = stream.set_write_timeout(Some(STALL));
        Ok(stream)
    }

    /// Ends a connection we have sent on, once the other end has it all.
    fn finish(mut stream: TcpStream) {
        let _ = stream.shutdown(Shutdown::Write);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let mut rest = [0; 256];
        while stream.read(&mut rest).is_ok_and(|read| read > 0) {}
    }

    fn list(&mut self, command: &str, argument: &str) -> io::Result<()> {
        // `LIST -a` and the like: the options are not a name.
        let mut argument = argument;
        while argument.starts_with('-') {
            argument = argument.split_once(' ').map_or("", |(_, rest)| rest);
        }
        let Some(parts) = self.parts(argument) else {
            return self.reply(550, "No such folder");
        };
        let mut entries: Vec<(String, Option<fs::Metadata>)> = if parts.is_empty() {
            let drives = self.shared.drives.lock().map(|d| d.clone()).unwrap_or_default();
            drives.into_iter().map(|(name, _)| (name, None)).collect()
        } else {
            match self.real(&parts).map(|path| fs::read_dir(path)) {
                Some(Ok(listed)) => {
                    // A folder is listed whole or not at all.
                    match listed.map(|entry| entry.map(|e| (e.file_name().to_string_lossy().into_owned(), e.metadata().ok()))).collect() {
                        Ok(entries) => entries,
                        Err(error) => return self.reply(451, &error.to_string()),
                    }
                }
                _ => return self.reply(550, "No such folder"),
            }
        };
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        let now = date(SystemTime::now()).0;
        let mut text = String::new();
        for (name, found) in &entries {
            let line = match command {
                "NLST" => name.clone(),
                "MLSD" => match found {
                    Some(found) => format!("{} {name}", facts(found)),
                    None => format!("type=dir; {name}"),
                },
                _ => unix_line(name, found.as_ref(), now),
            };
            text.push_str(&line);
            text.push_str("\r\n");
        }
        self.reply(150, "Here it comes")?;
        match self.connect() {
            Ok(mut data) => match data.write_all(text.as_bytes()) {
                Ok(()) => {
                    Self::finish(data);
                    self.reply(226, "Done")
                }
                Err(error) => self.reply(426, &error.to_string()),
            },
            Err(error) => self.reply(425, &error.to_string()),
        }
    }

    fn send(&mut self, argument: &str) -> io::Result<()> {
        let from = std::mem::take(&mut self.rest);
        let path = self.changeable(argument);
        let opened = path.as_ref().and_then(|path| {
            let mut file = File::open(path).ok()?;
            let length = file.metadata().ok().filter(fs::Metadata::is_file)?.len();
            file.seek(SeekFrom::Start(from)).ok()?;
            (from <= length).then_some((file, length - from))
        });
        let Some((mut file, length)) = opened else {
            return self.reply(550, "No such file");
        };
        self.reply(150, "Here it comes")?;
        let shared = self.shared;
        let _busy = Counted::new(&shared.transfers);
        let mut data = match self.connect() {
            Ok(data) => data,
            Err(error) => return self.reply(425, &error.to_string()),
        };
        let mut piece = vec![0; PIECE];
        let mut sent = 0;
        let outcome: io::Result<()> = loop {
            if shared.stopped() {
                break Err(io::Error::other("the server is stopping"));
            }
            match file.read(&mut piece) {
                Ok(0) => break Ok(()),
                Ok(read) => match data.write_all(&piece[..read]) {
                    Ok(()) => sent += read as u64,
                    Err(error) => break Err(error),
                },
                Err(error) => break Err(error),
            }
        };
        match outcome {
            Ok(()) if sent == length => {
                Self::finish(data);
                self.reply(226, "Sent")
            }
            Ok(()) => self.reply(451, "The file changed while it was being sent"),
            Err(error) => self.reply(426, &error.to_string()),
        }
    }

    /// Whether the client has gone, or said to stop: then what looked like the
    /// end of its file was not.
    fn given_up(&mut self) -> bool {
        // A moment for word of it to arrive.
        std::thread::sleep(Duration::from_millis(30));
        if self.control.set_nonblocking(true).is_err() {
            return true;
        }
        let mut waiting = [0; 64];
        let gone = match self.control.read(&mut waiting) {
            Ok(0) => true,
            // Kept, to be obeyed in its turn.
            Ok(read) => {
                self.pending.extend_from_slice(&waiting[..read]);
                false
            }
            // Only what clearly says the connection is lost: "nothing yet" is
            // not reported the same way everywhere.
            Err(error) => matches!(error.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::ConnectionAborted | io::ErrorKind::NotConnected | io::ErrorKind::BrokenPipe),
        };
        if self.control.set_nonblocking(false).is_err() {
            return true;
        }
        gone || self.pending.windows(4).any(|w| w.eq_ignore_ascii_case(b"ABOR"))
    }

    fn receive(&mut self, argument: &str, append: bool) -> io::Result<()> {
        let from = std::mem::take(&mut self.rest);
        let expected = self.expected.take();
        let Some(target) = self.changeable(argument) else {
            return self.reply(553, "The drive cannot keep that name");
        };
        let Some(folder) = target.parent().filter(|folder| folder.is_dir()) else {
            return self.reply(550, "No such folder");
        };
        if target.is_dir() {
            return self.reply(553, "That is a folder");
        }
        if from > 0 || (append && target.exists()) {
            return self.reply(554, "Uploads cannot be resumed: send the whole file");
        }
        // Found out now rather than after it has all been sent.
        if !target.exists() {
            match File::create_new(&target) {
                Ok(_) => fs::remove_file(&target)?,
                Err(_) => return self.reply(553, "The drive cannot keep that name"),
            }
        }
        // Short, so that the drive can keep it whatever the file is called.
        let part = folder.join(format!("~ftp{:04}.tmp", self.id % 10000));
        let shared = self.shared;
        let _busy = Counted::new(&shared.transfers);
        match self.take(&target, &part, expected) {
            Ok(length) => {
                shared.note(format!("ftp: received {} ({length} bytes)", target.display()));
                self.reply(226, "Stored")
            }
            Err(Refused(code, why)) => {
                let _ = fs::remove_file(&part);
                shared.note(format!("ftp: {} was not stored: {why}", target.display()));
                self.reply(code, &why)
            }
        }
    }

    /// Takes an upload into `part` and, if all of it came, puts it in
    /// `target`'s place. Its length.
    fn take(&mut self, target: &Path, part: &Path, expected: Option<u64>) -> Result<u64, Refused> {
        let mut file = File::create(part).map_err(refused(553))?;
        let mut piece = vec![0; PIECE];
        self.reply(150, "Send it").map_err(refused(426))?;
        let mut data = self.connect().map_err(refused(425))?;
        let mut arrived = 0;
        let mut ended = false;
        while !ended {
            if self.shared.stopped() {
                return Err(Refused(426, "The server is stopping".into()));
            }
            // A full piece at a time: the drives are slow at small ones.
            let mut held = 0;
            while held < piece.len() {
                match data.read(&mut piece[held..]) {
                    Ok(0) => {
                        ended = true;
                        break;
                    }
                    Ok(read) => held += read,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(refused(426)(error)),
                }
            }
            file.write_all(&piece[..held]).map_err(refused(452))?;
            arrived += held as u64;
        }
        drop(data);
        if self.given_up() {
            return Err(Refused(426, "Stopped before the end".into()));
        }
        if expected.is_some_and(|expected| expected != arrived) {
            return Err(Refused(451, "Not all of it arrived".into()));
        }
        // It is on the drive, all of it, before the old one goes.
        file.sync_all().map_err(refused(452))?;
        drop(file);
        if fs::metadata(part).map_err(refused(451))?.len() != arrived {
            return Err(Refused(451, "What was written is the wrong length".into()));
        }
        replace(part, target).map_err(refused(451))?;
        Ok(arrived)
    }
}

/// Gives `target` the contents of `part`. The old contents are kept until the
/// new are in place.
fn replace(part: &Path, target: &Path) -> io::Result<()> {
    if !target.exists() {
        return fs::rename(part, target);
    }
    let old = part.with_extension("old");
    fs::rename(target, &old)?;
    if let Err(error) = fs::rename(part, target) {
        fs::rename(&old, target)?;
        return Err(error);
    }
    // The new one is in place: failing to tidy up is no failure.
    let _ = fs::remove_file(old);
    Ok(())
}

/// The year, month, day, hour, minute and second of `when`, in UTC.
fn date(when: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let seconds = when.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let (day, second) = (seconds.div_euclid(86400), seconds.rem_euclid(86400) as u32);
    // Days to a date, by eras of 400 years that start in March.
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let of_era = z.rem_euclid(146_097);
    let year_of_era = (of_era - of_era / 1460 + of_era / 36524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let m = (5 * of_year + 2) / 153;
    let month = if m < 10 { m + 3 } else { m - 9 } as u32;
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, (of_year - (153 * m + 2) / 5 + 1) as u32, second / 3600, second / 60 % 60, second % 60)
}

/// `when` as `MDTM` and `MLSD` write it.
fn stamp(when: SystemTime) -> String {
    let (y, mo, d, h, mi, s) = date(when);
    format!("{y:04}{mo:02}{d:02}{h:02}{mi:02}{s:02}")
}

fn facts(found: &fs::Metadata) -> String {
    let when = found.modified().map(|m| format!("modify={};", stamp(m))).unwrap_or_default();
    if found.is_dir() { format!("type=dir;{when}") } else { format!("type=file;size={};{when}", found.len()) }
}

/// A line of `LIST`, as `ls -l` writes one.
fn unix_line(name: &str, found: Option<&fs::Metadata>, this_year: i64) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let folder = found.is_none_or(fs::Metadata::is_dir);
    let length = found.filter(|_| !folder).map_or(0, fs::Metadata::len);
    let (year, month, day, hour, minute, _) = date(found.and_then(|f| f.modified().ok()).unwrap_or(UNIX_EPOCH));
    let month = MONTHS[(month.clamp(1, 12) - 1) as usize];
    let time = if year == this_year { format!("{hour:02}:{minute:02}") } else { format!(" {year}") };
    let kind = if folder { "drwxr-xr-x" } else { "-rw-r--r--" };
    format!("{kind} 1 xbox xbox {length:>13} {month} {day:>2} {time} {name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};

    struct Client {
        control: BufReader<TcpStream>,
    }

    impl Client {
        fn new(port: u16) -> Self {
            let mut client = Self { control: BufReader::new(TcpStream::connect(("127.0.0.1", port)).unwrap()) };
            assert!(client.answer().starts_with("220"));
            client
        }

        fn answer(&mut self) -> String {
            let mut line = String::new();
            self.control.read_line(&mut line).unwrap();
            line.trim_end().to_string()
        }

        fn say(&mut self, command: &str) -> String {
            self.control.get_mut().write_all(format!("{command}\r\n").as_bytes()).unwrap();
            self.answer()
        }

        fn login(port: u16) -> Self {
            let mut client = Self::new(port);
            client.say("USER xboxftp");
            assert!(client.say("PASS secret").starts_with("230"));
            client
        }

        fn data(&mut self) -> TcpStream {
            let answer = self.say("EPSV");
            let port: u16 = answer.split('|').nth(3).unwrap().parse().unwrap();
            TcpStream::connect(("127.0.0.1", port)).unwrap()
        }

        fn upload(&mut self, command: &str, bytes: &[u8]) -> String {
            let mut data = self.data();
            assert!(self.say(command).starts_with("150"));
            data.write_all(bytes).unwrap();
            drop(data);
            self.answer()
        }

        fn download(&mut self, command: &str) -> Vec<u8> {
            let mut data = self.data();
            assert!(self.say(command).starts_with("150"), "{command}");
            let mut bytes = Vec::new();
            data.read_to_end(&mut bytes).unwrap();
            drop(data);
            assert!(self.answer().starts_with("226"));
            bytes
        }
    }

    fn serve(name: &str) -> (Server, PathBuf) {
        let root = std::env::temp_dir().join(format!("flux-ftp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("hdd")).unwrap();
        let server = Server::start(0, "secret", vec![("Hdd1".into(), root.join("hdd"))], Some(Ipv4Addr::LOCALHOST), || {}).unwrap();
        (server, root)
    }

    /// Bytes that any change to line endings would spoil.
    fn awkward(length: usize) -> Vec<u8> {
        (0..length).map(|i| b"\r\n\0\xff\n\r\x1a."[i * 7 % 8] ^ (i / 251) as u8).collect()
    }

    #[test]
    fn keeps_every_byte_and_nothing_cut_short() {
        let (server, root) = serve("bytes");
        let mut client = Client::login(server.port());
        client.say("TYPE A");
        let target = root.join("hdd/file.bin");
        for length in [0, 1, PIECE - 1, PIECE, PIECE + 1, 3 * PIECE + 77] {
            let bytes = awkward(length);
            assert!(client.upload("STOR /Hdd1/file.bin", &bytes).starts_with("226"));
            assert_eq!(fs::read(&target).unwrap(), bytes);
            assert_eq!(client.download("RETR /Hdd1/file.bin"), bytes);
        }
        let good = fs::read(&target).unwrap();
        // A length promised and not met.
        client.say("ALLO 100");
        assert!(client.upload("STOR /Hdd1/file.bin", &awkward(60)).starts_with("451"));
        // Told to stop.
        let mut data = client.data();
        assert!(client.say("STOR /Hdd1/file.bin").starts_with("150"));
        data.write_all(&awkward(500)).unwrap();
        client.control.get_mut().write_all(b"ABOR\r\n").unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(data);
        assert!(client.answer().starts_with("426"));
        client.answer();
        // Gone in the middle of it.
        let mut leaving = Client::login(server.port());
        let mut data = leaving.data();
        assert!(leaving.say("STOR /Hdd1/file.bin").starts_with("150"));
        data.write_all(&awkward(500)).unwrap();
        leaving.control.get_ref().shutdown(Shutdown::Both).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(data);
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(fs::read(&target).unwrap(), good);
        assert_eq!(fs::read_dir(root.join("hdd")).unwrap().count(), 1, "nothing left behind");
        // Never carried on: what would be spliced onto is the old file.
        client.say("REST 100");
        assert!(client.say("STOR /Hdd1/file.bin").starts_with("554"));
        assert!(client.say("APPE /Hdd1/file.bin").starts_with("554"));
        assert_eq!(fs::read(&target).unwrap(), good);
        assert!(client.upload("APPE /Hdd1/new.bin", b"new").starts_with("226"));
        assert!(client.say(&format!("STOR /Hdd1/{}", "n".repeat(300))).starts_with("553"));
        // Downloads can be.
        client.say(&format!("REST {}", good.len() - 4));
        assert_eq!(client.download("RETR /Hdd1/file.bin"), &good[good.len() - 4..]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn stays_on_the_drives_and_wants_the_password() {
        let (server, root) = serve("walls");
        fs::write(root.join("outside"), "secret").unwrap();
        let mut stranger = Client::new(server.port());
        assert!(stranger.say("LIST").starts_with("530"));
        stranger.say("USER xboxftp");
        assert!(stranger.say("PASS xboxftp").starts_with("530"));

        let mut client = Client::login(server.port());
        assert_eq!(client.download("NLST /"), b"Hdd1\r\n");
        for command in ["SIZE /Hdd1/../../outside", "SIZE ../outside", "DELE /Hdd1/../outside", "DELE /Hdd1", "RMD /", "MKD /New"] {
            assert!(client.say(command).starts_with('5'), "{command}");
        }
        assert!(root.join("outside").exists() && root.join("hdd").exists());
        assert!(client.say("CWD hdd1").starts_with("250"));
        assert!(client.say("MKD Games").starts_with("257"));
        assert!(client.say("MKD a:b").starts_with("553"));
        assert!(client.upload("STOR Games/one", b"1").starts_with("226"));
        assert!(client.upload("STOR Games/two", b"2").starts_with("226"));
        // Never onto something else.
        client.say("RNFR Games/one");
        assert!(client.say("RNTO Games/two").starts_with("550"));
        client.say("RNFR Games/one");
        assert!(client.say("RNTO Games/three").starts_with("250"));
        assert_eq!(client.download("NLST Games"), b"three\r\ntwo\r\n");
        let listing = String::from_utf8(client.download("MLSD Games")).unwrap();
        assert!(listing.lines().all(|line| line.starts_with("type=file;size=1;modify=")), "{listing}");
        assert!(client.say("RMD Games").starts_with("550"));
        assert!(client.say("DELE Games/two").starts_with("250"));
        assert!(client.say("DELE Games/three").starts_with("250"));
        assert!(client.say("RMD Games").starts_with("250"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn writes_dates() {
        let at = |seconds| stamp(UNIX_EPOCH + Duration::from_secs(seconds));
        assert_eq!(at(0), "19700101000000");
        assert_eq!(at(1_798_761_599), "20261231235959");
        assert_eq!(at(951_782_400), "20000229000000");
    }
}
