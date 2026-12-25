//! Loading the signed-in profile's Xbox avatar and saving what the console
//! hands back, so that the code that draws it can be written against it.
//!
//! The start-up values and the five texture callbacks are the ones the
//! console's own dashboard passes.

use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use flux_core::xenos::{self, Texture};
use xbox360::sys::xam::{self, Overlapped, UserIndex};
use xbox360::sys::xboxkrnl::{self, MemoryRegion, PageProtection};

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

/// What the callbacks were asked, for the log: they run on the system's
/// threads, where writing a file is not safe.
const RECORDS: usize = 96;
static CALLS: AtomicU32 = AtomicU32::new(0);
static RECORD: [[AtomicU32; 6]; RECORDS] = [const { [const { AtomicU32::new(0) }; 6] }; RECORDS];

fn record(values: [u32; 6]) {
    let index = CALLS.fetch_add(1, Ordering::Relaxed) as usize;
    if let Some(slot) = RECORD.get(index) {
        for (to, value) in slot.iter().zip(values) {
            to.store(value, Ordering::Relaxed);
        }
    }
}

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
    record([0, format, width, height, level, capacity]);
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
    record([1, format, width, height, level, capacity]);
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
    record([2, format, width, height, level, 0]);
    let info = Texture::new(format, width, height).map_or((0, 0, 0), |t| t.level_info(level));
    for (to, value) in [(row_bytes, info.0), (row_pitch, info.1), (rows, info.2)] {
        if !to.is_null() {
            // SAFETY: the system passes somewhere to put each number.
            unsafe { to.write(value) };
        }
    }
}

extern "C" fn mip_bytes(format: u32, width: u32, height: u32, levels: u32) -> u32 {
    record([3, format, width, height, levels, 0]);
    Texture::new(format, width, height).map_or(0, |t| t.mip_bytes(levels))
}

extern "C" fn mip_offset(format: u32, width: u32, height: u32, level: u32) -> u32 {
    record([4, format, width, height, level, 0]);
    Texture::new(format, width, height).map_or(0, |t| t.mip_offset(level))
}

// The system calls these: they must keep the whole of its registers.
xbox360::sys::bridged!(tile_entry, tile);
xbox360::sys::bridged!(untile_entry, untile);
xbox360::sys::bridged!(level_info_entry, level_info);
xbox360::sys::bridged!(mip_bytes_entry, mip_bytes);
xbox360::sys::bridged!(mip_offset_entry, mip_offset);

/// A block of physical memory, freed when dropped.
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
        // SAFETY: the allocation is `size` writable bytes.
        unsafe { core::ptr::write_bytes(address as usize as *mut u8, 0, size as usize) };
        Ok(Self { address, size })
    }

    fn pointer(&self) -> *mut u8 {
        self.address as usize as *mut u8
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the allocation is `size` initialised bytes.
        unsafe { core::slice::from_raw_parts(self.pointer(), self.size as usize) }
    }
}

impl Drop for Physical {
    fn drop(&mut self) {
        // SAFETY: the address came from the allocation above.
        unsafe { xboxkrnl::MmFreePhysicalMemory(MemoryRegion::CurrentProcess, self.address) };
    }
}

/// The log is flushed line by line: if the console stops, the last line says
/// where.
struct Log(File);

impl Log {
    fn line(&mut self, text: &str) {
        let _ = writeln!(self.0, "{text}");
        let _ = self.0.sync_all();
        println!("flux: avatar: {text}");
    }
}

