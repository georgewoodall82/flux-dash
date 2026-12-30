//! The in-game trainer menu: a system module the dashboard loads just before a
//! trainer. While the trainer is loaded the Guide has its cheats (`guide.rs`).
//! It unloads itself once the trainer has gone.

#![no_std]
#![no_main]

mod guide;

use core::panic::PanicInfo;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::time::Duration;

use flux_menu::{Cheat, MAGIC, MAX_CHEATS, TRAINER};
use xbox360::module::{Ordinal, module_handle, resolve_export};
use xbox360::sys::xboxkrnl::{self, DllEntryReason};
use xbox360::thread;
use xbox360::xam::title;

/// How often the trainer is looked for.
const TICK: u32 = 100;
/// How long a trainer is waited for, and how long after it has gone the module
/// stays, both in milliseconds.
const APPEARS: u32 = 90_000;
const GONE: u32 = 10_000;
/// Where trainers are linked to lie: what switches a cheat must be in there.
const TRAINERS: core::ops::Range<usize> = 0x9102_0000..0x9110_0000;
/// Where a trainer's block says how many cheats it has, and where they are:
/// 16 bytes each, with its flag, name and switch after the first word.
const COUNT: usize = 0xE4;
const ENTRIES: usize = 0xE8;

/// The dashboard's own title id.
static DASHBOARD: AtomicU32 = AtomicU32::new(0);
/// The dashboard has asked again, so the next trainer is waited for afresh.
static ASKED: AtomicBool = AtomicBool::new(false);

/// Ends the thread: the game carries on without the menu.
fn stop() -> ! {
    // SAFETY: nothing that another thread uses lives on this one's stack.
    unsafe { xboxkrnl::ExTerminateThread(1) }
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    stop()
}

/// Export 1: the dashboard saying that it is about to load a trainer.
extern "C" fn start(magic: u32, dashboard: u32) -> u32 {
    if magic != MAGIC {
        return 0;
    }
    DASHBOARD.store(dashboard, Ordering::Release);
    ASKED.store(true, Ordering::Release);
    1
}
xbox360::sys::export!(1, start);

/// Export 2: where to log what is done in the Guide, as an object path.
extern "C" fn log(path: *const u8, length: u32) -> u32 {
    guide::log_path(path, length as usize);
    1
}
xbox360::sys::export!(2, log);

fn pause(millis: u32) {
    thread::sleep(Duration::from_millis(millis.into()));
}

/// Whether an address may be read: among the trainers, or mapped anywhere.
/// (Xenia does not count a module's own memory as mapped.)
fn mapped(address: usize) -> bool {
    TRAINERS.contains(&address) || address != 0 && xboxkrnl::MmIsAddressValid(address as u32).get()
}

fn word(address: usize) -> Option<u32> {
    // SAFETY: the address is mapped and a word's own.
    (address % 4 == 0 && mapped(address)).then(|| unsafe { core::ptr::read_volatile(address as *const u32) })
}

/// The loaded trainer's cheats and what switches each.
struct Table {
    cheats: [Cheat; MAX_CHEATS],
    switches: [usize; MAX_CHEATS],
    count: usize,
}

impl Table {
    const EMPTY: Self = Self { cheats: [Cheat::NONE; MAX_CHEATS], switches: [0; MAX_CHEATS], count: 0 };

