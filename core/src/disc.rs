//! Watches the disc drive and says what game is in it.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use crate::formats;
use crate::library::{self, read_start};
use crate::platform::LaunchKind;

/// How long between looks at the drive.
const EVERY: Duration = Duration::from_secs(2);

/// A game in the drive.
#[derive(Clone, Debug)]
pub struct Disc {
    /// The executable that starts it.
    pub path: PathBuf,
    pub kind: LaunchKind,
    pub title_id: Option<u32>,
    /// What the disc calls itself, if it says.
    pub name: Option<String>,
    /// Its small picture, if it has one.
    pub thumbnail: Option<Vec<u8>>,
}

/// The executable of the disc at `root`, if it holds one.
fn executable(root: &Path) -> Option<(PathBuf, LaunchKind)> {
    let entries = library::list(root).ok()?;
    let named = |name: &str| entries.iter().find(|(n, ..)| n.eq_ignore_ascii_case(name)).map(|e| e.1.clone());
    named("default.xex").map(|path| (path, LaunchKind::Xex)).or_else(|| named("default.xbe").map(|path| (path, LaunchKind::Xbe)))
}

fn identify(root: &Path, path: PathBuf, kind: LaunchKind) -> Disc {
    let header = read_start(&path, formats::HEADER_BYTES).unwrap_or_default();
    let (title_id, mut name) = match kind {
        LaunchKind::Xbe => {
            let header = formats::xbe_header(&header);
            (header.as_ref().map(|h| h.title_id), header.map(|h| h.title).filter(|title| !title.is_empty()))
        }
        _ => (formats::xex_title_id(&header), None),
    };
    // Many discs carry a package that names the game, for the dashboard.
    let mut thumbnail = None;
    if let Some(bytes) = read_start(&root.join("nxeart"), formats::PACKAGE_BYTES)
        && let Some(package) = formats::package_header(&bytes)
    {
        name = name.or_else(|| formats::package_title(&bytes));
        thumbnail = package.thumbnail;
    }
    Disc { path, kind, title_id: title_id.filter(|&id| id != 0), name, thumbnail }
}

pub struct Watcher {
    changes: Receiver<Option<Disc>>,
}

impl Watcher {
    /// Looks at the drive at `root` now and then, on a thread that runs
    /// `worker` first: a drive can be slow to answer.
    pub fn start(root: PathBuf, worker: fn()) -> Option<Self> {
        let (send, changes) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(256 << 10)
            .spawn(move || {
                worker();
                let mut present = false;
                loop {
                    // A disc already known is not read again: it cannot be
                    // changed without the drive being seen empty.
                    let found = executable(&root);
                    if found.is_some() != present {
                        present = found.is_some();
                        if send.send(found.map(|(path, kind)| identify(&root, path, kind))).is_err() {
                            break;
                        }
                    }
                    std::thread::sleep(EVERY);
                }
            })
            .ok()?;
        Some(Self { changes })
    }

    /// The drive's contents, when they have changed.
    pub fn poll(&mut self) -> Option<Option<Disc>> {
        self.changes.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_disc_is_known_by_its_program_and_an_empty_drive_by_none() {
        let dir = std::env::temp_dir().join(format!("flux-disc-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert!(executable(&dir).is_none());
        // A header with one entry, the title's numbers.
        let mut xex = vec![0; 0x60];
        xex[..4].copy_from_slice(b"XEX2");
        for (at, word) in [(0x14, 1u32), (0x18, 0x0004_0006), (0x1c, 0x40), (0x4c, 0x1234_5678)] {
            xex[at..at + 4].copy_from_slice(&word.to_be_bytes());
        }
        fs::write(dir.join("Default.xex"), &xex).unwrap();
        let (path, kind) = executable(&dir).unwrap();
        let disc = identify(&dir, path, kind);
        assert_eq!((disc.title_id, disc.kind, disc.name), (Some(0x1234_5678), LaunchKind::Xex, None));
        let _ = fs::remove_dir_all(dir);
    }
}
