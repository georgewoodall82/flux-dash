//! A small HTTP client: `GET`s, which is all that fetching covers takes, a form
//! `POST`, and a download that streams to disk. `https://` addresses go over
//! TLS (`xbox360-tls`), which is slow on the console: use it only where the
//! address needs it.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use xbox360_tls::TlsStream;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const IDLE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a server's address is taken to stay the same.
const ADDRESS: Duration = Duration::from_secs(600);
/// The longest one request may take altogether.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(90);
const REDIRECTS: u32 = 3;
/// Room for the headers, above the body's limit.
const HEADERS: usize = 16 << 10;

static TRACE: Mutex<String> = Mutex::new(String::new());

/// Notes a step of a request, to be read with [`take_trace`] and logged: what
/// the console's `boot.log` needs to say where a slow request spent its time.
fn trace(started: Instant, what: &str) {
    if let Ok(mut lines) = TRACE.lock() {
        if lines.len() < 2000 {
            lines.push_str(&format!("http: {what} at {} ms\n", started.elapsed().as_millis()));
        }
    }
}

/// Adds a line of the caller's own to what [`take_trace`] gives.
pub fn remember(line: &str) {
    if let Ok(mut lines) = TRACE.lock() {
        if lines.len() < 2000 {
            lines.push_str(line);
            lines.push('\n');
        }
    }
}

/// What requests have noted since the last call.
pub fn take_trace() -> Option<String> {
    let mut lines = TRACE.try_lock().ok()?;
    (!lines.is_empty()).then(|| std::mem::take(&mut *lines))
}

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// A cookie or an `Authorization` for one site, sent to it and its subdomains
/// over TLS and nowhere else, so that a redirect cannot leak it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credentials {
    pub domain: String,
    pub cookie: String,
    /// The whole value of the `Authorization` header, such as `Bearer ...`.
    pub authorization: String,
    /// What to ask for where `*/*` would not do: GitHub gives a file's bytes
    /// only to `application/octet-stream`.
    pub accept: String,
}

impl Credentials {
    fn belongs(&self, host: &str, secure: bool) -> bool {
        let same = host == self.domain || host.strip_suffix(self.domain.as_str()).is_some_and(|front| front.ends_with('.'));
        secure && !self.domain.is_empty() && same
    }

    fn for_host(&self, host: &str, secure: bool) -> Option<&str> {
        (self.belongs(host, secure) && !self.cookie.is_empty()).then_some(self.cookie.as_str())
    }

    fn authorization_for(&self, host: &str, secure: bool) -> Option<&str> {
        (self.belongs(host, secure) && !self.authorization.is_empty()).then_some(self.authorization.as_str())
    }

    /// What to ask for from this host. Plain http may name one too, as it
    /// holds no secret.
    fn accept_for(&self, host: &str) -> &str {
        let same = host == self.domain || host.strip_suffix(self.domain.as_str()).is_some_and(|front| front.ends_with('.'));
        if same && !self.accept.is_empty() { &self.accept } else { "*/*" }
    }
}

/// A connection, plain or over TLS.
enum Link {
    Plain(TcpStream),
    Secure(Box<TlsStream>),
}

impl Link {
    /// How long the server may now stay silent.
    fn allow(&self, quiet: Duration) -> io::Result<()> {
        let tcp = match self {
            Link::Plain(stream) => stream,
            Link::Secure(stream) => stream.tcp(),
        };
        tcp.set_read_timeout(Some(quiet))
    }
}

impl Read for Link {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Link::Plain(stream) => stream.read(buffer),
            Link::Secure(stream) => stream.read(buffer),
        }
    }
}

impl Write for Link {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Link::Plain(stream) => stream.write(buffer),
            Link::Secure(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Link::Plain(stream) => stream.flush(),
            Link::Secure(stream) => stream.flush(),
        }
    }
}

