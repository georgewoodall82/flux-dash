//! A file kept in pieces. The console's drives are FAT, which holds no file of
//! 4 GiB or more, and a disc image is bigger than that however it comes.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

/// How big the pieces of what Flux downloads are.
pub const PIECE: u64 = 1 << 30;
/// How much is read at once by [`Ahead`].
const BLOCK: usize = 4 << 20;
/// Blocks that may be read and not yet asked for.
const WAITING: usize = 2;

/// Where such a file is, and how it is cut.
#[derive(Clone, Debug)]
pub struct Pieces {
    base: PathBuf,
    /// Bytes in each but the last. `None` for one file, which is `base` itself.
    size: Option<u64>,
}

impl Pieces {
    /// Pieces of `size` bytes, named `base` with `.00`, `.01` and so on after.
    pub fn new(base: PathBuf, size: u64) -> Pieces {
        Pieces { base, size: Some(size.max(1)) }
    }

    /// A file that is not cut at all.
    pub fn whole(path: PathBuf) -> Pieces {
        Pieces { base: path, size: None }
    }

    fn path(&self, piece: u64) -> PathBuf {
        match self.size {
            Some(_) => {
                let mut name = self.base.clone().into_os_string();
                name.push(format!(".{piece:02}"));
                name.into()
            }
            None => self.base.clone(),
        }
    }

    /// Whether any of it is there.
    pub fn exists(&self) -> bool {
        self.path(0).is_file()
    }

    /// The bytes there are, from the start: a piece that is short ends them.
    pub fn length(&self) -> u64 {
        let mut length = 0;
        for piece in 0.. {
            let Ok(found) = fs::metadata(self.path(piece)) else { break };
            length += found.len();
            if self.size.is_none_or(|size| found.len() != size) {
                break;
            }
        }
        length
    }

    pub fn remove(&self) {
        for piece in 0.. {
            if fs::remove_file(self.path(piece)).is_err() {
                break;
            }
        }
    }

    /// Writes on from the end of what is there.
    pub fn append(&self) -> Writer {
        Writer { pieces: self.clone(), at: self.length(), file: None }
    }

    /// Reads all of what is there as one file.
    pub fn read(&self) -> Reader {
        Reader { pieces: self.clone(), length: self.length(), at: 0, open: None }
    }

    /// The same, read ahead on a thread of its own, which first runs `place`.
    pub fn ahead(&self, place: Option<fn()>) -> Ahead {
        Ahead { pieces: self.clone(), place, length: self.length(), at: 0, start: 0, block: Vec::new(), coming: None }
    }
}

pub struct Writer {
    pieces: Pieces,
    at: u64,
    file: Option<File>,
}

impl Writer {
    pub fn sync(&mut self) -> io::Result<()> {
        self.file.as_ref().map_or(Ok(()), File::sync_all)
    }
}

impl Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let (piece, room) = match self.pieces.size {
            Some(size) => (self.at / size, size - self.at % size),
            None => (0, u64::MAX),
        };
        let file = match &mut self.file {
            Some(file) => file,
            empty => {
                let path = self.pieces.path(piece);
                // A new piece replaces whatever an old attempt left.
                let starting = self.pieces.size.is_some_and(|size| self.at.is_multiple_of(size)) || self.at == 0;
                let file = if starting { File::create(path)? } else { OpenOptions::new().append(true).open(path)? };
                empty.insert(file)
            }
        };
        let take = (bytes.len() as u64).min(room) as usize;
        file.write_all(&bytes[..take])?;
        self.at += take as u64;
        if take as u64 == room {
            file.sync_all()?;
            self.file = None;
        }
        Ok(take)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), File::flush)
    }
}

pub struct Reader {
    pieces: Pieces,
    length: u64,
    at: u64,
    open: Option<(u64, File)>,
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.length || out.is_empty() {
            return Ok(0);
        }
        let (piece, within, room) = match self.pieces.size {
            Some(size) => (self.at / size, self.at % size, size - self.at % size),
            None => (0, self.at, u64::MAX),
        };
        if self.open.as_ref().is_none_or(|(open, _)| *open != piece) {
            self.open = Some((piece, File::open(self.pieces.path(piece))?));
        }
        let Some((_, file)) = self.open.as_mut() else {
            return Ok(0);
        };
        let take = (out.len() as u64).min(room).min(self.length - self.at) as usize;
        file.seek(SeekFrom::Start(within))?;
        let read = file.read(&mut out[..take])?;
        if read == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a piece of the download is missing"));
        }
        self.at += read as u64;
        Ok(read)
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek to before the start"))?;
        Ok(self.at)
    }
}

/// Fills `block` from `reader`, as far as there is anything to fill it with.
fn fill(reader: &mut Reader, block: &mut Vec<u8>) -> io::Result<()> {
    block.resize(BLOCK, 0);
    let mut filled = 0;
    while filled < block.len() {
        match reader.read(&mut block[filled..])? {
            0 => break,
            read => filled += read,
        }
    }
    block.truncate(filled);
    Ok(())
}

/// Reads in long runs, ahead of what is asked for. A drive that is being
/// written to at the same time then moves between the two far less often, and
/// whoever reads does not wait for it.
pub struct Ahead {
    pieces: Pieces,
    place: Option<fn()>,
    length: u64,
    at: u64,
    /// The block being given out, and where it starts.
    start: u64,
    block: Vec<u8>,
    coming: Option<Coming>,
}

