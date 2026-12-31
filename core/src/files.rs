//! The file manager, and copying a piece at a time.

use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::app::{Action, MenuItem, MenuKind};
use crate::assets::Icon;
use crate::input::Button;
use crate::library;
use crate::platform::{LaunchKind, Volume};

/// Rows of the list on screen.
pub const ROWS: usize = 11;
/// Bytes copied between two frames.
const CHUNK: usize = 1 << 20;

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Launch(PathBuf, LaunchKind),
    Open(PathBuf),
    Copy(PathBuf),
    Cut(PathBuf),
    Paste,
    NewFolder,
    Delete(PathBuf),
}

fn launch_kind(name: &str) -> Option<LaunchKind> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".xex") {
        Some(LaunchKind::Xex)
    } else if lower.ends_with(".xbe") {
        Some(LaunchKind::Xbe)
    } else {
        None
    }
}

pub struct FileManager {
    /// The folder shown; `None` lists the drives.
    pub dir: Option<PathBuf>,
    pub entries: Vec<Entry>,
    pub cursor: usize,
    pub scroll: usize,
    pub error: Option<String>,
    /// Choosing a folder: only folders are listed and nothing is changed.
    pub picking: bool,
    roots: Vec<Entry>,
    /// The path and whether it is to be moved.
    clipboard: Option<(PathBuf, bool)>,
}

impl FileManager {
    pub fn new(dir: Option<PathBuf>, volumes: &[Volume]) -> Self {
        let roots = volumes
            .iter()
            .map(|v| Entry { name: v.name.clone(), path: v.root.clone(), is_dir: true, size: v.total })
            .collect();
        let mut manager =
            Self { dir, entries: Vec::new(), cursor: 0, scroll: 0, error: None, picking: false, roots, clipboard: None };
        manager.refresh();
        manager
    }

    /// For choosing a folder, starting at the drives.
    pub fn picker(volumes: &[Volume]) -> Self {
        let mut manager = Self::new(None, volumes);
        manager.picking = true;
        manager
    }

    pub fn refresh(&mut self) {
        self.error = None;
        self.entries = match &self.dir {
            None => self.roots.clone(),
            Some(dir) => match library::list(dir) {
                Ok(list) => {
                    let mut entries: Vec<Entry> = list
                        .into_iter()
                        .filter(|&(_, _, is_dir)| is_dir || !self.picking)
                        .map(|(name, path, is_dir)| {
                            let size = if is_dir { 0 } else { fs::metadata(&path).map_or(0, |m| m.len()) };
                            Entry { name, path, is_dir, size }
                        })
                        .collect();
                    entries.sort_by_key(|e| !e.is_dir);
                    entries
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    Vec::new()
                }
            },
        };
        self.cursor = self.cursor.min(self.entries.len().saturating_sub(1));
        self.follow();
    }

    fn follow(&mut self) {
        self.scroll = self.scroll.min(self.cursor).max((self.cursor + 1).saturating_sub(ROWS));
    }

    fn open(&mut self, dir: PathBuf) {
        self.dir = Some(dir);
        self.cursor = 0;
        self.scroll = 0;
        self.refresh();
    }

    fn up(&mut self) -> bool {
        let Some(dir) = self.dir.take() else {
            return false;
        };
        if !self.roots.iter().any(|r| r.path == dir) {
            self.dir = dir.parent().map(Path::to_path_buf);
        }
        self.cursor = 0;
        self.scroll = 0;
        self.refresh();
        // Land on the folder that was left.
        if let Some(at) = self.entries.iter().position(|e| e.path == dir) {
            self.cursor = at;
            self.follow();
        }
        true
    }

