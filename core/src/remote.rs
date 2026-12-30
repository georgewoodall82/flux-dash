//! Flux told what to do from another machine. A line put in `remote.txt` beside
//! the dashboard, over FTP say, is done and the file deleted:
//!
//! - `status`: say how things go, and nothing else.
//! - `restart`: start `flux.xex` anew, as after copying a new one over it.
//! - `download <file>`: get that file of the Archive's list, to the store's
//!   drive, if nothing else is downloading.
//! - `stop <file>`: stop that download and delete what it had.
//!
//! From the first of them on, `remote-status.txt` says how things go. A thread
//! of its own writes it, so that it still does when the screen has stopped. It
//! gives no one new powers: whoever can write this file can replace `flux.xex`.

use std::collections::VecDeque;
use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

pub const COMMANDS: &str = "remote.txt";
pub const STATUS: &str = "remote-status.txt";

/// How often the file of commands is looked for, and the status written.
const LOOK: Duration = Duration::from_secs(2);
/// The newest lines of `boot.log` that the status repeats.
const LINES: usize = 60;

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Status,
    Restart,
    Download(String),
    Stop(String),
}

fn read(line: &str) -> Option<Command> {
    let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
    let file = || (!rest.trim().is_empty()).then(|| rest.trim().to_string());
    match word {
        "status" => Some(Command::Status),
        "restart" => Some(Command::Restart),
        "download" => file().map(Command::Download),
        "stop" => file().map(Command::Stop),
        _ => None,
    }
}

/// What the drawing loop last said, and what has been noted.
#[derive(Default)]
struct Said {
    state: String,
    when: Option<Instant>,
    lines: VecDeque<String>,
}

pub struct Remote {
    commands: Receiver<Command>,
    said: Arc<Mutex<Said>>,
}

impl Remote {
    /// Watches for commands in `home`. `worker` is what the thread runs first.
    pub fn watch(home: PathBuf, worker: fn()) -> Remote {
        let (send, commands) = mpsc::channel();
        let said = Arc::new(Mutex::new(Said::default()));
        let theirs = said.clone();
        let _ = std::thread::Builder::new().stack_size(64 << 10).spawn(move || {
            worker();
            let (path, status, started) = (home.join(COMMANDS), home.join(STATUS), Instant::now());
            let mut asked = false;
            // Ends once the dashboard, which holds the other, has gone.
            while Arc::strong_count(&theirs) > 1 {
                if let Ok(text) = fs::read_to_string(&path) {
                    // Deleted first: a command that restarts must not be done again.
                    if fs::remove_file(&path).is_ok() {
                        asked = true;
                        for command in text.lines().filter_map(read) {
                            if send.send(command).is_err() {
                                return;
                            }
                        }
                    }
                }
                if asked {
                    let text = {
                        let said = theirs.lock().unwrap_or_else(PoisonError::into_inner);
                        let ago = said.when.map_or(-1, |when| when.elapsed().as_secs() as i64);
                        let lines: Vec<&str> = said.lines.iter().map(String::as_str).collect();
                        format!("running {} s; the screen last spoke {ago} s ago\n{}\n{}\n", started.elapsed().as_secs(), said.state, lines.join("\n"))
                    };
                    let _ = fs::write(&status, text);
                }
                std::thread::sleep(LOOK);
            }
        });
        Remote { commands, said }
    }

    /// The next thing asked for.
    pub fn next(&self) -> Option<Command> {
        self.commands.try_recv().ok()
    }

    /// How things are, from the drawing loop.
    pub fn say(&self, state: String) {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        (said.state, said.when) = (state, Some(Instant::now()));
    }

    /// A line that went to `boot.log`, repeated in the status.
    pub fn note(&self, line: &str) {
        let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
        said.lines.push_back(line.to_string());
        while said.lines.len() > LINES {
            said.lines.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_read_once_and_the_status_is_written() {
        let home = std::env::temp_dir().join(format!("flux-remote-{}", std::process::id()));
        fs::create_dir_all(&home).unwrap();
        fs::write(home.join(COMMANDS), "status\r\ndownload A Game (USA).zip\nstop\nnonsense\n").unwrap();
        let remote = Remote::watch(home.clone(), || {});
        remote.say("idle".to_string());
        remote.note("archive: a line");
        let started = Instant::now();
        let mut got = Vec::new();
        while (got.len() < 2 || !home.join(STATUS).exists()) && started.elapsed() < Duration::from_secs(5) {
            got.extend(remote.next());
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(got, [Command::Status, Command::Download("A Game (USA).zip".to_string())]);
        assert!(!home.join(COMMANDS).exists());
        std::thread::sleep(LOOK + Duration::from_millis(500));
        let status = fs::read_to_string(home.join(STATUS)).unwrap();
        assert!(status.contains("idle") && status.contains("archive: a line"), "{status}");
        drop(remote);
        let _ = fs::remove_dir_all(home);
    }
}