/// The thread reading ahead, the blocks from it and the way to give them back.
struct Coming {
    blocks: Receiver<io::Result<Vec<u8>>>,
    used: Sender<Vec<u8>>,
    thread: JoinHandle<()>,
}

impl Ahead {
    /// Starts reading from where this is now.
    fn start_reading(&mut self) -> io::Result<()> {
        self.stop_reading();
        let (send, blocks) = mpsc::sync_channel(WAITING);
        let (used, spare) = mpsc::channel::<Vec<u8>>();
        let (mut reader, place) = (self.pieces.read(), self.place);
        reader.seek(SeekFrom::Start(self.at))?;
        let thread = std::thread::Builder::new().stack_size(128 << 10).spawn(move || {
            if let Some(place) = place {
                place();
            }
            loop {
                let mut block = spare.try_recv().unwrap_or_default();
                let read = fill(&mut reader, &mut block);
                let last = read.is_err() || block.is_empty();
                if send.send(read.map(|()| block)).is_err() || last {
                    break;
                }
            }
        })?;
        (self.start, self.coming) = (self.at, Some(Coming { blocks, used, thread }));
        self.block.clear();
        Ok(())
    }

    /// Ends the thread, so that the file is no longer held open.
    fn stop_reading(&mut self) {
        if let Some(Coming { blocks, used, thread }) = self.coming.take() {
            drop((blocks, used));
            let _ = thread.join();
        }
    }
}

impl Drop for Ahead {
    fn drop(&mut self) {
        self.stop_reading();
    }
}

impl Read for Ahead {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.at >= self.length || out.is_empty() {
            return Ok(0);
        }
        loop {
            let end = self.start + self.block.len() as u64;
            if (self.start..end).contains(&self.at) {
                let within = (self.at - self.start) as usize;
                let take = out.len().min(self.block.len() - within);
                out[..take].copy_from_slice(&self.block[within..within + take]);
                self.at += take as u64;
                return Ok(take);
            }
            if self.at != end || self.coming.is_none() {
                self.start_reading()?;
            }
            let Some(coming) = &self.coming else { return Ok(0) };
            let gone = || io::Error::other("reading the download stopped");
            let block = coming.blocks.recv().map_err(|_| gone())??;
            if block.is_empty() {
                return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "a piece of the download is missing"));
            }
            self.start += self.block.len() as u64;
            let _ = coming.used.send(std::mem::replace(&mut self.block, block));
        }
    }
}

impl Seek for Ahead {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
            SeekFrom::End(by) => self.length.checked_add_signed(by),
        };
        self.at = at.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "a seek to before the start"))?;
        Ok(self.at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_a_file_in_pieces_and_carries_on_with_it() {
        let folder = std::env::temp_dir().join(format!("flux-pieces-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let pieces = Pieces::new(folder.join("a.zip"), 10);
        let bytes: Vec<u8> = (0..57).collect();
        assert!(!pieces.exists());
        let mut writer = pieces.append();
        writer.write_all(&bytes[..24]).unwrap();
        drop(writer);
        assert_eq!(pieces.length(), 24);
        pieces.append().write_all(&bytes[24..]).unwrap();
        assert_eq!(pieces.length(), 57);
        assert!(folder.join("a.zip.05").is_file() && !folder.join("a.zip.06").is_file());

        let mut read = Vec::new();
        pieces.read().read_to_end(&mut read).unwrap();
        assert_eq!(read, bytes);
        let mut reader = pieces.read();
        assert_eq!(reader.seek(SeekFrom::End(-49)).unwrap(), 8);
        let mut some = [0; 5];
        reader.read_exact(&mut some).unwrap();
        assert_eq!(some, [8, 9, 10, 11, 12]);

        pieces.remove();
        assert_eq!(pieces.length(), 0);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn reads_the_same_ahead() {
        let folder = std::env::temp_dir().join(format!("flux-ahead-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        // More than two blocks, over pieces that do not end where blocks do.
        let pieces = Pieces::new(folder.join("a.zip"), 3_000_000);
        let bytes: Vec<u8> = (0..2 * BLOCK as u32 + 12_345).map(|i| (i % 251) as u8 ^ (i >> 13) as u8).collect();
        pieces.append().write_all(&bytes).unwrap();

        let mut ahead = pieces.ahead(None);
        let mut read = Vec::new();
        ahead.read_to_end(&mut read).unwrap();
        assert!(read == bytes);
        // Back, on within a block, and far enough on to start over.
        for at in [5, 900, BLOCK as u64 + 7, 100, 2 * BLOCK as u64 + 12_000] {
            assert_eq!(ahead.seek(SeekFrom::Start(at)).unwrap(), at);
            let mut some = [0; 300];
            ahead.read_exact(&mut some).unwrap();
            assert_eq!(some[..], bytes[at as usize..at as usize + 300]);
        }
        assert_eq!(ahead.seek(SeekFrom::End(0)).unwrap(), bytes.len() as u64);
        assert_eq!(ahead.read(&mut [0; 4]).unwrap(), 0);
        drop(ahead);
        fs::remove_dir_all(&folder).unwrap();
    }
}
