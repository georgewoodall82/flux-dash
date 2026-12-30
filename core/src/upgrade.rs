//! Flux's own updates: looking on GitHub for a newer release, fetching its
//! `flux.xex` and putting it where the running one is. The program the console
//! starts is a single file (the trainer menu is carried inside it), so that is
//! all an update has to replace.
//!
//! Nothing is put in place that has not been checked: its length is what the
//! release says, it begins as an XEX does, and its SHA-256 is the one the
//! release publishes. The old program is kept as `flux.xex.old`.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use crate::http::{self, Credentials};
use crate::json::Json;

/// Where Flux's releases are, as `owner/name`.
pub const REPOSITORY: &str = "georgewoodall82/flux-dash";
/// This build's version, which a test keeps the same as `Cargo.toml`'s.
pub const VERSION: &str = "0.1.0";
pub const API: &str = "https://api.github.com";
/// The program, and the file that holds its checksum, as release assets.
pub const PROGRAM: &str = "flux.xex";
pub const SUMS: &str = "flux.xex.sha256";
const FRESH: &str = "flux.xex.new";
const OLD: &str = "flux.xex.old";
/// The most a release's description may weigh, and the most a program.
const LIST_LIMIT: usize = 1 << 20;
const BIGGEST: u64 = 64 << 20;
/// Lines of a release's notes that are shown.
const NOTE_LINES: usize = 8;

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub tag: String,
    /// What the release says is new, as lines of plain words.
    pub notes: Vec<String>,
    pub size: u64,
    /// Where `flux.xex` is, and what its checksum is or where it is told.
    program: String,
    checksum: Checksum,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Checksum {
    Known(String),
    At(String),
}

impl Release {
    /// A made-up release, for the preview to draw.
    pub fn sample(tag: &str) -> Release {
        let notes = ["A new look for the Marketplace", "Trainers start with their game", "Title updates from two places in one list"];
        Release { tag: tag.to_string(), notes: notes.map(String::from).to_vec(), size: 6_400_000, program: String::new(), checksum: Checksum::Known(String::new()) }
    }
}

/// `1.2.3` or `v1.2.3` as numbers. Anything that is not exactly that, such as
/// `1.2.3-beta`, is not a release to update to.
pub fn version(tag: &str) -> Option<[u32; 3]> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        *number = parts.next()?.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

pub fn is_newer(tag: &str) -> bool {
    matches!((version(tag), version(VERSION)), (Some(theirs), Some(ours)) if theirs > ours)
}

fn host_of(api: &str) -> &str {
    let rest = api.split_once("://").map_or(api, |(_, rest)| rest);
    rest.split(['/', ':']).next().unwrap_or(rest)
}

/// What to send to the API: the token goes to its host alone, over TLS.
fn credentials(api: &str, token: &str, file: bool) -> Credentials {
    Credentials {
        domain: host_of(api).to_string(),
        authorization: if token.is_empty() { String::new() } else { format!("Bearer {token}") },
        // A file's bytes come from the API only when asked for as such.
        accept: if file { "application/octet-stream" } else { "application/vnd.github+json" }.to_string(),
        ..Credentials::default()
    }
}

/// The lines of a release's description that tell what is new: no headings
/// of the page, no empty lines, bullets without their marks.
fn notes_of(body: &str) -> Vec<String> {
    body.lines()
        .filter(|line| !line.trim().starts_with("**Full Changelog"))
        .map(|line| line.trim().trim_start_matches(['#', '-', '*', '+', ' ']).trim().replace(['`', '*'], ""))
        .filter(|line| !line.is_empty())
        .take(NOTE_LINES)
        .collect()
}