    pub fn press(&mut self, button: Button) -> Option<Action> {
        let count = self.entries.len();
        match button {
            Button::Up if count > 0 => self.cursor = (self.cursor + count - 1) % count,
            Button::Down if count > 0 => self.cursor = (self.cursor + 1) % count,
            Button::Lb | Button::Left => self.cursor = self.cursor.saturating_sub(ROWS),
            Button::Rb | Button::Right => self.cursor = (self.cursor + ROWS).min(count.saturating_sub(1)),
            Button::A => {
                let entry = self.entries.get(self.cursor)?.clone();
                if entry.is_dir {
                    self.open(entry.path);
                } else if let Some(kind) = launch_kind(&entry.name) {
                    let question = format!("Start {}?", entry.name);
                    let action = Box::new(Action::File(Op::Launch(entry.path, kind)));
                    return Some(Action::Menu(MenuKind::Confirm { question, action }));
                }
            }
            // The highlighted folder; in one with none, the folder itself.
            // At the list of drives there is nothing to choose.
            Button::X if self.picking => {
                self.dir.as_ref()?;
                let highlighted = self.entries.get(self.cursor).map(|e| e.path.clone());
                return highlighted.or_else(|| self.dir.clone()).map(Action::AddFolder);
            }
            Button::Y if self.picking => {}
            Button::Y | Button::X => {
                let path = match self.entries.get(self.cursor) {
                    Some(entry) => entry.path.clone(),
                    None => self.dir.clone()?,
                };
                return Some(Action::Menu(MenuKind::File(path)));
            }
            Button::B => {
                if !self.up() {
                    return Some(Action::Back);
                }
            }
            Button::Back | Button::Start => return Some(Action::Back),
            _ => {}
        }
        self.follow();
        None
    }

    /// The menu for `path`.
    pub fn actions(&self, path: &Path) -> Vec<MenuItem> {
        let mut items = Vec::new();
        let mut add = |icon, label: &str, action| items.push(MenuItem { label: label.into(), value: String::new(), icon, action, progress: None, note: false });
        // Nothing is done to a whole drive.
        if self.dir.is_none() {
            add(Icon::Folder, "Open", Action::File(Op::Open(path.to_path_buf())));
            return items;
        }
        let selected = self.entries.iter().find(|e| e.path == path);
        if let Some(entry) = selected {
            add(Icon::File, "Copy", Action::File(Op::Copy(entry.path.clone())));
            add(Icon::File, "Cut", Action::File(Op::Cut(entry.path.clone())));
        }
        if self.clipboard.is_some() {
            add(Icon::Folder, "Paste here", Action::File(Op::Paste));
        }
        add(Icon::Folder, "New folder", Action::File(Op::NewFolder));
        if let Some(entry) = selected {
            let what = if entry.is_dir { "the folder" } else { "the file" };
            let question = format!("Delete {what} {}?", entry.name);
            let action = Box::new(Action::File(Op::Delete(entry.path.clone())));
            add(Icon::Trash, "Delete", Action::Menu(MenuKind::Confirm { question, action }));
        }
        items
    }

    pub fn perform(&mut self, op: Op) -> Result<Option<CopyJob>, String> {
        let text = |e: std::io::Error| e.to_string();
        match op {
            Op::Launch(..) => {}
            Op::Open(path) => self.open(path),
            Op::Copy(path) => self.clipboard = Some((path, false)),
            Op::Cut(path) => self.clipboard = Some((path, true)),
            Op::NewFolder => {
                let dir = self.dir.as_ref().ok_or("Open a drive first")?;
                let path = free_name(dir, "New Folder");
                fs::create_dir(path).map_err(text)?;
                self.refresh();
            }
            Op::Delete(path) => {
                if self.roots.iter().any(|r| r.path == path) {
                    return Err("A drive cannot be deleted".into());
                }
                let result = if path.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
                self.refresh();
                result.map_err(text)?;
            }
            Op::Paste => {
                let dir = self.dir.clone().ok_or("Open a drive first")?;
                let (source, cut) = self.clipboard.clone().ok_or("Nothing to paste")?;
                if dir.starts_with(&source) {
                    return Err("A folder cannot be pasted into itself".into());
                }
                let name = source.file_name().ok_or("Nothing to paste")?.to_string_lossy().into_owned();
                if cut {
                    self.clipboard = None;
                    if source.parent() == Some(dir.as_path()) {
                        return Ok(None);
                    }
                }
                let target = free_name(&dir, &name);
                // Moving within one drive is a rename.
                if cut && fs::rename(&source, &target).is_ok() {
                    self.refresh();
                    return Ok(None);
                }
                return CopyJob::new(&source, &target, cut).map(Some).map_err(text);
            }
        }
        Ok(None)
    }
}

/// `name` in `dir`, numbered if it is taken. Nothing is ever overwritten.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let mut path = dir.join(name);
    let mut number = 2;
    while path.exists() {
        path = dir.join(format!("{name} ({number})"));
        number += 1;
    }
    path
}

/// Copies a file or a tree over several frames.
pub struct CopyJob {
    pub total: u64,
    pub done: u64,
    pub name: String,
    files: Vec<(PathBuf, PathBuf)>,
    current: Option<(fs::File, fs::File, PathBuf)>,
    source: PathBuf,
    target: PathBuf,
    remove_source: bool,
    cancelled: bool,
    buffer: Vec<u8>,
}

