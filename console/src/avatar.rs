//! Loading the signed-in profile's Xbox avatar and its idle animation, on a
//! thread of its own so that the dashboard does not wait.
//!
//! The start-up values and the five texture callbacks are the ones the
//! console's own dashboard passes.
//!
//! The avatar system is started once and left running, and the memory it was
//! given is never taken back: freeing the buffers and shutting it down crashed
//! the console. The buffers are used again for the next avatar.
//!
//! Only loading happens here; the dashboard draws the avatar.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use flux_core::avatar::{Export, Puppet};
use flux_core::idle::{self, Clip, ClipId};
use flux_core::xenos::{self, Texture};
use xbox360::sys::xam::{self, Overlapped, UserIndex};
use xbox360::sys::xboxkrnl::{self, Kthread, PageProtection};

use crate::bootlog::BootLog;

const VERSION: u32 = 4;
const COORDINATE_SYSTEM: u32 = 1;
const PROCESSOR: u32 = 5;
const WORK_BYTES: u32 = 0x30_0000;
/// Every component but carried items.
const COMPONENTS: u32 = 0x0FFF;
const METADATA_BYTES: u32 = 1000;
const PENDING: u32 = 997;
/// Far more than an avatar needs; guards against a nonsense size.
const SIZE_LIMIT: u32 = 64 << 20;
/// A core the dashboard is not drawing on.
const PROCESSOR_MASK: u32 = 1 << 2;
/// Room for the system's animation structure, and for its data.
const CLIP_BYTES: u32 = 0x8000;
const CLIP_DATA_BYTES: u32 = 0x2_8000;
const STACK: usize = 512 << 10;

extern "C" fn tile(
    format: u32,
    width: u32,
    height: u32,
    level: u32,
    source_pitch: u32,
    capacity: u32,
    source: *const u8,
    destination: *mut u8,
) -> u32 {
    let Some(texture) = Texture::new(format | xenos::TILED, width, height) else { return 0 };
    if texture.required_bytes(level) > capacity || source.is_null() || destination.is_null() {
        return 0;
    }
    // SAFETY: the system passes a level's linear rows and its place in a
    // texture, as it does to the dashboard.
    unsafe { xenos::tile(texture, level, source, source_pitch, destination) };
    1
}

extern "C" fn untile(
    format: u32,
    width: u32,
    height: u32,
    level: u32,
    destination_pitch: u32,
    capacity: u32,
    source: *const u8,
    destination: *mut u8,
) -> u32 {
    // The destination is the linear form; the source is tiled.
    let (Some(linear), Some(tiled)) =
        (Texture::new(format & !xenos::TILED, width, height), Texture::new(format | xenos::TILED, width, height))
    else {
        return 0;
    };
    if linear.required_bytes(level) > capacity || source.is_null() || destination.is_null() {
        return 0;
    }
    // SAFETY: as for `tile`, the other way round.
    unsafe { xenos::untile(tiled, level, source, destination, destination_pitch) };
    1
}

extern "C" fn level_info(
    format: u32,
    width: u32,
    height: u32,
    level: u32,
    row_bytes: *mut u32,
    row_pitch: *mut u32,
    rows: *mut u32,
) {
    let info = Texture::new(format, width, height).map_or((0, 0, 0), |t| t.level_info(level));
    for (to, value) in [(row_bytes, info.0), (row_pitch, info.1), (rows, info.2)] {
        if !to.is_null() {
            // SAFETY: the system passes somewhere to put each number.
            unsafe { to.write(value) };
        }
    }
}

extern "C" fn mip_bytes(format: u32, width: u32, height: u32, levels: u32) -> u32 {
    Texture::new(format, width, height).map_or(0, |t| t.mip_bytes(levels))
}

extern "C" fn mip_offset(format: u32, width: u32, height: u32, level: u32) -> u32 {
    Texture::new(format, width, height).map_or(0, |t| t.mip_offset(level))
}

// The system calls these: they must keep the whole of its registers.
xbox360::sys::bridged!(tile_entry, tile);
xbox360::sys::bridged!(untile_entry, untile);
xbox360::sys::bridged!(level_info_entry, level_info);
xbox360::sys::bridged!(mip_bytes_entry, mip_bytes);
xbox360::sys::bridged!(mip_offset_entry, mip_offset);

/// A block of physical memory. It is never freed: see the top of the file.
struct Physical {
    address: u32,
    size: u32,
}

impl Physical {
    fn new(size: u32) -> Result<Self, String> {
        if size == 0 || size > SIZE_LIMIT {
            return Err(format!("a buffer of {size} bytes was asked for"));
        }
        // SAFETY: no pointers are passed.
        let address = unsafe { xboxkrnl::MmAllocatePhysicalMemory(0, size, PageProtection::READWRITE) };
        if address == 0 {
            return Err(format!("out of memory for {size} bytes"));
        }
        let new = Self { address, size };
        new.clear();
        Ok(new)
    }

