//! The console as `flux_core` sees it.

use crate::bootlog::{self, BootLog};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::ffi::{CStr, CString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use flux_core::formats;
use flux_core::setup;
use flux_core::sound::{Pcm, Sound};
use flux_core::input::PadState;
use flux_core::platform::{Exit, LaunchKind, Platform, Profile, SystemInfo, Temperatures, Volume};
use xbox360_audio::{Clip, Output};
use xbox360::sys::xam::{self, UserIndex, XnCaller};
use xbox360::sys::xboxkrnl::{self, FirmwareRequest, Kthread};
use xbox360::dashlaunch;
use xbox360::raw_volume::RawVolume;
use xbox360::xam::user::{self, SigninKind};

use crate::avatar::Avatars;
use flux_core::avatar::Puppet;
use crate::profile;

/// The first hardware thread of the third core, which the dashboard does not
/// draw on.
const WORKER_MASK: u32 = 1 << 4;
/// The other one of that core, for work that mostly waits, such as downloads:
/// it leaves the thread beside it to read pictures.
const BACKGROUND_MASK: u32 = 1 << 5;
/// The second hardware thread of the second core.
const SECOND_LOADER_MASK: u32 = 1 << 3;

/// The first hardware thread of the second core, which frames are sent from.
const SENDER_MASK: u32 = 1 << 2;

/// Moves the running thread to where frames are sent from.
pub fn to_sender_core() {
    move_to(SENDER_MASK);
}

/// How long with nothing to log before what has been logged is flushed.
const QUIET: Duration = Duration::from_secs(3);

/// A thread that writes the lines sent to it to `boot.log`, those that have
/// gathered all at once. It flushes only once things are quiet: a flush waits
/// for all else being written to the drive, which may be slow.
fn start_notes() -> Option<Sender<String>> {
    let (send, lines) = mpsc::channel::<String>();
    std::thread::Builder::new()
        .stack_size(64 << 10)
        .spawn(move || {
            move_to(WORKER_MASK);
            let mut unflushed = false;
            loop {
                let line = if unflushed {
                    match lines.recv_timeout(QUIET) {
                        Ok(line) => line,
                        Err(RecvTimeoutError::Timeout) => {
                            BootLog::append().flush();
                            unflushed = false;
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                } else {
                    let Ok(line) = lines.recv() else { break };
                    line
                };
                let mut batch = vec![line];
                batch.extend(lines.try_iter());
                BootLog::append().lines(&batch);
                unflushed = true;
            }
        })
        .ok()?;
    Some(send)
}

/// Moves the running thread to the hardware threads in `mask`.
fn move_to(mask: u32) {
    let thread = xbox360::thread::current_object().raw() as usize as *mut Kthread;
    let mut previous = 0u32;
    // SAFETY: this thread's own object, and a live local.
    let _ = unsafe { xboxkrnl::KeSetAffinityThread(thread, mask, &mut previous) };
}

/// The drives looked at, by kernel object name.
const DRIVES: [(&str, &str); 5] = [
    ("Hard drive", r"\Device\Harddisk0\Partition1\"),
    ("USB 1", r"\Device\Mass0\"),
    ("USB 2", r"\Device\Mass1\"),
    ("USB 3", r"\Device\Mass2\"),
    ("Memory unit", r"\Device\Mu0\"),
];
const DISC: &str = r"\Device\Cdrom0\";
/// The hard drive's partition for the Original Xbox emulator.
const COMPAT: &str = r"\Device\Harddisk0\SystemPartition\";

/// That partition's device, past whatever is on it.
struct Raw(RawVolume);

impl setup::Sectors for Raw {
    fn read(&mut self, at: u64, into: &mut [u8]) -> std::io::Result<()> {
        self.0.read_at(at, into).map_err(|error| std::io::Error::other(format!("{error:?}")))
    }

    fn write(&mut self, at: u64, from: &[u8]) -> std::io::Result<()> {
        self.0.write_at(at, from).map_err(|error| std::io::Error::other(format!("{error:?}")))
    }
}

/// Makes the emulator's partition where there is none.
fn format_compat() -> Result<(), String> {
    let volume = RawVolume::open(COMPAT.trim_end_matches('\\').as_bytes()).map_err(|error| format!("this drive has no such partition ({error:?})"))?;
    // Any number serves to tell one volume from another.
    let id = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |since| since.as_nanos() as u32);
    let done = setup::format_partition(&mut Raw(volume), id);
    BootLog::append().line(&format!("Original Xbox partition: {}", done.as_ref().map_or_else(Clone::clone, |()| "formatted".to_string())));
    done
}

/// The console's own program for starting Indie games, which comes with the
/// dashboard. The second name is the one DashLaunch reaches it by.
const INDIE_LAUNCHERS: [&str; 2] = [r"\Device\Harddisk0\SystemExtPartition\32000100\Xna_TitleLauncher.xex", r"\sep\32000100\Xna_TitleLauncher.xex"];
/// How long the console may take to end the title for a package's game.
const PACKAGE_WAIT: Duration = Duration::from_secs(30);
/// Where the dashboard was started from.
pub const HOME: &str = r"game:\";

/// What to do once the dashboard has let go of the screen.
pub enum Leave {
    Title(CString),
    Package(CString),
    /// An Indie game: the launcher, and what it is told.
    Indie(CString, [u8; 52]),
    Dashboard,
    /// Past DashLaunch's default, which would be this program again.
    StockDashboard,
    Restart,
    PowerOff,
}

impl Leave {
    pub fn go(self) {
        match self {
            Self::Title(path) => xbox360::title::launch(&path),
            Self::Package(path) => start_package(&path),
            Self::Indie(launcher, data) => start_indie(&launcher, &data),
            Self::Dashboard => xbox360::title::return_to_dashboard(),
            Self::StockDashboard => xbox360::title::launch(c"\\SystemRoot\\dash.xex"),
            Self::Restart => xbox360::console::return_to_firmware(FirmwareRequest::Reboot),
            Self::PowerOff => xbox360::console::return_to_firmware(FirmwareRequest::PowerDown),
        }
    }
}

/// Starts the game in the package at `path`. The console ends the title
/// without giving it a chance to stop the graphics chip, so the display must
/// have been let go of first.
fn start_package(path: &CStr) -> ! {
    BootLog::append().line("asking the console to start the package");
    // SAFETY: both strings are NUL-terminated and outlive the call.
    let status = unsafe {
        xam::XamContentLaunchImageFromFileInternal(path.as_ptr().cast(), c"default.xex".as_ptr().cast())
    };
    BootLog::append().line(&format!("the package launch returned {status:#x}"));
    if status == 0 {
        std::thread::sleep(PACKAGE_WAIT);
        BootLog::append().line("the game did not start");
    }
    xbox360::title::return_to_dashboard()
}

fn start_indie(launcher: &CStr, data: &[u8]) -> ! {
    if let Err(error) = xbox360::xam::system::set_launch_data(data) {
        BootLog::append().line(&format!("the Indie launcher could not be told what to start: {error}"));
        xbox360::title::return_to_dashboard();
    }
    BootLog::append().line("asking the console to start the Indie game");
    xbox360::title::launch(launcher)
}

/// The id XAM knows the hard drive by.
fn hard_drive_device() -> Option<u32> {
    const HARD_DRIVE: u32 = 1;
    (1..=16).find(|&id| {
        // `XCONTENT_DEVICE_DATA`: the id, then the kind of device.
        let mut data = [0u8; 80];
        // SAFETY: the buffer has the size of the record.
        let status = unsafe { xam::XamContentGetDeviceData(id, data.as_mut_ptr()) };
        status.result().is_ok() && data[4..8] == HARD_DRIVE.to_be_bytes()
    })
}

/// How to start the Indie game in the package named `name`, at `path`.
fn indie(path: &str, name: &str) -> Result<Leave, String> {
    if !path.starts_with(r"\Device\Harddisk0\") {
        return Err("Indie games only start from the hard drive".into());
    }
    let mut log = BootLog::append();
    let launcher = INDIE_LAUNCHERS.iter().find(|&&launcher| {
        let there = Path::new(launcher).is_file();
        log.line(&format!("Indie launcher at {launcher}: {there}"));
        there
    });
    let launcher = launcher.ok_or("This console has no Indie game launcher")?;
    let device = hard_drive_device();
    log.line(&format!("hard drive device id: {device:?}"));
    let data = device.and_then(|device| formats::indie_launch_data(name, device)).ok_or("The console would not say which drive the game is on")?;
    Ok(Leave::Indie(loader_path(launcher)?, data))
}

/// The first connected controller.
pub fn controller() -> PadState {
    [UserIndex::User0, UserIndex::User1, UserIndex::User2, UserIndex::User3]
        .into_iter()
        .find_map(|user| xbox360::xam::input::state(user).ok().flatten())
        .map(|state| PadState {
            buttons: state.gamepad.buttons.bits(),
            left_x: state.gamepad.thumb_left_x,
            left_y: state.gamepad.thumb_left_y,
            left_trigger: state.gamepad.left_trigger,
            right_trigger: state.gamepad.right_trigger,
        })
        .unwrap_or_default()
}

/// Total and free bytes of the volume holding `root`.
fn space(root: &str) -> Option<(u64, u64)> {
    let size = xbox360::directory::Directory::open(root.as_bytes()).ok()?.volume_size().ok()?;
    let unit = u64::from(size.sectors_per_allocation_unit) * u64::from(size.bytes_per_sector);
    Some((size.total_allocation_units * unit, size.available_allocation_units * unit))
}

/// The first controller slot with a profile.
fn signed_in() -> Option<UserIndex> {
    [UserIndex::User0, UserIndex::User1, UserIndex::User2, UserIndex::User3].into_iter().find(|&slot| {
        matches!(user::signin_state(slot).kind(), Some(SigninKind::SignedInLocally | SigninKind::SignedInToLive))
    })
}

/// The profile that the Bad Avatar exploit uses: loading its avatar is how
/// the exploit runs, so it is left alone.
fn booby_trapped(slot: UserIndex) -> bool {
    user::gamertag(slot).is_ok_and(|tag| String::from_utf16_lossy(tag.units()) == "ABadAvatar")
}

fn c_path(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| "The path cannot be used to start a game".to_string())
}

/// The title loader takes drive paths such as `game:\default.xex`, so a file
/// named by its device is reached through a drive mapped to its folder.
fn loader_path(text: &str) -> Result<CString, String> {
    const LINK: &[u8] = b"\\??\\flux-run:";
    match text.rsplit_once('\\') {
        Some((folder, file)) if text.starts_with(r"\Device\") || text.starts_with(r"\sep\") => {
            // Left over from an earlier attempt that did not start.
            let _ = xbox360::title::unmap_drive(LINK);
            xbox360::title::map_drive(LINK, folder.as_bytes()).map_err(|e| format!("The drive would not map: {e}"))?;
            c_path(&format!(r"flux-run:\{file}"))
        }
        _ => c_path(text),
    }
}

pub struct Console {
    /// Whether frames are 1920x1080.
    pub full_resolution: bool,
    pub leave: Option<Leave>,
    /// The trainer to start before leaving, its cheats and the buttons for its
    /// menu in the game.
    pub trainer: Option<(PathBuf, u32, bool)>,
    /// Set when something was asked of the console that `boot.log` should
    /// follow.
    pub watch: bool,
    /// The last profile read, by XUID: reading it again is not free.
    profile: Option<(u64, Profile)>,
    avatars: Avatars,
    /// Where lines for `boot.log` are sent to be written.
    notes: Option<Sender<String>>,
    /// The sound output, once there is something to play, and each sound's
    /// place in it.
    audio: Option<(Output, [Option<usize>; Sound::ALL.len()])>,
}

impl Console {
    pub fn new() -> Self {
        Self { full_resolution: false, leave: None, trainer: None, watch: false, notes: start_notes(), profile: None, avatars: Avatars::default(), audio: None }
    }
}

impl Platform for Console {
    fn full_resolution(&self) -> bool {
        self.full_resolution
    }

    fn volumes(&self) -> Vec<Volume> {
        let mut volumes: Vec<Volume> = DRIVES
            .iter()
            .filter_map(|&(name, root)| {
                let (total, free) = space(root)?;
                Some(Volume { name: name.into(), root: root.into(), total, free })
            })
            .collect();
        // Games can also sit in a folder beside the dashboard.
        let beside = PathBuf::from(HOME).join("Library");
        if beside.is_dir() {
            volumes.push(Volume { name: "Dashboard folder".into(), root: beside, total: 0, free: 0 });
        }
        volumes
    }

    fn home_dir(&self) -> PathBuf {
        PathBuf::from(HOME)
    }

    fn console_setup(&self) -> setup::Console {
        let mut path = [0; 256];
        let length = xboxkrnl::ExLoadedImageName.get().map_or(0, |name| name.copy_to(&mut path));
        let hard_drive = Some(PathBuf::from(DRIVES[0].1)).filter(|drive| drive.is_dir());
        setup::Console {
            dash_launch: dashlaunch::LaunchData::current().is_some(),
            own: std::str::from_utf8(&path[..length]).ok().filter(|path| !path.is_empty()).map(str::to_string),
            // The USB ports first, as DashLaunch looks.
            ini_drives: [1, 2, 3, 0].into_iter().map(|drive| PathBuf::from(DRIVES[drive].1)).filter(|drive| drive.is_dir()).collect(),
            compat: hard_drive.as_ref().map(|_| PathBuf::from(COMPAT)),
            format: hard_drive.as_ref().map(|_| format_compat as fn() -> Result<(), String>),
            hard_drive,
        }
    }

    fn on_usb(&self) -> bool {
        // `game:` does not say which drive it is; the running file's own path
        // does, and USB drives are the `Mass` devices.
        let mut path = [0; 256];
        let length = xboxkrnl::ExLoadedImageName.get().map_or(0, |name| name.copy_to(&mut path));
        path[..length].starts_with(br"\Device\Mass")
    }

    fn disc_swap(&mut self) -> Option<bool> {
        Some(dashlaunch::Options::current()?.get(c"autoswap")? != 0)
    }

    fn enable_disc_swap(&mut self) -> bool {
        let on = dashlaunch::Options::current().is_some_and(|options| options.set(c"autoswap", 1));
        BootLog::append().line(&format!("disc swapping: {}", if on { "turned on" } else { "DashLaunch did not take it" }));
        on
    }

    fn runs_trainers(&self) -> bool {
        dashlaunch::LaunchData::current().is_some()
    }

    fn arm_trainer(&mut self, trainer: Option<(PathBuf, u32, bool)>) {
        self.trainer = trainer;
    }

    fn launch(&mut self, path: &Path, kind: LaunchKind) -> Result<(), String> {
        if !path.is_file() {
            return Err("The game is no longer there. Scan the drives again.".into());
        }
        let text = path.to_str().ok_or("The path cannot be used to start a game")?;
        BootLog::append().line(&format!("starting {kind:?} {text}"));
        if let (LaunchKind::Package, Some(name)) = (kind, formats::indie_package(text)) {
            self.leave = Some(indie(text, name)?);
            return Ok(());
        }
        self.leave = Some(match kind {
            LaunchKind::Xex | LaunchKind::Xbe => Leave::Title(loader_path(text)?),
            LaunchKind::Package => Leave::Package(c_path(text)?),
        });
        Ok(())
    }

    fn load_sounds(&mut self, sounds: Vec<(Sound, Pcm)>) {
        let mut log = BootLog::append();
        let mut places = [None; Sound::ALL.len()];
        let mut clips = Vec::new();
        for (sound, pcm) in sounds {
            if let Some(clip) = Clip::from_pcm16(pcm.rate, pcm.channels, &pcm.samples) {
                places[sound as usize] = Some(clips.len());
                clips.push(clip);
            }
        }
        // With nothing to play, the console's sound system is left alone.
        if clips.is_empty() {
            log.line("sounds: no sounds folder, or nothing in it that plays");
            return;
        }
        let count = clips.len();
        match Output::new(clips) {
            Ok(output) => {
                self.audio = Some((output, places));
                log.line(&format!("sounds: {count} of {} loaded", Sound::ALL.len()));
            }
            Err(error) => log.line(&format!("sounds: no output: {error:?}")),
        }
    }

    fn play(&mut self, sound: Sound) {
        if let Some((output, places)) = &mut self.audio
            && let Some(clip) = places[sound as usize]
        {
            output.play(clip);
        }
    }

    fn set_tray(&mut self, open: bool) -> Result<(), String> {
        self.watch = true;
        BootLog::append().line(if open { "opening the disc tray" } else { "closing the disc tray" });
        // SAFETY: takes no pointers.
        unsafe { xboxkrnl::HalOpenCloseODDTray(u32::from(open)) };
        BootLog::append().line("the disc tray call returned");
        Ok(())
    }

    fn disc_root(&self) -> Option<PathBuf> {
        Some(PathBuf::from(DISC))
    }

    fn system_info(&self) -> SystemInfo {
        let version = xbox360::console::kernel_version();
        let temperatures = xbox360::smc::temperatures().ok().and_then(|t| {
            let degrees = |v: xbox360::smc::Temperature| f32::from(v.whole_degrees()) + f32::from(v.fraction()) / 256.0;
            let read = Temperatures {
                // The order the homebrew scene has always read them in.
                cpu: degrees(t.temperature0),
                gpu: degrees(t.temperature1),
                memory: degrees(t.edram),
                board: degrees(t.temperature3),
                fan: t.fan_speed_percent,
            };
            // Emulators answer with nonsense; a running console is in here.
            [read.cpu, read.gpu].iter().all(|v| (1.0..130.0).contains(v)).then_some(read)
        });
        SystemInfo {
            console: "Xbox 360".into(),
            kernel: format!("{}.{}.{}.{}", version.major, version.minor, version.build, version.qfe_number()),
            address: address(),
            temperatures,
        }
    }

    fn profile(&mut self) -> Option<Profile> {
        let slot = signed_in()?;
        // 3: offline and online accounts alike.
        let xuid = user::xuid(slot, 3).ok()?;
        match &self.profile {
            Some((known, profile)) if *known == xuid => Some(profile.clone()),
            _ => {
                let profile = profile::read(slot)?;
                self.profile = Some((xuid, profile.clone()));
                Some(profile)
            }
        }
    }

    fn online(&self) -> bool {
        true
    }

    fn worker(&self) -> fn() {
        // A new thread shares the processor of the one that made it, which
        // here is the one drawing.
        || move_to(BACKGROUND_MASK)
    }

    fn loaders(&self) -> [fn(); 2] {
        // One beside the downloads and one beside the avatar, which both
        // spend most of their time waiting. The downloads are on the other
        // hardware thread of the first one's core. The second also takes the
        // writing of a disc being converted, away from its unpacking.
        [|| move_to(WORKER_MASK), || move_to(SECOND_LOADER_MASK)]
    }

    fn memory(&self) -> Option<String> {
        memory()
    }

    /// Written off the drawing loop: making a line stick waits for all else
    /// that is being written to the drive, which during downloads is seconds.
    fn note(&mut self, line: &str) {
        match &self.notes {
            // Stamped now: the writing may wait on the drive.
            Some(notes) if notes.send(bootlog::stamped(line)).is_ok() => {}
            _ => BootLog::append().line(line),
        }
    }

    fn sign_in(&mut self) -> Result<(), String> {
        self.watch = true;
        BootLog::append().line("asking for the sign-in screen");
        let asked = xbox360::xam::ui::show_signin(1, xam::SigninFlags::from_bits_retain(0));
        BootLog::append().line(&format!("the sign-in call returned {}", asked.as_ref().map_or_else(|e| e.code(), |()| 0)));
        asked
            .map_err(|e| format!("The sign-in screen did not open (error {})", e.code()))
    }

    fn load_avatar(&mut self, height: u32) {
        self.avatars.request(signed_in().filter(|&slot| !booby_trapped(slot)), height);
    }

    fn avatar(&mut self) -> Option<Option<Box<Puppet>>> {
        self.avatars.answer()
    }

    fn local_time(&self) -> (u8, u8) {
        let mut now = 0u64;
        // SAFETY: a live local of the FILETIME's size.
        unsafe { xboxkrnl::KeQuerySystemTime(&mut now) };
        // A FILETIME counts 100 ns units from a midnight.
        let minutes = (now / 600_000_000) as i64 - i64::from(time_zone_bias());
        let minutes = minutes.rem_euclid(24 * 60);
        ((minutes / 60) as u8, (minutes % 60) as u8)
    }

    fn exit(&mut self, how: Exit) -> Result<(), String> {
        self.leave = Some(match how {
            Exit::XboxDashboard => Leave::Dashboard,
            Exit::StockDashboard => Leave::StockDashboard,
            Exit::Restart => Leave::Restart,
            Exit::PowerOff => Leave::PowerOff,
        });
        Ok(())
    }
}

/// Reads a setting of the console's configuration block.
fn config_u32(category: u16, setting: u16) -> Option<u32> {
    let mut bytes = [0u8; 4];
    let mut length = 0u16;
    // SAFETY: `bytes` holds the four bytes it is said to, and `length` is a
    // live local.
    let status = unsafe { xboxkrnl::ExGetXConfigSetting(category, setting, bytes.as_mut_ptr(), 4, &mut length) };
    (status.result().is_ok() && length == 4).then(|| u32::from_be_bytes(bytes))
}

/// Minutes to subtract from UTC for the local standard time. Summer time is
/// not applied.
fn time_zone_bias() -> i32 {
    const USER_CATEGORY: u16 = 3;
    const TIME_ZONE_BIAS: u16 = 1;
    config_u32(USER_CATEGORY, TIME_ZONE_BIAS).map_or(0, |v| v as i32)
}

fn address() -> Option<[u8; 4]> {
    // `XNADDR`: the console's address comes first.
    let mut xnaddr = [0u8; 36];
    // SAFETY: the buffer has the size of an XNADDR.
    let _ = unsafe { xam::NetDll_XNetGetTitleXnAddr(XnCaller::Title, xnaddr.as_mut_ptr()) };
    let address = [xnaddr[0], xnaddr[1], xnaddr[2], xnaddr[3]];
    (address != [0; 4]).then_some(address)
}

/// What is left of the console's memory, and what the kernel's pool, where
/// all of Flux's own comes from, has of it.
pub fn memory() -> Option<String> {
    let mut statistics = xboxkrnl::MmStatistics::new();
    // SAFETY: the structure says its own size, and is the kernel's to fill.
    let status = unsafe { xboxkrnl::MmQueryStatistics(&mut statistics) };
    // How much a connection is given room to receive bounds its speed.
    let (first, now) = std::os::xbox360::tcp_receive_buffers();
    // Pages of 4 KB.
    (status.0 >= 0).then(|| format!("{} MB free, {} MB in the pool; receive buffers of {} KB, at first {}", statistics.title.available_pages / 256, statistics.title.pool_pages / 256, now >> 10, first >> 10))
}
