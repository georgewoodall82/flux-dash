//! `boot.log` beside the dashboard: one line per start-up step, on the drive
//! before the next step begins. If the console stops, the last line says
//! where.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};

const PATH: &str = r"game:\boot.log";

pub struct BootLog(Option<File>);

impl BootLog {
    /// Starts the file again.
    pub fn create() -> Self {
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

    /// Adds many lines with one write to the drive.
    pub fn lines(&mut self, lines: &[String]) {
        if let Some(file) = self.end() {
            let _ = writeln!(file, "{}", lines.join("\n"));
            let _ = file.sync_all();
        }
    }

    /// A drive that cannot be written to is no reason not to start.
    pub fn line(&mut self, text: &str) {
        println!("flux: {text}");
        if let Some(file) = self.end() {
            let _ = writeln!(file, "{text}");
            let _ = file.sync_all();
        }
    }
}