/// Waits for an overlapped call, so that its buffers stay alive for it.
fn finish(status: u32, overlapped: Box<Overlapped>, log: &mut Log) -> Result<(), String> {
    if status != PENDING {
        log.line(&format!("returned {status:#x}"));
        return if status == 0 { Ok(()) } else { Err(format!("error {status:#x}")) };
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
            log.line(&format!("completed with {result:#x}, extended {extended:#x}"));
            return if result == 0 { Ok(()) } else { Err(format!("error {result:#x} ({extended:#x})")) };
        }
        if started.elapsed() > Duration::from_secs(20) {
            // The system may still write to it.
            Box::leak(overlapped);
            log.line("no answer after 20 seconds");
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

/// Loads the avatar of the profile in `slot` and saves it under `folder`.
pub fn export(slot: UserIndex, folder: &Path) -> Result<(), String> {
    fs::create_dir_all(folder).map_err(|e| format!("the folder could not be made: {e}"))?;
    let mut log = Log(File::create(folder.join("log.txt")).map_err(|e| format!("the log could not be made: {e}"))?);
    let outcome = load(slot, folder, &mut log);
    if let Err(error) = &outcome {
        log.line(&format!("stopped: {error}"));
    }
    outcome
}

fn load(slot: UserIndex, folder: &Path, log: &mut Log) -> Result<(), String> {
    CALLS.store(0, Ordering::Relaxed);
    let work = Physical::new(WORK_BYTES)?;
    let functions: [unsafe extern "C" fn(); 5] =
        [tile_entry, untile_entry, level_info_entry, mip_bytes_entry, mip_offset_entry];
    log.line("XamAvatarInitialize");
    // SAFETY: the functions have the signatures the system calls, and they
    // and the work buffer outlive it: it is shut down below.
    let status = unsafe {
        xam::XamAvatarInitialize(VERSION, COORDINATE_SYSTEM, PROCESSOR, functions.as_ptr(), work.pointer(), WORK_BYTES)
    };
    log.line(&format!("returned {status:#x}"));
    if status < 0 {
        return Err(format!("the avatar system did not start ({status:#x})"));
    }

    let outcome = fetch(slot, folder, log);

    let calls = CALLS.load(Ordering::Relaxed);
    log.line(&format!("texture calls: {calls} (function format width height level capacity)"));
    for slot in RECORD.iter().take(calls as usize) {
        let v = slot.each_ref().map(|v| v.load(Ordering::Relaxed));
        log.line(&format!("  {} {:#x} {} {} {} {}", v[0], v[1], v[2], v[3], v[4], v[5]));
    }
    log.line("XamAvatarShutdown");
    // SAFETY: nothing is in flight: every call above was waited for.
    let status = unsafe { xam::XamAvatarShutdown() };
    log.line(&format!("returned {status:#x}"));
    outcome
}

fn fetch(slot: UserIndex, folder: &Path, log: &mut Log) -> Result<(), String> {
    let save = |name: &str, bytes: &[u8]| {
        fs::write(folder.join(name), bytes).map_err(|e| format!("{name} could not be written: {e}"))
    };

    let metadata = Physical::new(METADATA_BYTES)?;
    log.line("XamAvatarGetMetadataLocalUser");
    let mut overlapped = pending();
    // SAFETY: the buffer is 1000 bytes, and it and the overlapped live until
    // the call is finished.
    let status = unsafe { xam::XamAvatarGetMetadataLocalUser(slot as u32, metadata.pointer(), &mut *overlapped) };
    finish(status, overlapped, log)?;
    save("metadata.bin", metadata.bytes())?;

    let (mut cpu_size, mut gpu_size) = (0u32, 0u32);
    log.line("XamAvatarGetAssetsResultSize");
    // SAFETY: both pointers are to locals.
    let status = unsafe { xam::XamAvatarGetAssetsResultSize(COMPONENTS, &mut cpu_size, &mut gpu_size) };
    log.line(&format!("returned {status:#x}: {cpu_size} and {gpu_size} bytes"));
    if status < 0 {
        return Err(format!("the sizes were not given ({status:#x})"));
    }

    let result = Physical::new(cpu_size)?;
    let gpu = Physical::new(gpu_size)?;
    log.line("XamAvatarGetAssets");
    let mut overlapped = pending();
    // SAFETY: the buffers have the sizes asked for and, with the overlapped,
    // live until the call is finished.
    let status = unsafe {
        xam::XamAvatarGetAssets(metadata.pointer(), COMPONENTS, 0, result.pointer(), gpu.pointer(), &mut *overlapped)
    };
    if let Err(error) = finish(status, overlapped, log) {
        // A call that never finished may still be writing.
        if error.contains("did not answer") {
            core::mem::forget((result, gpu, metadata));
        }
        return Err(error);
    }
    // The addresses, to follow the pointers inside on another machine.
    save("info.txt", format!("result={:#x} {cpu_size}\ngpu={:#x} {gpu_size}\n", result.address, gpu.address).as_bytes())?;
    save("assets.bin", result.bytes())?;
    save("gpu.bin", gpu.bytes())?;
    log.line("saved");
    Ok(())
}