/// What to send besides the address.
#[derive(Default)]
struct Call<'a> {
    credentials: Option<&'a Credentials>,
    /// A form to `POST`, already encoded.
    form: Option<&'a str>,
    /// Where in the file to start, for a download that is being resumed.
    from: u64,
    /// The last byte wanted, for a part of a file.
    to: Option<u64>,
    /// Ask for the connection to be kept for another request.
    keep: bool,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// Whether the address is `https://`, its host, port and path.
fn split(url: &str) -> Option<(bool, &str, u16, &str)> {
    let (secure, rest) = match url.strip_prefix("https://") {
        Some(rest) => (true, rest),
        None => (false, url.strip_prefix("http://")?),
    };
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, "/"),
    };
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, if secure { 443 } else { 80 }),
    };
    let plain = |text: &str| !text.chars().any(|c| c.is_control() || c == ' ');
    (!host.is_empty() && plain(host) && plain(path)).then_some((secure, host, port, path))
}

/// `text` as the value of a form field or a part of an address.
pub fn encode(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Fields as a form's body.
pub fn form(fields: &[(&str, &str)]) -> String {
    fields.iter().map(|(name, value)| format!("{}={}", encode(name), encode(value))).collect::<Vec<_>>().join("&")
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name).then(|| value.trim())
    })
}

fn unchunk(mut body: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = body.windows(2).position(|w| w == b"\r\n")?;
        let line = std::str::from_utf8(&body[..end]).ok()?;
        let size = usize::from_str_radix(line.split(';').next()?.trim(), 16).ok()?;
        body = &body[end + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(body.get(..size)?);
        body = body.get(size + 2..)?;
    }
}

/// What the headers and the bytes after them make, or `None` while more is to
/// come. `ended` says that the server has closed.
fn parse(received: &[u8], ended: bool) -> io::Result<Option<(u16, String, Vec<u8>)>> {
    let Some(split) = received.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if ended { Err(bad("no headers")) } else { Ok(None) };
    };
    let head = String::from_utf8_lossy(&received[..split]).into_owned();
    let status = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| bad("no status"))?;
    let rest = &received[split + 4..];
    let body = if header(&head, "Transfer-Encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        unchunk(rest)
    } else if let Some(length) = header(&head, "Content-Length").and_then(|v| v.parse::<usize>().ok()) {
        rest.get(..length).map(<[u8]>::to_vec)
    } else {
        ended.then(|| rest.to_vec())
    };
    match body {
        Some(body) => Ok(Some((status, head, body))),
        None if ended => Err(bad("cut short")),
        None => Ok(None),
    }
}

/// Where servers have been found to be, and when, so that many connections to
/// one do not each ask. One that cannot be reached is asked for again.
static ADDRESSES: Mutex<Vec<(String, SocketAddr, Instant)>> = Mutex::new(Vec::new());

fn address(host: &str, port: u16) -> io::Result<SocketAddr> {
    let lock = || ADDRESSES.lock().unwrap_or_else(PoisonError::into_inner);
    let known = {
        let mut held = lock();
        held.retain(|(_, _, when)| when.elapsed() < ADDRESS);
        held.iter().find(|(name, at, _)| name == host && at.port() == port).map(|(_, at, _)| *at)
    };
    if let Some(at) = known {
        return Ok(at);
    }
    let at = (host, port).to_socket_addrs()?.find(|a| a.is_ipv4()).ok_or_else(|| bad("no address"))?;
    lock().push((host.to_string(), at, Instant::now()));
    Ok(at)
}

/// Connects to `url`'s server and, for `https`, starts TLS. The server may
/// leave the connection silent for `quiet`.
fn dial(url: &str, quiet: Duration, note: &dyn Fn(&str)) -> io::Result<Link> {
    let (secure, host, port, _) = split(url).ok_or_else(|| bad("not an http address"))?;
    let say = |what: &str| note(&format!("{host} {what}"));
    let address = address(host, port)?;
    say("found");
    let tcp = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT).inspect_err(|e| {
        ADDRESSES.lock().unwrap_or_else(PoisonError::into_inner).retain(|(_, at, _)| *at != address);
        say(&format!("connect failed: {:?} {e}", e.kind()));
    })?;
    say("connected");
    tcp.set_read_timeout(Some(quiet))?;
    tcp.set_write_timeout(Some(quiet))?;
    let link = if secure {
        Link::Secure(Box::new(TlsStream::connect(host, tcp).inspect_err(|e| say(&format!("handshake failed: {:?} {e}", e.kind())))?))
    } else {
        Link::Plain(tcp)
    };
    say("secured");
    Ok(link)
}

