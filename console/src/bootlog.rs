//! `boot.log` beside the dashboard: one line per start-up step, on the drive
//! before the next step begins. If the console stops, the last line says
//! where.

use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::sync::OnceLock;
use std::time::Instant;

const PATH: &str = r"game:\boot.log";
const PREVIOUS: &str = r"game:\boot-previous.log";

pub struct BootLog(Option<File>);

/// `text` after the seconds since the program started.
pub fn stamped(text: &str) -> String {
    static STARTED: OnceLock<Instant> = OnceLock::new();
    format!("{:7.2}  {text}", STARTED.get_or_init(Instant::now).elapsed().as_secs_f32())
}

impl BootLog {
    /// Starts the file again, keeping the last one: after a crash, it says
    /// what was going on.
    pub fn create() -> Self {
        let _ = fs::remove_file(PREVIOUS);
        let _ = fs::rename(PATH, PREVIOUS);
        // The times are counted from here.
        stamped("");
        Self(File::create(PATH).ok())
    }

    /// Adds to the file the last start left.
    pub fn append() -> Self {
        // Sought to the end by hand: the console's standard library writes an
        // appending file from its start.
        let file = OpenOptions::new().write(true).open(PATH).ok().and_then(|mut file| {
            file.seek(SeekFrom::End(0)).ok()?;
            Some(file)
        });
        Self(file)
    }

    /// The file at its end: others may have added to it since the last line.
    fn end(&mut self) -> Option<&mut File> {
        let file = self.0.as_mut()?;
        file.seek(SeekFrom::End(0)).ok()?;
        Some(file)
    }

    /// Adds many lines, [`stamped`] already, with one write to the drive. They
    /// are not flushed: [`flush`](Self::flush) does that.
    pub fn lines(&mut self, lines: &[String]) {
        if let Some(file) = self.end() {
            let _ = writeln!(file, "{}", lines.join("\n"));
        }
    }

    pub fn flush(&mut self) {
        if let Some(file) = &self.0 {
            let _ = file.sync_all();
        }
    }

    /// A drive that cannot be written to is no reason not to start.
    pub fn line(&mut self, text: &str) {
        println!("flux: {text}");
        let text = stamped(text);
        if let Some(file) = self.end() {
            let _ = writeln!(file, "{text}");
            let _ = file.sync_all();
        }
    }
}
