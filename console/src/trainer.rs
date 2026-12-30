//! Starting a trainer just before its game: DashLaunch loads it as a system
//! module, which stays loaded as the title changes, and its second export is
//! given a bit for each cheat wanted. It then waits for its game, and unloads
//! itself once that has ended. It gives up on a title that is not its game
//! after some seconds, so this is the last thing done before leaving.

use std::ffi::{CStr, CString};
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use xbox360::dashlaunch;
use xbox360::module::{ModuleHandle, Ordinal, module_handle, resolve_export};
use xbox360::sys::xboxkrnl;

use crate::bootlog::BootLog;

/// What a trainer is copied to beside Flux, so that its module has a known
/// name.
const NAME: &str = "FluxTrainer.xex";
/// Trainers that may still be loaded: ours, omni360's and Aurora's. All are
/// linked to the same address, so only one can be.
const LOADED: [&CStr; 3] = [c"FluxTrainer.xex", c"Omni360Trainer.xex", c"dll.aurora.trainer"];
/// How long one is given to unload itself.
const UNLOADING: Duration = Duration::from_secs(12);
/// How long DashLaunch is given to answer.
const ANSWER: Duration = Duration::from_secs(5);
/// The menu module itself, which the build puts here.
const MENU: &[u8] = include_bytes!("FluxMenu.xex");
/// Flux's own title id, over which the menu does not open.
const TITLE_ID: u32 = 0x464C_5558;
/// What a trainer is to be told first.
const MAGIC: u32 = 0x4155_4F41;

fn loaded(name: &CStr) -> bool {
    // SAFETY: the handle is not used.
    unsafe { module_handle(name) }.is_ok()
}

/// Where Flux is, as an object path. DashLaunch knows nothing of `game:`, which
/// is this title's own name for its folder: the running file's path says where
/// that is.
fn own_folder() -> Result<String, String> {
    let mut own = [0; 256];
    let length = xboxkrnl::ExLoadedImageName.get().map_or(0, |name| name.copy_to(&mut own));
    let own = std::str::from_utf8(&own[..length]).unwrap_or_default();
    let folder = own.rsplit_once('\\').map(|(folder, _)| folder).filter(|folder| folder.starts_with(r"\Device\"));
    folder.map(str::to_string).ok_or_else(|| format!("Flux's own folder is not known: it runs from {own:?}"))
}

/// Has DashLaunch load `bytes` as a system module from a file called `name`
/// beside Flux, and gives its export `ordinal`.
fn load(log: &mut BootLog, home: &Path, name: &str, module: &CStr, bytes: &[u8], ordinal: u16) -> Result<*const (), String> {
    if !loaded(module) {
        std::fs::write(home.join(name), bytes).map_err(|e| format!("it could not be copied: {e}"))?;

        let folder = own_folder()?;
        let path = CString::new(format!(r"{folder}\{name}")).map_err(|_| "its path cannot be used".to_string())?;
        log.line(&format!("trainer: loading {}", path.to_string_lossy()));

        // On a thread of its own, which is left to it should it never answer.
        let (send, answer) = mpsc::channel();
        std::thread::Builder::new()
            .stack_size(64 << 10)
            .spawn(move || {
                let _ = send.send(dashlaunch::start_system_module(&path));
            })
            .map_err(|e| format!("no thread to load it on: {e}"))?;
        let status = answer.recv_timeout(ANSWER).map_err(|_| "DashLaunch did not answer".to_string())?;
        let status = status.ok_or_else(|| "DashLaunch is not running".to_string())?;
        log.line(&format!("trainer: DashLaunch gave {:#010x}", status.0));
    }
    // SAFETY: a trainer stays loaded while the title is not yet its game, and
    // the menu while its trainer is waited for, both for longer than it takes
    // to start them.
    let module: ModuleHandle = unsafe { module_handle(module) }.map_err(|_| "it did not load".to_string())?;
    let ordinal = Ordinal::new(ordinal).ok_or("no such export")?;
    let address = resolve_export(module, ordinal).map_err(|_| "it has no start export".to_string())?;
    Ok(address.as_ptr())
}

/// Loads the module that puts the trainer's cheats in the Guide.
fn start_menu(log: &mut BootLog, home: &Path) -> Result<(), String> {
    let address = load(log, home, flux_menu::FILE, flux_menu::MODULE, MENU, 1)?;
    // Where it writes what it does in the Guide, before it is told to start.
    // SAFETY: it stays loaded while its trainer is waited for.
    let module = unsafe { module_handle(flux_menu::MODULE) }.map_err(|_| "it did not load".to_string())?;
    if let (Some(Ok(export)), Ok(folder)) = (Ordinal::new(2).map(|ordinal| resolve_export(module, ordinal)), own_folder()) {
        let path = format!(r"{folder}\{}", flux_menu::LOG);
        // SAFETY: the menu's second export is a function of this signature,
        // which copies the path.
        let tell = unsafe { core::mem::transmute::<*const (), unsafe extern "C" fn(*const u8, u32) -> u32>(export.as_ptr()) };
        // SAFETY: as above.
        unsafe { tell(path.as_ptr(), path.len() as u32) };
    }
    // SAFETY: the menu's first export is a function of this signature.
    let run = unsafe { core::mem::transmute::<*const (), unsafe extern "C" fn(u32, u32) -> u32>(address) };
    // SAFETY: it takes its arguments by value.
    if unsafe { run(flux_menu::MAGIC, TITLE_ID) } == 0 {
        return Err("it would not start".to_string());
    }
    log.line("trainer: its menu is in the Guide");
    Ok(())
}

/// Loads the trainer at `trainer` and turns on the cheats whose bits are set,
/// with a menu for them in the Guide if `menu` is on. `home` is Flux's own
/// folder, as it names it.
pub fn start(log: &mut BootLog, home: &Path, trainer: &Path, cheats: u32, menu: bool) -> Result<(), String> {
    let waiting = Instant::now();
    while let Some(name) = LOADED.iter().find(|name| loaded(name)) {
        if waiting.elapsed() >= UNLOADING {
            return Err(format!("{} is still loaded", name.to_string_lossy()));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    // The menu first, as the trainer gives up on a title that is not its game.
    // A game is still worth starting without it.
    if menu
        && let Err(why) = start_menu(log, home)
    {
        log.line(&format!("trainer: no menu in the game, {why}"));
    }
    let bytes = std::fs::read(trainer).map_err(|e| format!("it could not be read: {e}"))?;
    let address = load(log, home, NAME, LOADED[0], &bytes, 2)?;
    // SAFETY: the second export of an XYZEngine trainer is a function of this
    // signature.
    let run = unsafe { core::mem::transmute::<*const (), unsafe extern "C" fn(u32, u32, u32) -> u32>(address) };
    // SAFETY: it takes its arguments by value.
    if unsafe { run(MAGIC, cheats, 0) } == 0 {
        return Err("it would not start".to_string());
    }
    log.line(&format!("trainer: started with cheats {cheats:08x}"));
    Ok(())
}