/// Sends the request for `url` over `link`, which leads to its server.
fn ask(link: &mut Link, url: &str, call: &Call) -> io::Result<()> {
    let (secure, host, _, path) = split(url).ok_or_else(|| bad("not an http address"))?;
    let method = if call.form.is_some() { "POST" } else { "GET" };
    let connection = if call.keep { "keep-alive" } else { "close" };
    // ConsoleMods puts a browser check in front of its files, and lets past it
    // the programs on a console that say what its Homebrew Store asks them to.
    let console = host == "consolemods.org" || host.ends_with(".consolemods.org");
    let agent = if console { "flux-dash (Xbox360; Xbox Live Client)" } else { "flux-dash" };
    let accept = call.credentials.map_or("*/*", |credentials| credentials.accept_for(host));
    let mut message = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {agent}\r\nAccept: {accept}\r\nConnection: {connection}\r\n");
    if let Some(authorization) = call.credentials.and_then(|credentials| credentials.authorization_for(host, secure)) {
        message.push_str(&format!("Authorization: {authorization}\r\n"));
    }
    if let Some(cookie) = call.credentials.and_then(|credentials| credentials.for_host(host, secure)) {
        message.push_str(&format!("Cookie: {cookie}\r\n"));
    }
    if let Some(to) = call.to {
        message.push_str(&format!("Range: bytes={}-{to}\r\n", call.from));
    } else if call.from > 0 {
        message.push_str(&format!("Range: bytes={}-\r\n", call.from));
    }
    if let Some(form) = call.form {
        message.push_str(&format!("Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n", form.len()));
    }
    message.push_str("\r\n");
    message.push_str(call.form.unwrap_or(""));
    link.write_all(message.as_bytes())
}

/// Connects to `url` and sends the request, giving the link.
fn send(url: &str, call: &Call) -> io::Result<Link> {
    let started = Instant::now();
    let posting = call.form.is_some();
    let note = |what: &str| {
        // Only what posts a form is noted: the rest are many.
        if posting {
            trace(started, what);
        }
    };
    let mut link = dial(url, IDLE_TIMEOUT, &note)?;
    ask(&mut link, url, call).inspect_err(|e| note(&format!("send failed: {:?} {e}", e.kind())))?;
    note("sent");
    Ok(link)
}

/// Reads a reply's status and headers, and whatever of its body came with them.
fn read_head(link: &mut Link) -> io::Result<(u16, String, Vec<u8>)> {
    let mut head = Vec::new();
    let mut chunk = vec![0; 16 << 10];
    let end = loop {
        if let Some(at) = head.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        // Looked at only now: much of the body may have come with the last of
        // the headers.
        if head.len() > HEADERS {
            return Err(bad("headers too long"));
        }
        let read = link.read(&mut chunk)?;
        if read == 0 {
            return Err(bad("no headers"));
        }
        head.extend_from_slice(&chunk[..read]);
    };
    let first = head.split_off(end + 4);
    let text = String::from_utf8_lossy(&head).into_owned();
    let status = text.split_whitespace().nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| bad("no status"))?;
    Ok((status, text, first))
}

fn request(url: &str, call: &Call, limit: usize, total: Duration, arrived: &mut dyn FnMut(usize)) -> io::Result<(u16, String, Vec<u8>)> {
    let started = Instant::now();
    let mut link = send(url, call)?;
    let posting = call.form.is_some();
    let mut received = Vec::new();
    let mut body_at = None;
    let mut chunk = vec![0; 16 << 10];
    loop {
        let read = link.read(&mut chunk).inspect_err(|e| {
            if posting {
                trace(started, &format!("reply failed: {:?} {e}", e.kind()));
            }
        })?;
        if posting {
            trace(started, &format!("reply {read} bytes"));
        }
        received.extend_from_slice(&chunk[..read]);
        if received.len() > limit + HEADERS {
            return Err(bad("too large"));
        }
        body_at = body_at.or_else(|| received.windows(4).position(|w| w == b"\r\n\r\n").map(|at| at + 4));
        if let Some(at) = body_at {
            arrived(received.len() - at);
        }
        if let Some(answer) = parse(&received, read == 0)? {
            return Ok(answer);
        }
        if started.elapsed() > total {
            return Err(io::ErrorKind::TimedOut.into());
        }
    }
}

