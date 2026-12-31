//! What the dashboard needs from the machine beyond files and sockets, which
//! it reaches through the standard library.

use std::path::{Path, PathBuf};

use crate::avatar::Puppet;
use crate::sound::{Pcm, Sound};

/// A storage device.
#[derive(Clone, Debug)]
pub struct Volume {
    pub name: String,
    pub root: PathBuf,
    pub total: u64,
    pub free: u64,
}

/// How a game or program is started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchKind {
    /// An Xbox 360 executable.
    Xex,
    /// An original Xbox executable, run by the console's emulator.
    Xbe,
    /// A content package (Games on Demand or Arcade) holding `default.xex`.
    Package,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Exit {
    XboxDashboard,
    /// The console's own dashboard, by name: where Flux is what the console
    /// starts with, going to "the dashboard" only comes back to Flux.
    StockDashboard,
    Restart,
    PowerOff,
}

/// Temperatures in degrees Celsius.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Temperatures {
    pub cpu: f32,
    pub gpu: f32,
    pub memory: f32,
    pub board: f32,
    /// Fan speed the system controller asks for, in percent.
    pub fan: u8,
}

/// The profile signed in on the console.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Profile {
    pub name: String,
    pub gamerscore: u32,
    /// The gamer picture, as a PNG.
    pub picture: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Default)]
pub struct SystemInfo {
    pub console: String,
    pub kernel: String,
    pub address: Option<[u8; 4]>,
    pub temperatures: Option<Temperatures>,
}

pub trait Platform {
    fn volumes(&self) -> Vec<Volume>;

    /// The folder the dashboard runs from: settings, covers.
    fn home_dir(&self) -> PathBuf;

    /// Starts `path`. On the console this only returns when it failed.
    fn launch(&mut self, path: &Path, kind: LaunchKind) -> Result<(), String>;

    fn set_tray(&mut self, open: bool) -> Result<(), String>;

    /// Takes the sounds, once, ready for [`play`](Self::play).
    fn load_sounds(&mut self, _sounds: Vec<(Sound, Pcm)>) {}

    /// Starts one of them, if it was among those taken.
    fn play(&mut self, _sound: Sound) {}

    /// Where the files of the disc in the drive appear.
    fn disc_root(&self) -> Option<PathBuf>;

    fn system_info(&self) -> SystemInfo;

    /// Who is signed in, if anyone.
    fn profile(&mut self) -> Option<Profile>;

    /// Whether the dashboard's folder is on a USB drive, which is slow to
    /// write to.
    fn on_usb(&self) -> bool {
        false
    }

    /// Whether frames are drawn at 1920x1080, which wants its own letters.
    fn full_resolution(&self) -> bool {
        false
    }

    /// Whether covers may be fetched from the internet.
    fn online(&self) -> bool {
        false
    }

    /// What a thread working in the background runs first, so that it does
    /// not take time from the drawing.
    fn worker(&self) -> fn() {
        || {}
    }

    /// The same for each of the threads that load pictures.
    fn loaders(&self) -> [fn(); crate::art::LOADERS] {
        [self.worker(); crate::art::LOADERS]
    }

    /// Whether DashLaunch hands a game its other discs itself, or `None`
    /// where that cannot be told.
    fn disc_swap(&mut self) -> Option<bool> {
        None
    }

    /// Turns that on until the console restarts, and says whether it did.
    fn enable_disc_swap(&mut self) -> bool {
        false
    }

    /// Whether trainers can be run here: the console needs DashLaunch to
    /// load one.
    fn runs_trainers(&self) -> bool {
        false
    }

    /// Has the trainer in this file loaded and started with these cheats, just
    /// before what is launched next, with the menu those buttons open in the
    /// game; or none.
    fn arm_trainer(&mut self, _trainer: Option<(PathBuf, u32, bool)>) {}

    /// Records something worth knowing later.
    fn note(&mut self, _line: &str) {}
    /// What the first-run setup can reach of the console.
    fn console_setup(&self) -> crate::setup::Console {
        crate::setup::Console::default()
    }

    /// How much memory is left, in words for the log, where it is known.
    fn memory(&self) -> Option<String> {
        None
    }

    /// Opens the console's sign-in screen.
    fn sign_in(&mut self) -> Result<(), String>;

    /// Starts loading the signed-in profile's avatar, to be shown `height`
    /// pixels tall, without waiting for it: `avatar` gives the answer.
    fn load_avatar(&mut self, height: u32);

    /// The answer to the last `load_avatar`, given once: `Some(None)` when
    /// there is no avatar to show.
    fn avatar(&mut self) -> Option<Option<Box<Puppet>>>;

    /// Hour (0-23) and minute.
    fn local_time(&self) -> (u8, u8);

    /// Leaves the dashboard. On the console this only returns when it
    /// failed.
    fn exit(&mut self, how: Exit) -> Result<(), String>;
}