/// Looks at the newest release of `repository` at `api`: `None` when this
/// build is as new as it, or newer.
pub fn check(api: &str, repository: &str, token: &str) -> Result<Option<Release>, String> {
    let url = format!("{api}/repos/{repository}/releases/latest");
    let answer = http::get_as(&url, &credentials(api, token, false), LIST_LIMIT).map_err(|e| format!("could not reach GitHub: {e}"))?;
    match answer.status {
        200 => {}
        404 if token.is_empty() => return Err("no release found (a private repository needs update_token in flux.ini)".into()),
        404 => return Err("no release found, or the token cannot see it".into()),
        401 | 403 => return Err("GitHub refused: the token is wrong or expired, or too many questions".into()),
        status => return Err(format!("GitHub answered {status}")),
    }
    let json = String::from_utf8(answer.body).ok().and_then(|text| Json::parse(&text)).ok_or("GitHub's answer was not understood")?;
    let tag = json.get("tag_name").and_then(Json::text).ok_or("the release has no tag")?;
    if json.get("draft").is_some_and(Json::is_true) || json.get("prerelease").is_some_and(Json::is_true) || !is_newer(tag) {
        return Ok(None);
    }
    let assets = json.get("assets").map_or(&[][..], Json::list);
    let asset = |name: &str| assets.iter().find(|asset| asset.get("name").and_then(Json::text) == Some(name));
    let program = asset(PROGRAM).ok_or("the release has no flux.xex")?;
    let size = program.get("size").and_then(Json::number).filter(|size| (1.0..=BIGGEST as f64).contains(size)).ok_or("the release's flux.xex has no sensible size")? as u64;
    // With a token the file is asked of the API, which is how a private
    // repository gives it; without, the public address does.
    let pick = |asset: &Json| asset.get(if token.is_empty() { "browser_download_url" } else { "url" }).and_then(Json::text).map(str::to_string);
    let digest = program.get("digest").and_then(Json::text).and_then(|digest| digest.strip_prefix("sha256:")).filter(|hex| is_sha256(hex));
    let checksum = match (digest, asset(SUMS).and_then(pick)) {
        (Some(hex), _) => Checksum::Known(hex.to_ascii_lowercase()),
        (None, Some(url)) => Checksum::At(url),
        (None, None) => return Err("the release has no checksum for flux.xex".into()),
    };
    let program = pick(program).ok_or("the release's flux.xex has no address")?;
    Ok(Some(Release { tag: tag.to_string(), notes: notes_of(json.get("body").and_then(Json::text).unwrap_or("")), size, program, checksum }))
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Fetches the release's program to `flux.xex.new` in `home`, checked. `done`
/// hears how much has come. Stopped, or failing, it leaves nothing.
pub fn download(release: &Release, api: &str, token: &str, home: &Path, stop: &AtomicBool, done: &mut dyn FnMut(u64)) -> Result<PathBuf, String> {
    let target = home.join(FRESH);
    let result = fetch(release, api, token, &target, stop, done);
    if result.is_err() {
        let _ = fs::remove_file(&target);
    }
    result.map(|()| target)
}

fn fetch(release: &Release, api: &str, token: &str, target: &Path, stop: &AtomicBool, done: &mut dyn FnMut(u64)) -> Result<(), String> {
    let expected = match &release.checksum {
        Checksum::Known(hex) => hex.clone(),
        Checksum::At(url) => {
            let answer = http::get_as(url, &credentials(api, token, true), 4096).map_err(|e| format!("could not get the checksum: {e}"))?;
            let text = String::from_utf8_lossy(&answer.body).into_owned();
            let first = text.split_whitespace().next().unwrap_or("");
            if answer.status != 200 || !is_sha256(first) {
                return Err("the checksum could not be read".into());
            }
            first.to_ascii_lowercase()
        }
    };
    let mut body = http::open(&release.program, &credentials(api, token, true), 0).map_err(|e| format!("could not download: {e}"))?;
    if body.status != 200 {
        return Err(format!("the download was refused ({})", body.status));
    }
    if body.length.is_some_and(|length| length != release.size) {
        return Err("the download is not the size the release says".into());
    }
    let mut file = File::create(target).map_err(|e| format!("could not write: {e}"))?;
    let (mut hash, mut total, mut chunk) = (Sha256::new(), 0u64, vec![0; 32 << 10]);
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        let read = body.read(&mut chunk).map_err(|e| format!("the download broke off: {e}"))?;
        if read == 0 {
            break;
        }
        if total == 0 && !chunk.starts_with(b"XEX2") {
            return Err("what came is not a program for the console".into());
        }
        total += read as u64;
        if total > release.size {
            return Err("more came than the release says".into());
        }
        hash.update(&chunk[..read]);
        file.write_all(&chunk[..read]).map_err(|e| format!("could not write: {e}"))?;
        done(total);
    }
    if total != release.size {
        return Err("less came than the release says".into());
    }
    if hex(&hash.finalize()) != expected {
        return Err("what came does not match its checksum".into());
    }
    file.sync_all().map_err(|e| format!("could not write: {e}"))
}