/// A connection kept open for many small files from one server, such as the
/// store's pictures: the console has few sockets to spare for one each.
#[derive(Default)]
pub struct Kept {
    /// The server it leads to, as its host and port.
    link: Option<(String, Link)>,
}

impl Kept {
    /// Fetches `url`: its status and, up to `limit` bytes, its body. Redirects
    /// are not followed.
    pub fn get(&mut self, url: &str, limit: usize) -> io::Result<(u16, Vec<u8>)> {
        let (_, host, port, _) = split(url).ok_or_else(|| bad("not an http address"))?;
        let server = format!("{host}:{port}");
        let mut held = self.link.take().filter(|(to, _)| *to == server).map(|(_, link)| link);
        loop {
            let reused = held.is_some();
            let mut link = match held.take() {
                Some(link) => link,
                None => dial(url, IDLE_TIMEOUT, &|_| {})?,
            };
            let call = Call { keep: true, ..Call::default() };
            match ask(&mut link, url, &call).and_then(|()| reply(&mut link, limit)) {
                Ok((status, head, body)) => {
                    if !header(&head, "Connection").is_some_and(|v| v.eq_ignore_ascii_case("close")) {
                        self.link = Some((server, link));
                    }
                    return Ok((status, body));
                }
                // The server closed the connection while it waited.
                Err(error) if reused && !silent(&error) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

/// Reads one whole reply from a link that stays open after it.
fn reply(link: &mut Link, limit: usize) -> io::Result<(u16, String, Vec<u8>)> {
    let started = Instant::now();
    let mut received = Vec::new();
    let mut chunk = vec![0; 16 << 10];
    loop {
        let read = link.read(&mut chunk)?;
        received.extend_from_slice(&chunk[..read]);
        if received.len() > limit + HEADERS {
            return Err(bad("too large"));
        }
        if let Some(answer) = parse(&received, read == 0)? {
            return Ok(answer);
        }
        if started.elapsed() > TOTAL_TIMEOUT {
            return Err(io::ErrorKind::TimedOut.into());
        }
    }
}

/// Fetches `url`, following redirects. A body over `limit` bytes is an error.
pub fn get(url: &str, limit: usize) -> io::Result<Response> {
    get_within(url, limit, TOTAL_TIMEOUT)
}

/// The same, for something that may take as long as `total`.
pub fn get_within(url: &str, limit: usize, total: Duration) -> io::Result<Response> {
    get_reporting(url, limit, total, &mut |_| {})
}

/// The same, telling `arrived` how much of the body has come as it comes.
pub fn get_reporting(url: &str, limit: usize, total: Duration, arrived: &mut dyn FnMut(usize)) -> io::Result<Response> {
    fetch(url, &Call::default(), limit, total, arrived)
}

/// The same, sending `credentials` where they belong.
pub fn get_as(url: &str, credentials: &Credentials, limit: usize) -> io::Result<Response> {
    fetch(url, &Call { credentials: Some(credentials), ..Call::default() }, limit, TOTAL_TIMEOUT, &mut |_| {})
}

/// Sends a form, built with [`form`], and gives the answer.
pub fn post(url: &str, form: &str, limit: usize) -> io::Result<Response> {
    fetch(url, &Call { form: Some(form), ..Call::default() }, limit, TOTAL_TIMEOUT, &mut |_| {})
}

fn fetch(url: &str, call: &Call, limit: usize, total: Duration, arrived: &mut dyn FnMut(usize)) -> io::Result<Response> {
    let mut url = url.to_string();
    for _ in 0..=REDIRECTS {
        let (status, head, body) = request(&url, call, limit, total, arrived)?;
        match header(&head, "Location") {
            Some(next) if matches!(status, 301 | 302 | 303 | 307 | 308) => url = absolute(&url, next),
            _ => return Ok(Response { status, body }),
        }
    }
    Err(bad("too many redirects"))
}

/// Where a redirect to `location` from `from` goes.
fn absolute(from: &str, location: &str) -> String {
    if location.starts_with("http://") || location.starts_with("https://") {
        return location.to_string();
    }
    let Some((secure, host, port, _)) = split(from) else {
        return location.to_string();
    };
    let scheme = if secure { "https" } else { "http" };
    let default = if secure { 443 } else { 80 };
    let authority = if port == default { host.to_string() } else { format!("{host}:{port}") };
    format!("{scheme}://{authority}{}{location}", if location.starts_with('/') { "" } else { "/" })
}

/// A reply whose body is being read, as it comes: the way to take something
/// too big for memory.
pub struct Body {
    link: Link,
    pub status: u16,
    /// What the reply says it holds, from where it starts.
    pub length: Option<u64>,
    /// Whether it starts where `from` asked, rather than at the beginning.
    pub resumed: bool,
    left: Option<u64>,
    first: Vec<u8>,
    first_at: usize,
}

impl Read for Body {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let room = self.left.map_or(buffer.len(), |left| buffer.len().min(left.min(usize::MAX as u64) as usize));
        if room == 0 {
            return Ok(0);
        }
        let read = if self.first_at < self.first.len() {
            let take = room.min(self.first.len() - self.first_at);
            buffer[..take].copy_from_slice(&self.first[self.first_at..self.first_at + take]);
            self.first_at += take;
            take
        } else {
            self.link.read(&mut buffer[..room])?
        };
        if read == 0 && self.left.is_some_and(|left| left > 0) {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server stopped sending"));
        }
        if let Some(left) = &mut self.left {
            *left -= read as u64;
        }
        Ok(read)
    }
}

/// Starts fetching `url` to be read as it arrives, from byte `from`, which
/// the server may ignore: see `resumed`. Redirects are followed.
pub fn open(url: &str, credentials: &Credentials, from: u64) -> io::Result<Body> {
    let mut url = url.to_string();
    for _ in 0..=REDIRECTS {
        let call = Call { credentials: Some(credentials), from, ..Call::default() };
        let mut link = send(&url, &call)?;
        let (status, text, first) = read_head(&mut link)?;
        if let (true, Some(next)) = (matches!(status, 301 | 302 | 303 | 307 | 308), header(&text, "Location")) {
            url = absolute(&url, next);
            continue;
        }
        if header(&text, "Transfer-Encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
            return Err(bad("a chunked download"));
        }
        let length = header(&text, "Content-Length").and_then(|v| v.parse().ok());
        return Ok(Body { link, status, length, resumed: status == 206, left: length, first, first_at: 0 });
    }
    Err(bad("too many redirects"))
}

/// What is read from a connection at a time: as much as TLS sends in one piece.
const LOT: usize = 16 << 10;

/// What a server made of being asked for a part of a file.
#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    /// All of the part has come.
    Had,
    /// It sends the whole file whatever is asked for.
    Whole,
    /// It answered something else.
    Refused(u16),
}

/// Fetches parts of one file, one after another, over a connection that stays
/// open between them: a new one costs several round trips and a TLS handshake.
pub struct Ranges {
    /// Where the file is, after any redirects so far.
    url: String,
    credentials: Credentials,
    link: Option<Link>,
    /// How long a reply may take to start, and to go on once it has.
    quiet: [Duration; 2],
}

/// Whether a read ended because nothing came.
fn silent(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock)
}

impl Ranges {
    pub fn new(url: &str, credentials: &Credentials) -> Ranges {
        Ranges { url: url.to_string(), credentials: credentials.clone(), link: None, quiet: [IDLE_TIMEOUT; 2] }
    }