impl CopyJob {
    fn new(source: &Path, target: &Path, remove_source: bool) -> std::io::Result<Self> {
        let mut files = Vec::new();
        let mut total = 0;
        let mut pending = vec![(source.to_path_buf(), target.to_path_buf())];
        while let Some((from, to)) = pending.pop() {
            let metadata = fs::metadata(&from)?;
            if metadata.is_dir() {
                fs::create_dir(&to)?;
                for (name, path, _) in library::list(&from)? {
                    pending.push((path, to.join(name)));
                }
            } else {
                total += metadata.len();
                files.push((from, to));
            }
        }
        Ok(Self {
            total,
            done: 0,
            name: String::new(),
            files,
            current: None,
            source: source.to_path_buf(),
            target: target.to_path_buf(),
            remove_source,
            cancelled: false,
            buffer: vec![0; CHUNK],
        })
    }

    pub fn cancel(&mut self) {
        self.cancelled = true;
    }

    fn advance(&mut self) -> std::io::Result<bool> {
        if self.current.is_none() {
            let Some((from, to)) = self.files.pop() else {
                return Ok(true);
            };
            self.name = from.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let input = fs::File::open(&from)?;
            let output = fs::File::create_new(&to)?;
            self.current = Some((input, output, to));
        }
        if let Some((input, output, _)) = &mut self.current {
            let read = input.read(&mut self.buffer)?;
            if read == 0 {
                self.current = None;
            } else {
                output.write_all(&self.buffer[..read])?;
                self.done += read as u64;
            }
        }
        Ok(false)
    }

    /// Copies one chunk. The message to show once the job has ended.
    pub fn step(&mut self) -> Option<String> {
        if self.cancelled {
            // Leave no half-written file behind; finished ones stay.
            if let Some((_, output, path)) = self.current.take() {
                drop(output);
                let _ = fs::remove_file(path);
            }
            return Some("Copy stopped".into());
        }
        match self.advance() {
            Ok(false) => None,
            Ok(true) if self.remove_source => {
                // Every file is at the target now.
                let removed = if self.source.is_dir() { fs::remove_dir_all(&self.source) } else { fs::remove_file(&self.source) };
                Some(match removed {
                    Ok(()) => "Moved".into(),
                    Err(error) => format!("Copied, but the original could not be removed: {error}"),
                })
            }
            Ok(true) => Some(format!("Copied to {}", self.target.display())),
            Err(error) => {
                self.cancelled = true;
                let _ = self.step();
                Some(format!("Copy failed: {error}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(job: Option<CopyJob>) {
        let mut job = job.expect("a copy job");
        while job.step().is_none() {}
    }

    #[test]
    fn pasting_copies_trees_and_never_overwrites() {
        let root = std::env::temp_dir().join(format!("flux-files-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/sub")).unwrap();
        fs::write(root.join("a/sub/one"), b"first").unwrap();
        fs::create_dir_all(root.join("b")).unwrap();

        let volume = Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 };
        let mut manager = FileManager::new(Some(root.join("b")), &[volume]);
        manager.perform(Op::Copy(root.join("a"))).unwrap();
        run(manager.perform(Op::Paste).unwrap());
        assert_eq!(fs::read(root.join("b/a/sub/one")).unwrap(), b"first");

        fs::write(root.join("b/a/sub/one"), b"changed").unwrap();
        run(manager.perform(Op::Paste).unwrap());
        assert_eq!(fs::read(root.join("b/a/sub/one")).unwrap(), b"changed");
        assert_eq!(fs::read(root.join("b/a (2)/sub/one")).unwrap(), b"first");

        manager.dir = Some(root.join("a/sub"));
        assert!(manager.perform(Op::Paste).is_err());
        assert!(manager.perform(Op::Delete(root.clone())).is_err());

        let mut picker = FileManager::picker(&[Volume { name: "Test".into(), root: root.clone(), total: 0, free: 0 }]);
        assert_eq!(picker.press(Button::X), None);
        picker.press(Button::A);
        assert_eq!(picker.press(Button::X), Some(Action::AddFolder(root.join("a"))));
        picker.press(Button::A);
        picker.press(Button::A);
        assert!(picker.entries.is_empty(), "files are not listed");
        assert_eq!(picker.press(Button::X), Some(Action::AddFolder(root.join("a/sub"))));
        fs::remove_dir_all(root).unwrap();
    }
}
