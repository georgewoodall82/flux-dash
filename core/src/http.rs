//! A small HTTP client: plain `GET`s, which is all that fetching covers
//! takes. No TLS, so only `http://` addresses.

use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);
const IDLE_TIMEOUT: Duration = Duration::from_secs(12);
/// The longest one request may take altogether.
const TOTAL_TIMEOUT: Duration = Duration::from_secs(45);
const REDIRECTS: u32 = 3;
/// Room for the headers, above the body's limit.
const HEADERS: usize = 16 << 10;

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_string())
}

/// The host, port and path of an `http://` address.
fn split(url: &str) -> Option<(&str, u16, &str)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, path) = match rest.find('/') {
        Some(at) => rest.split_at(at),
        None => (rest, "/"),
    };
    let (host, port) = match authority.split_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (authority, 80),
    };
    let plain = |text: &str| !text.chars().any(|c| c.is_control() || c == ' ');
    (!host.is_empty() && plain(host) && plain(path)).then_some((host, port, path))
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

fn request(url: &str, limit: usize, total: Duration, arrived: &mut dyn FnMut(usize)) -> io::Result<(u16, String, Vec<u8>)> {
    let (host, port, path) = split(url).ok_or_else(|| bad("not a plain http address"))?;
    let started = Instant::now();
    let address = (host, port).to_socket_addrs()?.find(|a| a.is_ipv4()).ok_or_else(|| bad("no address"))?;
    let mut stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)?;
    stream.set_read_timeout(Some(IDLE_TIMEOUT))?;
    stream.set_write_timeout(Some(IDLE_TIMEOUT))?;
    let message = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: flux-dash\r\nAccept: */*\r\nConnection: close\r\n\r\n");
    stream.write_all(message.as_bytes())?;

    let mut received = Vec::new();
    let mut body_at = None;
    let mut chunk = vec![0; 16 << 10];
    loop {
        let read = stream.read(&mut chunk)?;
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

/// Fetches `url`, following redirects to other plain addresses. A body over
/// `limit` bytes is an error.
pub fn get(url: &str, limit: usize) -> io::Result<Response> {
    get_within(url, limit, TOTAL_TIMEOUT)
}

/// The same, for something that may take as long as `total`.
pub fn get_within(url: &str, limit: usize, total: Duration) -> io::Result<Response> {
    get_reporting(url, limit, total, &mut |_| {})
}

/// The same, telling `arrived` how much of the body has come as it comes.
pub fn get_reporting(url: &str, limit: usize, total: Duration, arrived: &mut dyn FnMut(usize)) -> io::Result<Response> {
    let mut url = url.to_string();
    for _ in 0..=REDIRECTS {
        let (status, head, body) = request(&url, limit, total, arrived)?;
        match header(&head, "Location") {
            Some(next) if matches!(status, 301 | 302 | 303 | 307 | 308) => url = next.to_string(),
            _ => return Ok(Response { status, body }),
        }
    }
    Err(bad("too many redirects"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_addresses() {
        assert_eq!(split("http://example.org/a?b=1"), Some(("example.org", 80, "/a?b=1")));
        assert_eq!(split("http://example.org:8080"), Some(("example.org", 8080, "/")));
        assert_eq!(split("https://example.org/"), None);
        assert_eq!(split("http://example.org/a\r\nX: 1"), None);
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