    /// Gives a connection up once it has been silent for `answer` before a
    /// reply, or for `gap` in the middle of one. It is never used after.
    pub fn impatient(mut self, answer: Duration, gap: Duration) -> Ranges {
        self.quiet = [answer, gap];
        self
    }

    /// Where the file is, after any redirects so far.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Turns to the same file at another address.
    pub fn turn_to(&mut self, url: &str) {
        self.link = None;
        self.url = url.to_string();
    }

    /// Lets the connection go, so that the next read makes a new one.
    pub fn reconnect(&mut self) {
        self.link = None;
    }

    /// Fills `into` with the file's bytes from `from`.
    pub fn read(&mut self, from: u64, into: &mut [u8]) -> io::Result<Part> {
        let mut have = 0;
        self.stream(from, into.len() as u64, &mut || {}, &mut |bytes| {
            into[have..have + bytes.len()].copy_from_slice(bytes);
            have += bytes.len();
            true
        })
    }

    /// Fetches `length` bytes of the file from `from`. `answered` is told once
    /// the server starts to send them, and `arrived` is given each lot as it
    /// comes, and ends it by answering `false`.
    pub fn stream(&mut self, from: u64, length: u64, answered: &mut dyn FnMut(), arrived: &mut dyn FnMut(&[u8]) -> bool) -> io::Result<Part> {
        if length == 0 {
            return Ok(Part::Had);
        }
        let to = from + length - 1;
        let mut redirects = 0;
        loop {
            let kept = self.link.is_some();
            let mut link = match self.link.take() {
                Some(link) => link,
                None => dial(&self.url, self.quiet[0], &|_| {})?,
            };
            if kept {
                link.allow(self.quiet[0])?;
            }
            let call = Call { credentials: Some(&self.credentials), from, to: Some(to), keep: true, ..Call::default() };
            let (status, head, first) = match ask(&mut link, &self.url, &call).and_then(|()| read_head(&mut link)) {
                Ok(reply) => reply,
                // The server closed the connection while it waited.
                Err(error) if kept && !silent(&error) => continue,
                Err(error) => return Err(error),
            };
            if let (true, Some(next)) = (matches!(status, 301 | 302 | 303 | 307 | 308), header(&head, "Location")) {
                redirects += 1;
                if redirects > REDIRECTS {
                    return Err(bad("too many redirects"));
                }
                self.url = absolute(&self.url, next);
                continue;
            }
            match status {
                206 => {}
                200 => return Ok(Part::Whole),
                status => return Ok(Part::Refused(status)),
            }
            let starts = format!("bytes {from}-{to}/");
            let sent = header(&head, "Content-Length").and_then(|v| v.parse::<u64>().ok());
            if sent != Some(length) || !header(&head, "Content-Range").is_some_and(|v| v.starts_with(&starts)) || first.len() as u64 > length {
                return Err(bad("not the part asked for"));
            }
            link.allow(self.quiet[1])?;
            answered();
            let mut left = length - first.len() as u64;
            if !first.is_empty() && !arrived(&first) {
                return Err(io::Error::other("stopped"));
            }
            let mut lot = vec![0; LOT];
            while left > 0 {
                let most = left.min(LOT as u64) as usize;
                let count = link.read(&mut lot[..most])?;
                if count == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the server stopped sending"));
                }
                left -= count as u64;
                if !arrived(&lot[..count]) {
                    return Err(io::Error::other("stopped"));
                }
            }
            if !header(&head, "Connection").is_some_and(|v| v.eq_ignore_ascii_case("close")) {
                self.link = Some(link);
            }
            return Ok(Part::Had);
        }
    }
}