/// Puts the fetched program in place of `flux.xex` in `home`, keeping the old
/// one as `flux.xex.old`. What is in place is read back before it is trusted.
pub fn install(home: &Path) -> Result<(), String> {
    let (own, fresh, old) = (home.join(PROGRAM), home.join(FRESH), home.join(OLD));
    if !own.is_file() {
        return Err("Flux is not running here as flux.xex, so there is nothing to replace".into());
    }
    let size = fs::metadata(&fresh).map_err(|e| format!("the new program is gone: {e}"))?.len();
    let _ = fs::remove_file(&old);
    fs::rename(&own, &old).map_err(|e| format!("could not set the old program aside: {e}"))?;
    if let Err(error) = fs::rename(&fresh, &own) {
        // Back as it was.
        let _ = fs::rename(&old, &own);
        return Err(format!("could not put the new program in place: {error}"));
    }
    if fs::metadata(&own).map(|m| m.len()).ok() != Some(size) {
        let _ = fs::remove_file(&own);
        let _ = fs::rename(&old, &own);
        return Err("the new program did not read back right, so the old one stays".into());
    }
    Ok(())
}

/// A program that was fetched and not put in place (the power failed, say) is
/// of no use: it is not known to be whole.
pub fn tidy(home: &Path) {
    let _ = fs::remove_file(home.join(FRESH));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// A made-up GitHub. `pages` is given its address and says what each
    /// path answers with.
    fn serve(pages: impl FnOnce(&str) -> Vec<(String, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let pages = std::sync::Arc::new(pages(&base));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let pages = pages.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                    while reader.read_line(&mut line).unwrap_or(0) > 2 {
                        line.clear();
                    }
                    let mut stream = stream;
                    match pages.iter().find(|(at, _)| *at == path) {
                        Some((_, body)) => {
                            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                            let _ = stream.write_all(body);
                        }
                        None => {
                            let _ = write!(stream, "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                        }
                    }
                });
            }
        });
        base
    }

    /// A release called `tag` that holds `program`, said to have the checksum
    /// `sum`, either in its asset's digest or in a file of its own.
    fn serve_release(tag: &str, program: &[u8], sum: &str, with_digest: bool) -> String {
        serve(|base| {
            let digest = if with_digest { format!(r#","digest":"sha256:{sum}""#) } else { String::new() };
            let json = format!(
                r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"body":"- A fine thing\n- Another","assets":[
                {{"name":"flux.xex","size":{},"browser_download_url":"{base}/dl/flux.xex","url":"{base}/api/flux.xex"{digest}}},
                {{"name":"flux.xex.sha256","size":70,"browser_download_url":"{base}/dl/sum","url":"{base}/api/sum"}}]}}"#,
                program.len()
            );
            vec![
                ("/repos/o/r/releases/latest".to_string(), json.into_bytes()),
                ("/dl/flux.xex".to_string(), program.to_vec()),
                ("/dl/sum".to_string(), format!("{sum}  flux.xex\n").into_bytes()),
            ]
        })
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("flux-upgrade-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn program() -> Vec<u8> {
        let mut bytes = b"XEX2".to_vec();
        bytes.extend((0..5000u32).map(|n| (n * 7) as u8));
        bytes
    }

    fn sha(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    #[test]
    fn versions_are_numbers() {
        assert_eq!(version("v1.2.3"), Some([1, 2, 3]));
        assert_eq!(version("0.10.0"), Some([0, 10, 0]));
        assert_eq!(version("1.2.3-beta"), None);
        assert_eq!(version("1.2"), None);
        assert_eq!(version("1.2.3.4"), None);
        assert_eq!(version("latest"), None);
        assert!(version("0.10.0") > version("0.9.9"));
        assert!(is_newer("v99.0.0"));
        assert!(!is_newer(&format!("v{VERSION}")));
        assert!(!is_newer("v0.0.1"));
    }

    #[test]
    fn this_version_is_the_crates() {
        let manifest = include_str!("../Cargo.toml");
        let line = manifest.lines().find(|line| line.starts_with("version")).unwrap();
        assert_eq!(line.split('"').nth(1), Some(VERSION));
    }

    #[test]
    fn notes_are_plain_lines() {
        assert_eq!(notes_of("## New\r\n\r\n- One **bold**\r\n* Two `code`\r\n\r\n**Full Changelog**: x"), ["New", "One bold", "Two code"]);
    }

    #[test]
    fn a_newer_release_is_found_and_fetched_and_put_in_place() {
        let bytes = program();
        for with_digest in [false, true] {
            let api = serve_release("v99.1.0", &bytes, &sha(&bytes), with_digest);
            let release = check(&api, "o/r", "").unwrap().expect("newer");
            assert_eq!((release.tag.as_str(), release.size), ("v99.1.0", bytes.len() as u64));
            assert_eq!(release.notes, ["A fine thing", "Another"]);
            let home = folder(&format!("ok{with_digest}"));
            fs::write(home.join(PROGRAM), b"XEX2 the old one").unwrap();
            let mut heard = 0;
            let path = download(&release, &api, "", &home, &AtomicBool::new(false), &mut |n| heard = n).unwrap();
            assert_eq!((heard, fs::read(&path).unwrap()), (bytes.len() as u64, bytes.clone()));
            install(&home).unwrap();
            assert_eq!(fs::read(home.join(PROGRAM)).unwrap(), bytes);
            assert_eq!(fs::read(home.join(OLD)).unwrap(), b"XEX2 the old one");
            assert!(!home.join(FRESH).exists());
        }
    }

    #[test]
    fn this_version_and_older_ones_are_not_offered() {
        let bytes = program();
        for tag in [format!("v{VERSION}"), "v0.0.1".to_string(), "v99.0.0-beta".to_string(), "nightly".to_string()] {
            let api = serve_release(&tag, &bytes, &sha(&bytes), false);
            assert_eq!(check(&api, "o/r", "").unwrap(), None, "{tag}");
        }
    }

    #[test]
    fn a_wrong_program_is_never_put_in_place() {
        let bytes = program();
        let home = folder("bad");
        fs::write(home.join(PROGRAM), b"XEX2 the old one").unwrap();
        let go = |program: &[u8], sum: &str, stop: bool| {
            let api = serve_release("v99.2.0", program, sum, false);
            let release = check(&api, "o/r", "").unwrap().unwrap();
            download(&release, &api, "", &home, &AtomicBool::new(stop), &mut |_| {})
        };
        assert!(go(&bytes, &sha(b"something else"), false).unwrap_err().contains("checksum"));
        let junk = vec![7u8; 5000];
        assert!(go(&junk, &sha(&junk), false).unwrap_err().contains("not a program"));
        assert_eq!(go(&bytes, &sha(&bytes), true).unwrap_err(), "stopped");
        assert!(!home.join(FRESH).exists());
        assert_eq!(fs::read(home.join(PROGRAM)).unwrap(), b"XEX2 the old one");
    }

    #[test]
    fn nothing_is_replaced_that_is_not_there() {
        let home = folder("none");
        fs::write(home.join(FRESH), b"XEX2 new").unwrap();
        assert!(install(&home).is_err());
        assert!(home.join(FRESH).exists());
        tidy(&home);
        assert!(!home.join(FRESH).exists());
    }

    #[test]
    fn a_missing_repository_says_so() {
        let api = serve(|_| vec![]);
        assert!(check(&api, "o/r", "").unwrap_err().contains("update_token"));
        assert!(check(&api, "o/r", "token").unwrap_err().contains("token"));
    }
}