    /// Asks the trainer for its cheats as they are now. `None` if it is gone.
    fn read(&mut self) -> Option<()> {
        self.count = 0;
        // SAFETY: a trainer unloads only itself, seconds after its game has
        // gone, and the handle is not kept.
        let module = unsafe { module_handle(TRAINER) }.ok()?;
        let export = resolve_export(module, Ordinal::new(6)?).ok()?;
        // SAFETY: the sixth export of an XYZEngine trainer takes nothing and
        // gives the block that describes it, with its flags brought up to date.
        let block = unsafe { core::mem::transmute::<*const (), unsafe extern "C" fn() -> u32>(export.as_ptr()) };
        // SAFETY: as above.
        let block = unsafe { block() } as usize;
        let count = (word(block + COUNT)? as usize).min(MAX_CHEATS);
        for n in 0..count {
            let entry = block + ENTRIES + n * 16;
            let mut cheat = Cheat::new(word(entry + 4)? != 0);
            let name = word(entry + 8)? as usize;
            for at in 0..flux_menu::NAME {
                let address = name + at * 2;
                // SAFETY: each unit's address is checked before it is read.
                let unit = if name % 2 == 0 && mapped(address) { unsafe { *(address as *const u16) } } else { 0 };
                if unit == 0 {
                    break;
                }
                cheat.push(unit);
            }
            if cheat.name().is_empty() {
                "Cheat".encode_utf16().for_each(|unit| cheat.push(unit));
            }
            let switch = word(entry + 12)? as usize;
            *self.cheats.get_mut(n)? = cheat;
            *self.switches.get_mut(n)? = if switch % 4 == 0 && TRAINERS.contains(&switch) { switch } else { 0 };
        }
        self.count = count;
        Some(())
    }

    fn cheats(&self) -> &[Cheat] {
        self.cheats.get(..self.count).unwrap_or_default()
    }

    /// Has the trainer switch a cheat over. Its flag changes a moment later.
    fn ask(&mut self, at: usize) {
        let Some(&switch) = self.switches.get(at).filter(|&&switch| switch != 0) else { return };
        // SAFETY: the trainer was there when the table was read just now, and
        // this address is inside it: its switch for this cheat.
        let run = unsafe { core::mem::transmute::<usize, unsafe extern "C" fn() -> u32>(switch) };
        // SAFETY: as above.
        unsafe { run() };
    }
}

/// Whether a title is a game the menu belongs in: not the dashboard that
/// loaded it, and not one of the console's own.
fn game() -> bool {
    title::current_title().is_some_and(|id| id.get() != DASHBOARD.load(Ordering::Acquire) && id.get() & 0xFFFF_0000 != 0xFFFE_0000)
}

extern "C" fn watch(module: u32) -> u32 {
    let mut seen = false;
    let mut waited = 0;
    loop {
        pause(TICK);
        if ASKED.swap(false, Ordering::AcqRel) {
            (seen, waited) = (false, 0);
            // Both are this thread's to do: a file the dashboard's opened
            // would be closed with it.
            guide::open_log();
            guide::install();
        }
        // SAFETY: the handle is not used.
        if unsafe { module_handle(TRAINER) }.is_ok() {
            (seen, waited) = (true, 0);
            continue;
        }
        waited += TICK;
        // Not while anything of its own is still up in the Guide.
        if waited >= if seen { GONE } else { APPEARS } && guide::remove() {
            break;
        }
    }
    // DashLaunch loads with a hold of its own, which would leave the image in
    // memory with no thread. The trainers put their load count, a halfword at
    // 0x40 of their loader entry, down to one before they unload, and so does
    // this.
    // SAFETY: the module handle is the address of its own loader entry.
    unsafe { core::ptr::write_volatile((module as usize + 0x40) as *mut u16, 1) };
    // SAFETY: the module is this thread's own, and this is its only thread:
    // the call does not return.
    unsafe { xboxkrnl::XexUnloadImageAndExitThread(module, 0) }
}
xbox360::thread_entry!(WATCH = watch);

extern "C" fn module_main(module: u32, reason: u32, _reserved: u32) -> u32 {
    if !matches!(DllEntryReason::from_raw(reason), Some(DllEntryReason::ProcessAttach)) {
        return 1;
    }
    // In the system process, which keeps it when the dashboard gives way to
    // the game.
    u32::from(thread::Builder::new().system_process().spawn_entry(WATCH, module).is_ok())
}
xbox360::sys::bridged!(#[unsafe(no_mangle)] pub _start, module_main);