/// The status a server answered in place of a file, inside an [`io::Error`].
#[derive(Debug)]
pub struct Refused(pub u16);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the server said {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// A file on a server, read a lot at a time from wherever it is wanted.
pub struct Remote {
    ranges: Ranges,
    length: u64,
    at: u64,
    /// What came last, and where it starts.
    start: u64,
    held: Vec<u8>,
}

impl Remote {
    /// What is fetched at a time.
    const LOT: u64 = 128 << 10;

    /// The file is `length` bytes long.
    pub fn new(ranges: Ranges, length: u64) -> Remote {
        Remote { ranges, length, at: 0, start: 0, held: Vec::new() }
    }

    /// Where the file is, after any redirects.
    pub fn url(&self) -> &str {
        self.ranges.url()
    }
}

impl Read for Remote {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.length || out.is_empty() {
            return Ok(0);
        }
        if !(self.start..self.start + self.held.len() as u64).contains(&self.at) {
            let mut lot = vec![0; (self.length - self.at).min(Self::LOT) as usize];
            match self.ranges.read(self.at, &mut lot)? {
                Part::Had => (self.start, self.held) = (self.at, lot),
                Part::Whole => return Err(io::Error::new(io::ErrorKind::Unsupported, "the server does not give parts of files")),
                Part::Refused(status) => return Err(io::Error::other(Refused(status))),
            }
        }
        let from = &self.held[(self.at - self.start) as usize..];
        let take = from.len().min(out.len());
        out[..take].copy_from_slice(&from[..take]);
        self.at += take as u64;
        Ok(take)
    }
}