    /// The buffer in `slot`, emptied, if it holds `size` bytes, or a new one.
    fn reuse(slot: &mut Option<Self>, size: u32) -> Result<&Self, String> {
        match slot {
            Some(old) if old.size >= size => old.clear(),
            _ => *slot = Some(Self::new(size)?),
        }
        slot.as_ref().ok_or_else(|| "no buffer".to_string())
    }

    fn clear(&self) {
        // SAFETY: the allocation is `size` writable bytes.
        unsafe { core::ptr::write_bytes(self.pointer(), 0, self.size as usize) };
    }

    fn pointer(&self) -> *mut u8 {
        self.address as usize as *mut u8
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the allocation is `size` initialised bytes.
        unsafe { core::slice::from_raw_parts(self.pointer(), self.size as usize) }
    }
}

/// Waits for an overlapped call, so that its buffers are filled before they
/// are read and stay alive until then.
///
/// These calls answer 0 once the work is only queued: the dashboard's own
/// library turns any answer that is not negative into "pending" and waits.
fn finish(status: u32, overlapped: Box<Overlapped>) -> Result<(), String> {
    if (status as i32) < 0 {
        return Err(format!("error {status:#x}"));
    }
    let started = Instant::now();
    let pointer: *const Overlapped = &*overlapped;
    loop {
        // SAFETY: the first word of the structure is its result, which the
        // system writes from another thread.
        let result = unsafe { core::ptr::read_volatile(pointer.cast::<u32>()) };
        if result != PENDING {
            // SAFETY: the seventh word is the extended error.
            let extended = unsafe { core::ptr::read_volatile(pointer.cast::<u32>().add(6)) };
            return if result == 0 { Ok(()) } else { Err(format!("error {result:#x} ({extended:#x})")) };
        }
        if started.elapsed() > Duration::from_secs(20) {
            // The system may still write to it.
            Box::leak(overlapped);
            return Err("the console did not answer".into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pending() -> Box<Overlapped> {
    // SAFETY: all zeroes is a valid overlapped with no event and no routine.
    let mut overlapped: Box<Overlapped> = Box::new(unsafe { core::mem::zeroed() });
    let first: *mut Overlapped = &mut *overlapped;
    // SAFETY: the first word is the result.
    unsafe { first.cast::<u32>().write(PENDING) };
    overlapped
}

struct Request {
    number: u32,
    slot: UserIndex,
    height: u32,
}

/// An answer, with the number of the request it is to.
type Answer = (u32, Option<Box<Puppet>>);

/// The thread that loads avatars, started when the first is asked for.
#[derive(Default)]
pub struct Avatars {
    worker: Option<(Sender<Request>, Receiver<Answer>)>,
    /// The request whose answer is wanted.
    number: u32,
    /// The answer is known to be that there is no avatar.
    none: bool,
}

impl Avatars {
    /// Asks for the avatar of the profile in `slot`, `height` pixels tall.
    pub fn request(&mut self, slot: Option<UserIndex>, height: u32) {
        self.number += 1;
        self.none = slot.is_none();
        let Some(slot) = slot else { return };
        if self.worker.is_none() {
            let (requests, wanted) = mpsc::channel();
            let (answers, given) = mpsc::channel();
            let started = std::thread::Builder::new().stack_size(STACK).spawn(move || work(&wanted, &answers));
            match started {
                Ok(_) => self.worker = Some((requests, given)),
                Err(error) => BootLog::append().line(&format!("avatar: no thread: {error}")),
            }
        }
        let request = Request { number: self.number, slot, height };
        self.none = !self.worker.as_ref().is_some_and(|(requests, _)| requests.send(request).is_ok());
    }

    /// The answer to the last request, once: `Some(None)` for no avatar.
    pub fn answer(&mut self) -> Option<Option<Box<Puppet>>> {
        if std::mem::take(&mut self.none) {
            return Some(None);
        }
        let (_, answers) = self.worker.as_ref()?;
        answers.try_iter().find_map(|(number, puppet)| (number == self.number).then_some(puppet))
    }
}

fn work(requests: &Receiver<Request>, answers: &Sender<Answer>) {
    // Loading takes a while: on a core of its own it does not slow the frames.
    let thread = xbox360::thread::current_object().raw() as usize as *mut Kthread;
    let mut previous = 0u32;
    // SAFETY: this thread's own object, and a live local.
    let _ = unsafe { xboxkrnl::KeSetAffinityThread(thread, PROCESSOR_MASK, &mut previous) };

    let mut system = System::default();
    while let Ok(mut request) = requests.recv() {
        // Only the latest is wanted.
        while let Ok(newer) = requests.try_recv() {
            request = newer;
        }
        let started = Instant::now();
        let (puppet, how) = match system.puppet(request.slot, request.height) {
            Ok(puppet) => (Some(Box::new(puppet)), "loaded".to_string()),
            Err(error) => (None, format!("none: {error}")),
        };
        BootLog::append().line(&format!("avatar: {how}, after {} ms", started.elapsed().as_millis()));
        if answers.send((request.number, puppet)).is_err() {
            break;
        }
    }
}

/// The avatar system, and the buffers it fills.
#[derive(Default)]
struct System {
    /// How starting it went: it is tried once.
    started: Option<Result<(), String>>,
    metadata: Option<Physical>,
    assets: Option<Physical>,
    gpu: Option<Physical>,
    /// The structure and the data of each clip loaded at once.
    clips: [(Option<Physical>, Option<Physical>); 3],
}

impl System {
    /// The avatar of the profile in `slot`, with its idle animation.
    fn puppet(&mut self, slot: UserIndex, height: u32) -> Result<Puppet, String> {
        self.started.get_or_insert_with(start).clone()?;
        let metadata = Physical::reuse(&mut self.metadata, METADATA_BYTES)?;
        let mut overlapped = pending();
        // SAFETY: the buffer is 1000 bytes, and it and the overlapped live
        // until the call is finished.
        let status = unsafe { xam::XamAvatarGetMetadataLocalUser(slot as u32, metadata.pointer(), &mut *overlapped) };
        finish(status, overlapped).map_err(|e| format!("its description: {e}"))?;
        BootLog::append().line(&format!("avatar: description read (the call answered {status:#x})"));
        if metadata.bytes()[..METADATA_BYTES as usize].iter().all(|&byte| byte == 0) {
            return Err("the profile has no avatar".into());
        }

        let (mut cpu_size, mut gpu_size) = (0u32, 0u32);
        // SAFETY: both pointers are to locals.
        let status = unsafe { xam::XamAvatarGetAssetsResultSize(COMPONENTS, &mut cpu_size, &mut gpu_size) };
        if status < 0 {
            return Err(format!("the sizes were not given ({status:#x})"));
        }
        let assets = Physical::reuse(&mut self.assets, cpu_size)?;
        let gpu = Physical::reuse(&mut self.gpu, gpu_size)?;
        BootLog::append().line("avatar: asking for its models");
        let mut overlapped = pending();
        // SAFETY: the buffers have the sizes asked for and, with the
        // overlapped, live until the call is finished.
        let status = unsafe {
            xam::XamAvatarGetAssets(metadata.pointer(), COMPONENTS, 0, assets.pointer(), gpu.pointer(), &mut *overlapped)
        };
        if let Err(error) = finish(status, overlapped) {
            // The system may not be done with them.
            (self.assets, self.gpu) = (None, None);
            return Err(format!("its models: {error}"));
        }
        let loaded = Export { assets: assets.bytes(), assets_base: assets.address, gpu: gpu.bytes(), gpu_base: gpu.address };

        let female = Puppet::is_female(&loaded).ok_or("its models could not be read")?;
        let mut clips = Vec::new();
        for (buffers, id) in self.clips.iter_mut().zip(idle::clips(female)) {
            match load_clip(buffers, id) {
                Ok(clip) => clips.push(clip),
                Err(error) => BootLog::append().line(&format!("avatar: clip {}: {error}", id.name())),
            }
        }
        // Without clips it can still stand there.
        Puppet::new(&loaded, &clips, height).ok_or_else(|| "its models could not be read".into())
    }
}

/// One of the console's animations.
fn load_clip(buffers: &mut (Option<Physical>, Option<Physical>), id: ClipId) -> Result<Clip, String> {
    let clip = Physical::reuse(&mut buffers.0, CLIP_BYTES)?;
    let data = Physical::reuse(&mut buffers.1, CLIP_DATA_BYTES)?;
    // SAFETY: the three words are inside the structure's buffer.
    unsafe {
        clip.pointer().add(22888).cast::<f32>().write(15.0);
        clip.pointer().add(22920).cast::<u32>().write(CLIP_DATA_BYTES);
        clip.pointer().add(22924).cast::<u32>().write(data.address);
    }
    let mut overlapped = pending();
    // SAFETY: the buffers are larger than the system writes and are never
    // freed.
    let status = unsafe { xam::XamAvatarLoadAnimation(&id.guid(), 0, clip.pointer(), &mut *overlapped) };
    finish(status, overlapped)?;
    Clip::parse(&clip.bytes()[..idle::STRUCTURE_BYTES], data.bytes()).ok_or_else(|| "it could not be read".into())
}

fn start() -> Result<(), String> {
    let work = Physical::new(WORK_BYTES)?;
    // The system keeps the table of functions.
    let functions: &'static [unsafe extern "C" fn(); 5] =
        Box::leak(Box::new([tile_entry, untile_entry, level_info_entry, mip_bytes_entry, mip_offset_entry]));
    BootLog::append().line("avatar: starting the system");
    // SAFETY: the functions have the signatures the system calls, and they
    // and the work buffer are there for as long as the program runs.
    let status = unsafe {
        xam::XamAvatarInitialize(VERSION, COORDINATE_SYSTEM, PROCESSOR, functions.as_ptr(), work.pointer(), WORK_BYTES)
    };
    if status < 0 {
        return Err(format!("the avatar system did not start ({status:#x})"));
    }
    Ok(())
}