impl Seek for Remote {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| bad("a seek to before the start"))?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_addresses() {
        assert_eq!(split("http://example.org/a?b=1"), Some((false, "example.org", 80, "/a?b=1")));
        assert_eq!(split("http://example.org:8080"), Some((false, "example.org", 8080, "/")));
        assert_eq!(split("https://example.org/"), Some((true, "example.org", 443, "/")));
        assert_eq!(split("ftp://example.org/"), None);
        assert_eq!(split("http://example.org/a\r\nX: 1"), None);
    }

    #[test]
    fn follows_relative_redirects() {
        assert_eq!(absolute("https://a.org/x/y", "/z"), "https://a.org/z");
        assert_eq!(absolute("http://a.org:8080/x", "z"), "http://a.org:8080/z");
        assert_eq!(absolute("http://a.org/x", "https://b.org/q"), "https://b.org/q");
    }

    #[test]
    fn cookies_go_only_to_the_site_over_tls() {
        let credentials = Credentials { domain: "archive.org".into(), cookie: "a=b".into(), ..Credentials::default() };
        assert_eq!(credentials.for_host("archive.org", true), Some("a=b"));
        assert_eq!(credentials.for_host("dn710209.ca.archive.org", true), Some("a=b"));
        assert_eq!(credentials.for_host("archive.org", false), None);
        assert_eq!(credentials.for_host("notarchive.org", true), None);
        assert_eq!(credentials.for_host("archive.org.evil.example", true), None);
    }

    #[test]
    fn authorization_goes_only_to_its_site_over_tls() {
        let credentials = Credentials { domain: "api.github.com".into(), authorization: "Bearer x".into(), accept: "application/octet-stream".into(), ..Credentials::default() };
        assert_eq!(credentials.authorization_for("api.github.com", true), Some("Bearer x"));
        assert_eq!(credentials.authorization_for("api.github.com", false), None);
        // A redirect to where the file is kept does not carry it.
        assert_eq!(credentials.authorization_for("objects.githubusercontent.com", true), None);
        assert_eq!(credentials.authorization_for("api.github.com.evil.example", true), None);
        assert_eq!(credentials.accept_for("api.github.com"), "application/octet-stream");
        assert_eq!(credentials.accept_for("objects.githubusercontent.com"), "*/*");
    }

    #[test]
    fn encodes_forms() {
        assert_eq!(form(&[("email", "a+b@c.org"), ("password", "p&w =")]), "email=a%2Bb%40c.org&password=p%26w%20%3D");
    }

    #[test]
    fn reads_bodies() {
        let full = parse(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc", false).unwrap().unwrap();
        assert_eq!((full.0, full.2), (200, b"abc".to_vec()));
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab", false).unwrap().is_none());
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nab", true).is_err());
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nab\r\n1\r\nc\r\n0\r\n\r\n";
        assert_eq!(parse(chunked, false).unwrap().unwrap().2, b"abc");
    }
}
