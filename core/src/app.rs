//! The dashboard: what it knows, what the buttons do, what is on screen.

use std::collections::{HashSet, HashMap};
use std::fs;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use xbox360_draw::draw::{DrawList, TextureId};
use xbox360_draw::texture::TextureStore;

use crate::anim::Smooth;
use crate::archive::{self, Kind, Title};
use crate::art::{Art, Picture};
use crate::assets::{Assets, Icon};
use crate::canvas::Canvas;
use crate::card_art::CardArt;
use crate::coming::{self, Coming, Stage};
use crate::config::{BESIDE_FLUX, GameList, BoxStyle, Config, ThemeKind};
use crate::covers::{self, Downloader, Folders, Want, Wrap};
use crate::details;
use crate::drive;
use crate::files::{self, FileManager};
use crate::input::{Button, Input, PadState};
use crate::disc::{self, Disc};
use crate::formats;
use crate::ftp;
use crate::keyboard::{Keyboard, Typed};
use crate::library::{self, Category, DISC_VOLUME, Game, Scanner};
use crate::page::{self, Page};
use crate::picker::{self, Picker, Press};
use crate::remote::{Command, Remote};
use crate::setup::{self, Reply, Setup};
use crate::homebrew;
use crate::store::{self, Ask, Event, Field, Store};
use crate::updates::{self, Held, Offer, Places};
use crate::avatar::Actor;
use crate::platform::{Exit, LaunchKind, Platform, Profile, SystemInfo, Volume};
use crate::theme::{self, coverflow, nxe, blades, prism};
use crate::sound::{self, Place, Sound};

/// The logical screen; the canvas scales it to the real one.
pub const WIDTH: f32 = 1280.0;
pub const HEIGHT: f32 = 720.0;

const TOAST_SECONDS: f32 = 3.5;
/// How often temperatures and the clock are read.
const POLL_SECONDS: f32 = 5.0;
/// How often it is checked who is signed in.
const PROFILE_SECONDS: f32 = 1.0;
/// Of the avatar on a selected card, in the 720p layout the themes draw in.
const AVATAR_HEIGHT: u32 = 456;
/// Chosen game folders, as many as their menu has room for.
const FOLDER_LIMIT: usize = 8;

/// A set of games.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Favourites,
    Recent,
    Category(Category),
}

impl Filter {
    pub const ALL: [Self; 8] = [
        Self::All,
        Self::Favourites,
        Self::Recent,
        Self::Category(Category::Xbox360),
        Self::Category(Category::Arcade),
        Self::Category(Category::Originals),
        Self::Category(Category::Homebrew),
        Self::Category(Category::Emulators),
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::All => "All Games",
            Self::Favourites => "Favourites",
            Self::Recent => "Recently Played",
            Self::Category(category) => category.name(),
        }
    }
}

mod trainer_menus;
mod update_menus;
pub use trainer_menus::{Pending, TitleTrainers, Trainers};

#[derive(Clone, Debug, PartialEq)]
pub enum MenuKind {
    Start,
    /// Which disc of the game at this position to start.
    Discs(usize),
    /// Asks whether DashLaunch is to swap discs, before starting one.
    Swap(usize, u8),
    Settings,
    Appearance,
    Library,
    Power,
    Updates,
    /// Flux's own updates: the one on offer, or what there is to say of them.
    Update,
    /// The trainers of a title, and one of them by its place among them.
    Trainers,
    Trainer(usize),
    /// Asks whether to start a game with its trainer.
    TrainerStart,
    Hidden,
    Ftp,
    File(PathBuf),
    Confirm { question: String, action: Box<Action> },
    /// Says that the folders of sounds and icons are not all beside Flux.
    Missing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Launch(usize),
    /// Starts the disc with this number of the game at this position.
    LaunchDisc(usize, u8),
    /// The answer to whether DashLaunch is to swap discs, and what to start.
    AllowSwap(bool, usize, u8),
    NextDiscSwap,
    ToggleFavourite(usize),
    PlayDisc,
    ToggleTray,
    Menu(MenuKind),
    Files(Option<PathBuf>),
    SystemInfo,
    SwitchTheme,
    NextAccent,
    ToggleAvatar,
    SignIn,
    NextRest,
    ToggleClock,
    ToggleBoxes,
    NextSmoothing,
    /// The game list this many on.
    StepGameList(isize),
    ToggleSounds,
    ToggleDownloads,
    Rescan,
    /// Shows the first-run setup again.
    Setup,
    /// Opens the folder picker.
    PickFolder,
    AddFolder(PathBuf),
    RemoveFolder(usize),
    Exit(Exit),
    Back,
    File(files::Op),
    /// A game's own page.
    Details(usize),
    Eject,
    Rename(usize),
    Updates(usize),
    /// The trainers for the title with this id.
    Trainers(u32),
    /// Downloads the trainer at this place among those shown.
    GetTrainer(usize),
    /// Turns a cheat of it on or off.
    ToggleCheat(usize, usize),
    CheatsOff(usize),
    /// Takes a trainer with a game even with every cheat off, or stops.
    LoadIdle(usize),
    /// The next choice of the buttons that open the cheats in a game.
    ToggleTrainerMenu,
    /// Asks GitHub for a newer Flux now.
    CheckUpdate,
    /// Gets the newer Flux and starts it.
    InstallUpdate,
    /// Says no to the version on offer.
    SkipUpdate,
    ToggleUpdateCheck,
    /// Says no more about missing sounds and icons.
    HideMissing,
    DeleteTrainer(usize),
    /// The answer to whether to play with the trainer.
    StartWithTrainer(bool),
    /// The title updates of the game whose trainer wants another.
    TrainerUpdates,
    /// Shows the covers there are for a game.
    ChooseCover(usize),
    /// Takes the update in this file into use, or none.
    UseUpdate(Option<String>),
    DeleteUpdate(String),
    ToggleFtp,
    FtpPassword,
    /// The screen for getting games.
    OpenStore,
    /// One of the Marketplace's pages, from the theme's tab for it.
    OpenStorePage(store::Page),
    /// The add-ons of the game with this title id.
    StoreAddons(u32),
    StoreSignOut,
    /// Stops the downloads and deletes what they had got.
    StoreStop,
    /// The same for those of these files only.
    CancelDownload(Vec<String>),
    /// Has these files downloaded before what else waits.
    HurryDownload(Vec<String>),
    /// The sign-in form, for what waits for it.
    StoreSignIn,
    /// The drive games are downloaded to, this many on.
    StepStoreDrive(isize),
    /// The drive updates are downloaded to, this many on.
    StepUpdateDrive(isize),
    /// Downloads the update at this position among those offered.
    GetUpdate(usize),
    /// One of the Internet Archive's, by its place among them.
    GetArchiveUpdate(usize),
    StopUpdate,
    Hide(usize),
    Unhide(String),
    Delete(usize),
    /// A line that only says something.
    Nothing,
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub label: String,
    pub value: String,
    pub icon: Icon,
    pub action: Action,
    /// How far along what the line stands for is, from 0 to 1.
    pub progress: Option<f32>,
    /// Something to read, not to choose: it is drawn as text and passed over.
    pub note: bool,
}

/// Where the updates on the console start in their list: under the drive and
/// "No update".
const HELD_LINE: usize = 2;

/// Seconds after starting that unfinished downloads are taken up again.
const RESUME_AFTER: f32 = 8.0;
/// Where the emulator files setup writes over are kept, beside Flux.
const EMULATOR_BEFORE: &str = "emulator-before";

fn offered_name(offer: &Offer, fits: bool) -> String {
    if fits { offer.name.clone() } else { format!("{} · {:08X}", offer.name, offer.media_id) }
}

fn item(icon: Icon, label: &str, value: impl Into<String>, action: Action) -> MenuItem {
    MenuItem { label: label.into(), value: value.into(), icon, action, progress: None, note: false }
}

/// A line of a menu that only says something.
fn note(text: &str) -> MenuItem {
    MenuItem { note: true, ..item(Icon::Dot, text, "", Action::Nothing) }
}

pub enum Overlay {
    Menu { kind: MenuKind, selected: usize },
    Files(FileManager),
    SystemInfo,
    Copy(files::CopyJob),
    Page(Page),
    Keyboard(Naming),
    Covers(Picker),
    /// Getting games from the Internet Archive: what it shows is in the model.
    Store,
}

/// A game being given a name.
pub struct Naming {
    pub keys: Keyboard,
    pub of: Typing,
}

/// What the keyboard is typing.
#[derive(Clone)]
pub enum Typing {
    /// A new name for the game these settings name.
    Name(String),
    FtpPassword,
    /// What is looked for in the games to get.
    StoreSearch,
    StoreEmail,
    StorePassword,
}

/// What is known of one title's updates, while they are being looked at.
pub struct TitleUpdates {
    pub places: Places,
    /// The pressing of the game on this console, if it says.
    pub media_id: Option<u32>,
    pub held: Vec<Held>,
    pub offered: Option<Result<Vec<Offer>, String>>,
    /// The Internet Archive's.
    pub archived: Vec<Offer>,
}

/// The update being downloaded.
pub struct Download {
    pub title_id: u32,
    pub name: String,
    /// Bytes arrived, and how many there will be if that is known.
    pub got: u64,
    pub size: u64,
    /// Set to stop it.
    pub stop: Arc<AtomicBool>,
}

impl Download {
    pub fn fraction(&self) -> f32 {
        if self.size == 0 { 0.0 } else { (self.got as f32 / self.size as f32).min(1.0) }
    }
}

impl TitleUpdates {
    /// Those offered that are not here, the ones for this pressing of the game
    /// if there are any: each with its place in the whole list.
    pub fn to_get(&self) -> (Vec<(usize, &Offer)>, bool) {
        let Some(Ok(offered)) = &self.offered else {
            return (Vec::new(), true);
        };
        let new: Vec<_> = offered.iter().enumerate().filter(|(_, offer)| !self.held.iter().any(|held| held.file == offer.file)).collect();
        let fits = offered.iter().any(|offer| Some(offer.media_id) == self.media_id);
        if !fits {
            return (new, false);
        }
        (new.into_iter().filter(|(_, offer)| Some(offer.media_id) == self.media_id).collect(), true)
    }

    /// Those that can be had from XboxUnity and the Archive together, the
    /// newest first: each with its place in its own source's list. Where
    /// XboxUnity has a version for this pressing of the game, the Archive's of
    /// that version are left out, and so are those that name another pressing
    /// once any names this one.
    pub fn choices(&self) -> Vec<(usize, &Offer)> {
        let ours = |offer: &Offer| self.media_id == Some(offer.media_id);
        let offered = self.offered.as_ref().and_then(|offered| offered.as_ref().ok()).map_or(&[][..], Vec::as_slice);
        let fits = offered.iter().chain(&self.archived).any(ours);
        let had = |offer: &Offer| offered.iter().any(|unity| unity.version == offer.version && (unity.media_id == offer.media_id || ours(unity) && offer.media_id == 0));
        let mut found = self.to_get().0;
        for (at, offer) in self.archived.iter().enumerate() {
            let left = had(offer)
                || fits && offer.media_id != 0 && !ours(offer)
                || self.held.iter().any(|held| held.name == offer.name)
                // The same one, from the other of the Archive's collections.
                || found.iter().any(|(_, other)| other.name == offer.name && other.media_id == offer.media_id);
            if !left {
                found.push((at, offer));
            }
        }
        // Stable, so each source keeps its own order within these.
        found.sort_by_key(|(_, offer)| (std::cmp::Reverse(offer.version), !ours(offer), offer.item.is_some()));
        found
    }
}

/// Everything the themes draw from.
/// What stands on the profile card.
#[derive(Clone, Copy, Default)]
pub enum Avatar {
    #[default]
    Loading,
    /// Nobody is signed in, or the profile has no avatar.
    Blank,
    Ready(Picture),
}

/// The game in the drive: where it is among the games. One that is installed
/// too is the installed copy, so that it is not listed twice.
#[derive(Clone, Copy, Debug)]
pub struct InDrive {
    pub at: usize,
    /// Whether it is listed only while the disc is in.
    pub added: bool,
}

pub struct Model {
    pub config: Config,
    pub games: Vec<Game>,
    pub volumes: Vec<Volume>,
    pub nxe: nxe::State,
    pub flow: coverflow::State,
    pub blades: blades::State,
    pub prism: prism::State,
    pub overlays: Vec<Overlay>,
    pub toast: Option<(String, f32)>,
    pub idle: f32,
    pub tray_open: bool,
    pub info: SystemInfo,
    pub profile: Option<Profile>,
    /// The profile's gamer picture, once decoded.
    pub gamerpic: Option<TextureId>,
    /// Pictures for the cards, if there are any.
    pub card_art: CardArt,
    pub avatar: Avatar,
    pub clock: (u8, u8),
    /// Drives still to be scanned.
    pub scanning: Option<(Scanner, Vec<Volume>)>,
    /// The game in the disc drive.
    pub disc: Option<InDrive>,
    /// How far the disc just put in has settled, from 0 to 1.
    pub disc_in: Smooth,
    /// How far the fetching of game art has got, while it runs.
    pub downloading: Option<covers::Progress>,
    /// Downloaded files still to be written to the drive.
    pub saving: usize,
    /// Whether that drive is a USB one.
    pub on_usb: bool,
    pub updates: Option<TitleUpdates>,
    pub trainers: Trainers,
    /// Whether no sound, or no picture for a card, was beside Flux.
    no_sounds: bool,
    no_icons: bool,
    /// Whether that is still to be said.
    warn_missing: bool,
    pub upgrade: update_menus::Upgrade,
    /// Where the FTP server can be reached, while it runs.
    pub ftp_at: Option<String>,
    pub download: Option<Download>,
    /// Something that has to finish before anything else is done.
    pub busy: Option<String>,
    /// The games to get, and the downloads of them.
    pub store: Store,
    /// The first-run setup, while it is up or its jobs go on.
    pub setup: Option<Box<Setup>>,
    /// Whether Flux is what the console starts with.
    pub starts_flux: bool,
}

impl Model {
    /// Indices into `games`, in the order they are shown.
    /// The game in the disc drive.
    pub fn disc_game(&self) -> Option<&Game> {
        self.games.get(self.disc?.at)
    }

    /// What the button that starts the disc says.
    pub fn play_disc_label(&self) -> String {
        match self.disc_game() {
            Some(game) => format!("Play {}", game.name),
            None => "Play Disc".into(),
        }
    }

    pub fn games_in(&self, filter: Filter) -> Vec<usize> {
        let by_key = |keys: &[String]| -> Vec<usize> {
            keys.iter().filter_map(|key| self.games.iter().position(|g| &g.key() == key)).collect()
        };
        let mut games: Vec<usize> = match filter {
            // Prism and Coverflow keep homebrew and emulators to their own lists.
            Filter::All => {
                let apart = matches!(self.config.theme, ThemeKind::Prism | ThemeKind::Coverflow);
                (0..self.games.len()).filter(|&i| !apart || !matches!(self.games[i].category, Category::Homebrew | Category::Emulators)).collect()
            }
            Filter::Favourites => (0..self.games.len()).filter(|&i| self.config.is_favourite(&self.games[i].key())).collect(),
            Filter::Recent => by_key(&self.config.recent),
            Filter::Category(category) => (0..self.games.len()).filter(|&i| self.games[i].category == category).collect(),
        };
        if !self.config.hidden.is_empty() {
            games.retain(|&i| !self.config.is_hidden(&self.games[i].key()));
        }
        // What is being downloaded comes before what is here.
        if filter != Filter::Recent {
            games.sort_by_key(|&i| !self.games[i].is_awaited() && !matches!(self.disc, Some(InDrive { at, added: true }) if at == i));
        }
        // A disc that is only in the drive is kept last among the games, and
        // listed first.
        if let Some(InDrive { at, added: true }) = self.disc
            && filter != Filter::Recent
            && games.last() == Some(&at)
        {
            games.rotate_right(1);
        }
        games
    }

    pub fn clock_text(&self) -> String {
        let (hour, minute) = self.clock;
        if self.config.clock_24h {
            format!("{hour:02}:{minute:02}")
        } else {
            let half = if hour < 12 { "AM" } else { "PM" };
            format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
        }
    }

    /// Ambient motion stops when nobody has touched the controller for a
    /// while, so that the console can cool down.
    pub fn resting(&self) -> bool {
        self.config.rest_after != 0 && self.idle > self.config.rest_after as f32
    }

    pub fn menu_items(&self, kind: &MenuKind) -> Vec<MenuItem> {
        let tray = if self.tray_open { "Close Tray" } else { "Open Tray" };
        match kind {
            MenuKind::Start => vec![
                item(Icon::Palette, "Theme", self.config.theme.name(), Action::SwitchTheme),
                item(Icon::Disc, &self.play_disc_label(), "", Action::PlayDisc),
                item(Icon::Eject, tray, "", Action::ToggleTray),
                item(Icon::Folder, "File Manager", "", Action::Files(None)),
                item(Icon::Network, "Marketplace", "Games, DLC, homebrew", Action::OpenStore),
                item(Icon::Gear, "Settings", "", Action::Menu(MenuKind::Settings)),
                item(Icon::Info, "System Information", "", Action::SystemInfo),
                item(Icon::Power, "Power", "", Action::Menu(MenuKind::Power)),
            ],
            &MenuKind::Discs(index) => {
                let Some(game) = self.games.get(index) else { return vec![item(Icon::Info, "That game has gone", "", Action::Back)] };
                let last = self.config.disc_of(&game.key());
                game.discs.iter().map(|disc| item(Icon::Disc, &disc.name(), if Some(disc.number) == last { "Last played" } else { "" }, Action::LaunchDisc(index, disc.number))).collect()
            }
            &MenuKind::Swap(index, number) => vec![
                item(Icon::Refresh, "Yes, change them for me", "", Action::AllowSwap(true, index, number)),
                item(Icon::Disc, "No, I will do it", "", Action::AllowSwap(false, index, number)),
            ],
            MenuKind::Settings => vec![
                item(Icon::Palette, "Appearance", "", Action::Menu(MenuKind::Appearance)),
                item(Icon::Grid, "Library", format!("{} games", self.games.iter().filter(|game| !game.is_awaited()).count()), Action::Menu(MenuKind::Library)),
                item(
                    Icon::Clock,
                    "Rest when idle",
                    match self.config.rest_after {
                        0 => "Never".to_string(),
                        s if s < 120 => format!("{s} seconds"),
                        s => format!("{} minutes", s / 60),
                    },
                    Action::NextRest,
                ),
                item(Icon::Clock, "Clock", if self.config.clock_24h { "24 hour" } else { "12 hour" }, Action::ToggleClock),
                item(Icon::Network, "FTP server", if self.config.ftp { "On" } else { "Off" }, Action::Menu(MenuKind::Ftp)),
                item(Icon::Cheat, "Trainer menu in the Guide", if self.config.trainer_menu { "On" } else { "Off" }, Action::ToggleTrainerMenu),
                item(Icon::Refresh, "Flux updates", self.update_value(), Action::Menu(MenuKind::Update)),
            ],
            MenuKind::Appearance => vec![
                item(Icon::Monitor, "Theme", self.config.theme.name(), Action::SwitchTheme),
                item(Icon::Grid, "Game list", self.config.game_list().name(), Action::StepGameList(1)),
                item(Icon::Palette, "Colour", theme::accent_name(self.config.accent), Action::NextAccent),
                item(Icon::Person, "Avatar", if self.config.avatar { "On" } else { "Off" }, Action::ToggleAvatar),
                item(Icon::Grid, "Game boxes", self.config.boxes.name(), Action::ToggleBoxes),
                item(Icon::Monitor, "Smooth edges", match self.config.smoothing { 1 => "Off", 2 => "2x", _ => "4x" }, Action::NextSmoothing),
                item(Icon::Rings, "Sound effects", if self.config.sounds { "On" } else { "Off" }, Action::ToggleSounds),
            ],
            MenuKind::Library => {
                let mut items = vec![item(Icon::Folder, "Add a game folder", "", Action::PickFolder)];
                items.extend(self.config.scan.iter().enumerate().map(|(i, folder)| {
                    let (label, connected) = self.folder_name(folder);
                    let value = if connected { "Remove" } else { "Not connected" };
                    let question = "Stop searching this folder?".to_string();
                    let action = Box::new(Action::RemoveFolder(i));
                    item(Icon::Folder, &label, value, Action::Menu(MenuKind::Confirm { question, action }))
                }));
                let downloads = if self.config.download_covers { "On" } else { "Off" };
                items.push(item(Icon::Disc, "Download game art", downloads, Action::ToggleDownloads));
                let swap = match self.config.disc_swap {
                    None => "Ask",
                    Some(true) => "Automatic",
                    Some(false) => "By hand",
                };
                items.push(item(Icon::Disc, "Changing discs", swap, Action::NextDiscSwap));
                items.push(item(Icon::Ring, "Hidden games", self.config.hidden.len().to_string(), Action::Menu(MenuKind::Hidden)));
                items.push(item(Icon::Refresh, "Scan drives again", "", Action::Rescan));
                items.push(item(Icon::Home, "Set up this console", "", Action::Setup));
                items
            }
            MenuKind::Power => vec![
                item(Icon::Home, "Xbox Dashboard", "", Action::Exit(if self.starts_flux { Exit::StockDashboard } else { Exit::XboxDashboard })),
                item(Icon::Refresh, "Restart console", "", Action::Exit(Exit::Restart)),
                item(Icon::Power, "Turn off console", "", Action::Exit(Exit::PowerOff)),
            ],
            MenuKind::Hidden if self.config.hidden.is_empty() => vec![item(Icon::Info, "Nothing is hidden", "", Action::Back)],
            MenuKind::Hidden => self
                .config
                .hidden
                .iter()
                .map(|key| {
                    let name = match self.games.iter().find(|game| game.key() == *key) {
                        Some(game) => game.name.clone(),
                        // Its drive is not connected.
                        None => key.rsplit(['\\', '/']).nth(1).unwrap_or(key).to_string(),
                    };
                    item(Icon::Ring, &name, "Show again", Action::Unhide(key.clone()))
                })
                .collect(),
            MenuKind::Updates => self.update_items(),
            MenuKind::Update => self.flux_update_items(),
            MenuKind::Trainers => self.trainer_list(),
            MenuKind::Trainer(at) => self.trainer_items(*at),
            MenuKind::TrainerStart => self.trainer_start_items(),
            MenuKind::Ftp => {
                let on = if self.config.ftp { "On" } else { "Off" };
                let at = match &self.ftp_at {
                    Some(at) => at.as_str(),
                    None if self.config.ftp => "Not running",
                    None => "Off",
                };
                vec![
                    item(Icon::Network, "FTP server", on, Action::ToggleFtp),
                    item(Icon::Person, "Username", ftp::USER, Action::Nothing),
                    item(Icon::File, "Password", &*self.config.ftp_password, Action::FtpPassword),
                    item(Icon::Monitor, "Address", at, Action::Nothing),
                ]
            }
            MenuKind::File(path) => self
                .overlays
                .iter()
                .rev()
                .find_map(|o| match o {
                    Overlay::Files(manager) => Some(manager.actions(path)),
                    _ => None,
                })
                .unwrap_or_default(),
            MenuKind::Missing => self.missing_items(),
            MenuKind::Confirm { action, .. } => vec![
                item(Icon::Refresh, "Cancel", "", Action::Back),
                item(Icon::Play, "Yes", "", (**action).clone()),
            ],
        }
    }

    fn missing_items(&self) -> Vec<MenuItem> {
        let copy = match (self.no_sounds, self.no_icons) {
            (true, false) => "Copy the sounds folder beside flux.xex",
            (false, true) => "Copy the icons folder beside flux.xex",
            _ => "Copy sounds and icons beside flux.xex",
        };
        let zip = format!("They are in flux-v{}.zip, at", crate::upgrade::VERSION);
        let from = format!("github.com/{}/releases", crate::upgrade::REPOSITORY);
        vec![
            note(copy),
            note(&zip),
            note(&from),
            item(Icon::Play, "OK", "", Action::Back),
            item(Icon::Ring, "Don't warn me again", "", Action::HideMissing),
        ]
    }

    fn update_items(&self) -> Vec<MenuItem> {
        let Some(updates) = &self.updates else {
            return vec![item(Icon::Info, "No updates", "", Action::Back)];
        };
        let size = |bytes: u64| match bytes {
            0..0x10_0000 => format!("{} KB", bytes.div_ceil(1 << 10)),
            0x10_0000..0x4000_0000 => format!("{:.1} MB", bytes as f32 / (1 << 20) as f32),
            _ => format!("{:.2} GB", bytes as f32 / (1 << 30) as f32),
        };
        let none = !updates.held.iter().any(|held| held.in_use);
        let mut items = vec![
            item(Icon::Hdd, "Download to", self.update_drive(), Action::StepUpdateDrive(1)),
            item(Icon::Play, "No update", if none { "In use" } else { "" }, Action::UseUpdate(None)),
        ];
        items.extend(updates.held.iter().map(|held| {
            let state = if held.in_use { "In use" } else { "Downloaded" };
            item(Icon::Disc, &held.name, state, Action::UseUpdate(Some(held.file.clone())))
        }));
        if let Some(download) = self.download.as_ref().filter(|d| d.title_id == updates.places.title_id) {
            let fraction = download.fraction();
            let value = format!("{}% · {} of {} · A stops", (fraction * 100.0) as u32, size(download.got), size(download.size));
            let mut line = item(Icon::Clock, &format!("Downloading {}", download.name), value, Action::StopUpdate);
            line.progress = Some(fraction);
            items.push(line);
            return items;
        }
        let (unity, fits) = updates.to_get();
        let choices = updates.choices();
        // Editions that match none of XboxUnity's: say which each is for.
        if !fits && !unity.is_empty() && !choices.iter().any(|(_, offer)| updates.media_id == Some(offer.media_id)) {
            items.push(item(Icon::Info, "None is listed for this copy of the game", "", Action::Nothing));
        }
        items.extend(choices.iter().map(|&(n, offer)| {
            if offer.item.is_none() {
                return item(Icon::Refresh, &offered_name(offer, fits), format!("Download {}", size(offer.size)), Action::GetUpdate(n));
            }
            let value = if self.store.account.is_some() { format!("Download {}", size(offer.size)) } else { format!("{} · sign in first", size(offer.size)) };
            item(Icon::Refresh, &offer.name, value, Action::GetArchiveUpdate(n))
        }));
        let said = match &updates.offered {
            None => Some("Asking XboxUnity…"),
            Some(Err(_)) => Some("XboxUnity did not answer"),
            Some(Ok(list)) if list.is_empty() && updates.archived.is_empty() => Some("There are none for this game"),
            Some(Ok(_)) => None,
        };
        items.extend(said.map(|said| item(Icon::Info, said, "", Action::Nothing)));
        items
    }

    /// Where games can be downloaded to: the drives the console reads content
    /// from. What only works from a USB drive is offered those alone.
    pub fn store_drives(&self) -> Vec<&str> {
        let usb = self.store.offer.as_ref().is_some_and(store::Offer::usb);
        self.volumes.iter().map(|v| v.name.as_str()).filter(|&name| name != "Dashboard folder" && (!usb || name.starts_with("USB"))).collect()
    }

    /// The one they go to: what was picked if it is there, or else the hard
    /// drive.
    pub fn store_volume(&self) -> Option<&Volume> {
        let drives = self.store_drives();
        let by_name = |name: &str| drives.contains(&name).then(|| self.volumes.iter().find(|v| v.name == name)).flatten();
        by_name(&self.config.store_drive).or_else(|| by_name("Hard drive")).or_else(|| drives.first().and_then(|&name| by_name(name)))
    }

    /// Where updates can be downloaded to.
    pub fn update_drives(&self) -> Vec<&str> {
        // The folder of games beside the dashboard is no drive of its own.
        let drives = self.volumes.iter().map(|v| v.name.as_str()).filter(|&name| name != "Dashboard folder");
        drives.chain([BESIDE_FLUX]).collect()
    }

    /// The one they are downloaded to: what was picked if it is there, or else
    /// the hard drive, from which an update is taken into use with no copying.
    pub fn update_drive(&self) -> &str {
        let drives = self.update_drives();
        [self.config.update_drive.as_str(), "Hard drive"].into_iter().find_map(|name| drives.iter().copied().find(|&d| d == name)).unwrap_or(BESIDE_FLUX)
    }

    /// A chosen folder as the drive's name and the path on it, and whether
    /// that drive is there.
    fn folder_name(&self, folder: &str) -> (String, bool) {
        let path = Path::new(folder);
        let on = self.volumes.iter().find_map(|v| Some((v, path.strip_prefix(&v.root).ok()?)));
        match on {
            Some((volume, rest)) => (format!("{}: {}", volume.name, rest.display()), true),
            None => (folder.to_string(), false),
        }
    }

    pub fn menu_title(&self, kind: &MenuKind) -> String {
        match kind {
            MenuKind::Start => "Menu".into(),
            &MenuKind::Discs(index) => self.games.get(index).map_or_else(|| "Discs".into(), |game| game.name.clone()),
            MenuKind::Swap(..) => "Let the game change discs itself?".into(),
            MenuKind::Settings => "Settings".into(),
            MenuKind::Appearance => "Appearance".into(),
            MenuKind::Library => "Library".into(),
            MenuKind::Power => "Power".into(),
            MenuKind::Updates => "Title updates".into(),
            MenuKind::Update => self.update_title(),
            MenuKind::Trainers | MenuKind::Trainer(_) | MenuKind::TrainerStart => self.trainer_menu_title(kind),
            MenuKind::Hidden => "Hidden games".into(),
            MenuKind::Ftp => "FTP server".into(),
            MenuKind::File(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into()),
            MenuKind::Missing => match (self.no_sounds, self.no_icons) {
                (true, false) => "Sounds are missing".into(),
                (false, true) => "Icons are missing".into(),
                _ => "Sounds and icons are missing".into(),
            },
            MenuKind::Confirm { question, .. } => question.clone(),
        }
    }

    pub fn show(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), TOAST_SECONDS));
    }
}

/// " (3.2 MB/s)" for a file got in that time.
fn size_per_second(bytes: u64, seconds: u64) -> String {
    if seconds == 0 { String::new() } else { format!(" ({}/s)", theme::size_text(bytes / seconds)) }
}

/// What the screen needs after an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Redraw {
    /// Nothing changed; the last picture can stay.
    No,
    /// Only slow idle motion, which half the frame rate shows well enough.
    Ambient,
    /// Something moves or has changed.
    Yes,
}

/// Pictures being loaded: since when, the last frame and the longest so far.
struct Loading {
    since: Instant,
    last: Instant,
    longest: Duration,
    before: usize,
}

/// The processors a download's threads go to: a loader's and the downloads',
/// which share the decrypting and nothing else of it, and another loader's for
/// unpacking, hashing and writing what they bring.
fn download_places(platform: &impl Platform) -> [fn(); 3] {
    [platform.loaders()[0], platform.worker(), platform.loaders()[1]]
}

pub struct App<P: Platform> {
    /// Set where the renderer smooths edges itself.
    pub smoothed: bool,
    /// How long the last draw spent on the aisle of games, if it showed one:
    /// the heaviest thing drawn, so its frames are counted apart.
    pub aisle: Option<Duration>,
    pub platform: P,
    pub model: Model,
    pub assets: Assets,
    art: Art,
    /// The pictures being loaded now, timed to show whether it slows frames.
    loading: Option<Loading>,
    loads_noted: u8,
    /// Covers and details being fetched.
    downloads: Option<Downloader>,
    /// A disc's game appeared while they were.
    fetch_again: bool,
    /// Titles asked about since the start.
    tried_theirs: HashSet<u32>,
    watcher: Option<disc::Watcher>,
    /// What the drive holds.
    drive: Option<Disc>,
    /// What games were called before they were renamed.
    own_names: HashMap<String, String>,
    asking: Option<Receiver<updates::Answer>>,
    trainer_answer: Option<trainer_menus::Answer>,
    ftp: Option<ftp::Server>,
    fetching_update: Option<Receiver<updates::Answer>>,
    archive_update: Option<Receiver<archive::Progress>>,
    /// What is being downloaded may have changed: the library is to show it.
    coming_stale: bool,
    /// Downloads that are done, being looked at for the games they brought.
    landings: Vec<Landing>,
    /// Seconds until the downloads left unfinished are taken up again.
    resume_in: Option<f32>,
    /// An update being moved into or out of use.
    changing: Option<Receiver<updates::Answer>>,
    /// XboxUnity's covers for the title last looked at.
    listed: Option<(u32, Vec<Wrap>)>,
    /// A picked cover on its way, and the game it is for.
    choosing: Option<(String, Receiver<Result<PathBuf, String>>)>,
    /// A game whose cover has just become another.
    changed_cover: Option<String>,
    changing_since: Instant,
    deleting_update: bool,
    deleting: Option<Receiver<Result<String, String>>>,
    input: Input,
    /// Which set of card pictures is loaded: the grey one or not.
    card_art_grey: Option<bool>,
    /// The avatar is still to be asked for.
    avatar_wanted: bool,
    /// The avatar on show.
    actor: Option<Actor>,
    poll: f32,
    profile_poll: f32,
    /// The Marketplace's tab was showing last time.
    on_market: bool,
    /// When the memory left was last noted, while getting games.
    memory_noted: Option<Instant>,
    /// What another machine asks of the dashboard, the download it asked for
    /// that has not begun, and how long since it was told how things are.
    remote: Remote,
    asked_for: Option<String>,
    remote_told: f32,
}

/// A download that is done, until it is known what game it brought.
struct Landing {
    /// It as the library shows it meanwhile, unless it is part of a game that
    /// was here already.
    game: Option<Game>,
    name: String,
    /// Where it went.
    path: PathBuf,
    /// All drives are to be scanned should no game be found there.
    expected: bool,
    answer: Receiver<library::Found>,
}

/// The title ids the store may know, each once. Homebrew carries made-up ids,
/// which would find other games.
fn store_ids(games: &[Game]) -> Vec<u32> {
    let mut ids = Vec::new();
    // What is being downloaded is what will be looked at next.
    let (coming, here): (Vec<&Game>, Vec<&Game>) = games.iter().partition(|game| game.is_awaited());
    for game in coming.into_iter().chain(here) {
        let Some(id) = game.title_id.filter(|&id| id != 0) else { continue };
        if matches!(game.category, Category::Xbox360 | Category::Arcade | Category::Originals) && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

impl<P: Platform> App<P> {
    pub fn new(platform: P, store: &mut dyn TextureStore) -> Self {
        let home = platform.home_dir();
        let config = Config::load(&home);
        let info = platform.system_info();
        let clock = platform.local_time();
        let model = Model {
            config,
            games: Vec::new(),
            volumes: Vec::new(),
            nxe: nxe::State::default(),
            flow: coverflow::State::default(),
            blades: blades::State::default(),
            prism: prism::State::default(),
            overlays: Vec::new(),
            toast: None,
            idle: 0.0,
            tray_open: false,
            info,
            profile: None,
            gamerpic: None,
            card_art: CardArt::default(),
            avatar: Avatar::Loading,
            clock,
            scanning: None,
            downloading: None,
            disc: None,
            disc_in: Smooth::new(1.0, 3.2),
            updates: None,
            trainers: Trainers::default(),
            upgrade: update_menus::Upgrade::default(),
            ftp_at: None,
            download: None,
            busy: None,
            store: Store::new(archive::load_account(&home), Vec::new()),
            saving: 0,
            on_usb: platform.on_usb(),
            setup: None,
            no_sounds: false,
            no_icons: false,
            warn_missing: false,
            starts_flux: setup::starts_flux(&platform.console_setup()),
        };
        // Copies of pictures are saved by it as well as downloads.
        drive::start(platform.worker());
        crate::launchbox::prepare(platform.worker());
        let remote = Remote::watch(home.clone(), platform.worker());
        let art = Art::new(platform.loaders(), platform.home_dir().join("Cache"));
        let assets = Assets::new(store, platform.full_resolution());
        let mut app = Self { smoothed: false, aisle: None, platform, model, assets, art, downloads: None, fetch_again: false, tried_theirs: HashSet::new(), watcher: None, drive: None, own_names: HashMap::new(), asking: None, trainer_answer: None, ftp: None, fetching_update: None, archive_update: None, coming_stale: true, landings: Vec::new(), resume_in: None, changing: None, listed: None, choosing: None, changed_cover: None, changing_since: Instant::now(), deleting_update: false, deleting: None, loading: None, loads_noted: 0, input: Input::default(), card_art_grey: None, avatar_wanted: true, actor: None, poll: 0.0, profile_poll: 0.0, on_market: false, memory_noted: None, remote, asked_for: None, remote_told: 0.0 };
        app.model.trainers.kept = crate::trainers::kept_titles(&home);
        app.model.trainers.runs = app.platform.runs_trainers();
        app.watcher = app.platform.disc_root().and_then(|root| disc::Watcher::start(root, app.platform.worker()));
        app.rescan();
        app.resume_in = (app.model.store.restore(&home) > 0).then_some(RESUME_AFTER);
        if app.model.config.ftp {
            app.start_ftp();
        }
        if !app.model.config.setup_done {
            app.open_setup();
        } else if app.model.config.emulator_pending {
            app.model.setup = Setup::resume_emulator(app.platform.console_setup(), home.join(EMULATOR_BEFORE), app.platform.worker()).map(Box::new);
            app.model.config.emulator_pending = false;
        }
        app.read_profile(store);
        app.load_card_art(store);
        let sounds = sound::load(&home.join("sounds"));
        app.model.no_sounds = sounds.is_empty();
        app.model.no_icons = app.model.card_art.is_empty();
        app.model.warn_missing = app.model.config.warn_missing && (app.model.no_sounds || app.model.no_icons);
        if app.model.warn_missing {
            app.platform.note(&format!("missing beside flux.xex:{}{}", if app.model.no_sounds { " sounds" } else { "" }, if app.model.no_icons { " icons" } else { "" }));
        }
        app.platform.load_sounds(sounds);
        app
    }

    /// Picks up who is signed in. True when that changed.
    fn read_profile(&mut self, store: &mut dyn TextureStore) -> bool {
        let profile = self.platform.profile();
        if profile == self.model.profile {
            return false;
        }
        if let Some(texture) = self.model.gamerpic.take() {
            let _ = store.destroy_texture(texture);
        }
        self.model.gamerpic = profile
            .as_ref()
            .and_then(|p| xbox360_image::decode(p.picture.as_deref()?).ok())
            .and_then(|image| store.create_texture(image).ok());
        let name = |p: &Option<Profile>| p.as_ref().map(|p| p.name.clone());
        self.avatar_wanted |= name(&profile) != name(&self.model.profile);
        self.model.profile = profile;
        true
    }

    /// Reads the card pictures that go with the accent colour, if the ones
    /// loaded do not. True when it did.
    fn load_card_art(&mut self, store: &mut dyn TextureStore) -> bool {
        let grey = nxe::recoloured(&self.model);
        if self.card_art_grey == Some(grey) {
            return false;
        }
        self.card_art_grey = Some(grey);
        self.model.card_art.release(store);
        let folder = self.platform.home_dir().join("icons");
        let folder = if grey { folder.join("grey") } else { folder };
        self.model.card_art = CardArt::load(&folder, store);
        true
    }

    fn set_avatar(&mut self, store: &mut dyn TextureStore, avatar: Avatar, actor: Option<Actor>) {
        self.model.avatar = avatar;
        if let Some(old) = std::mem::replace(&mut self.actor, actor) {
            old.release(store);
        }
    }

    /// Asks for the avatar of whoever has signed in, and takes it when it
    /// has loaded. True when what is shown changed.
    fn update_avatar(&mut self, store: &mut dyn TextureStore) -> bool {
        if !self.model.config.avatar {
            return false;
        }
        let asked = std::mem::take(&mut self.avatar_wanted);
        if asked {
            self.set_avatar(store, Avatar::Loading, None);
            self.platform.load_avatar(AVATAR_HEIGHT);
        }
        let Some(answer) = self.platform.avatar() else {
            return asked;
        };
        match answer.and_then(|puppet| Actor::new(*puppet, store)) {
            Some(actor) => self.set_avatar(store, Avatar::Ready(actor.picture()), Some(actor)),
            None => self.set_avatar(store, Avatar::Blank, None),
        }
        true
    }

    /// Moves the avatar's animation on, while it is on screen and the console
    /// is not resting. True when its pose changed.
    fn animate_avatar(&mut self, dt: f32) -> bool {
        if self.model.resting() || !nxe::shows_avatar(&self.model) {
            return false;
        }
        self.actor.as_mut().is_some_and(|actor| actor.advance(dt))
    }

    fn rescan(&mut self) {
        let volumes = self.platform.volumes();
        self.model.volumes = volumes.clone();
        self.share_drives();
        let mut pending = volumes;
        if let Some(root) = self.platform.disc_root() {
            pending.retain(|v| v.root != root);
        }
        pending.reverse();
        self.model.scanning = Some((Scanner::new(&self.platform.home_dir()), pending));
    }

    /// Scans one drive. True when the library changed.
    fn scan_step(&mut self, store: &mut dyn TextureStore) -> bool {
        let Some((scanner, pending)) = &mut self.model.scanning else {
            return false;
        };
        if let Some(volume) = pending.pop() {
            scanner.volume(&volume, &self.model.config.scan);
            return false;
        }
        if let Some((scanner, _)) = self.model.scanning.take() {
            self.art.clear(store);
            self.model.games = scanner.finish();
            self.art.prefetch(&self.model.games);
            self.prepare_screenshots();
            // The games are new ones: the disc's is to be found among them.
            self.model.disc = None;
            self.own_names.clear();
            self.apply_names();
            self.place_disc(store);
            // Menus that name games by position are stale now.
            self.close_pages(0);
            self.coming_stale = true;
            self.sync_coming(store);
            self.fetch_missing();
        }
        true
    }

    /// Changes which games there are, and has all that names one by its
    /// position follow it. `renamed` is of keys, from the old to the new.
    fn reshape(&mut self, renamed: Option<(&str, &str)>, change: impl FnOnce(&mut Vec<Game>)) {
        let follow = |key: String| match renamed {
            Some((old, new)) if old == key => new.to_string(),
            _ => key,
        };
        let model = &mut self.model;
        let before: Vec<String> = model.games.iter().map(|game| follow(game.key())).collect();
        let at: Vec<usize> = theme::cursors(model).0.to_vec();
        let chosen: Vec<Option<String>> = Filter::ALL.iter().zip(&at).map(|(&filter, &at)| Some(before[*model.games_in(filter).get(at)?].clone())).collect();

        // A game that is only in the drive stays the last.
        let added = if matches!(model.disc, Some(InDrive { added: true, .. })) { model.games.pop() } else { None };
        change(&mut model.games);
        model.games.extend(added);

        let to: Vec<Option<usize>> = before.iter().map(|key| model.games.iter().position(|game| game.key() == *key)).collect();
        let now = |at: usize| to.get(at).copied().flatten();
        model.disc = model.disc.and_then(|disc| Some(InDrive { at: now(disc.at)?, ..disc }));
        prism::renumber(&mut model.prism, &now);
        for (i, &filter) in Filter::ALL.iter().enumerate() {
            let Some(key) = &chosen[i] else { continue };
            let games = model.games_in(filter);
            let Some(place) = games.iter().position(|&game| model.games[game].key() == *key) else { continue };
            // Whoever is still at the start of it stays there, and sees what
            // is being downloaded.
            if at[i] == 0 && !model.games[games[place]].is_awaited() && games[..place].iter().all(|&game| model.games[game].is_awaited()) {
                continue;
            }
            let (cursors, row) = theme::cursors(model);
            let old = std::mem::replace(&mut cursors[i], place);
            // The row is moved with it, so that nothing seems to happen.
            if let Some((showing, pos)) = row
                && showing == i
            {
                pos.value += place as f32 - old as f32;
                pos.target = place as f32;
            }
        }
        let moved = to.iter().enumerate().any(|(old, new)| *new != Some(old));
        let gone = model.overlays.iter_mut().position(|overlay| match overlay {
            Overlay::Page(page) => match now(page.game) {
                Some(at) => {
                    page.game = at;
                    false
                }
                None => true,
            },
            // These name a game by its position, and are soon opened again.
            Overlay::Menu { kind: MenuKind::Discs(_) | MenuKind::Swap(..), .. } => moved,
            Overlay::Menu { kind: MenuKind::Confirm { action, .. }, .. } => moved && matches!(**action, Action::Delete(_)),
            _ => false,
        });
        if let Some(first) = gone {
            model.overlays.truncate(first);
        }
        self.art.renumber(&self.model.games);
    }

    /// Whether covers or details are being fetched.
    pub fn online_work(&self) -> bool {
        self.downloads.is_some()
    }

    /// The store was changed from outside, as the preview does.
    pub fn store_changed(&mut self) {
        self.coming_stale = true;
    }

    /// Has the library show the games being downloaded as they now are. True
    /// when anything changed.
    fn sync_coming(&mut self, store: &mut dyn TextureStore) -> bool {
        // A scan makes the list anew, and comes back here.
        if self.model.scanning.is_some() || !std::mem::take(&mut self.coming_stale) {
            return false;
        }
        let mut awaited: Vec<Game> = Vec::new();
        let mut parts: Vec<(usize, Coming)> = Vec::new();
        for entry in coming::entries(&self.model.store, &self.model.volumes) {
            // More of a game that is here: another of its discs, or it again.
            let known = entry.title_id.filter(|&id| id != 0 && matches!(entry.category, Category::Xbox360 | Category::Arcade));
            let here = known.and_then(|id| self.model.games.iter().position(|game| !game.is_awaited() && game.volume == entry.volume && game.title_id == Some(id)));
            match here {
                Some(at) => parts.push((at, entry.coming)),
                None if entry.adds => {}
                None => awaited.push(entry.game()),
            }
        }
        for game in self.landings.iter().filter_map(|landing| landing.game.as_ref()) {
            if !awaited.iter().any(|other| other.path == game.path) {
                awaited.push(game.clone());
            }
        }
        for game in self.model.games.iter_mut().filter(|game| !game.is_awaited()) {
            game.coming = None;
        }
        for (at, coming) in parts {
            self.model.games[at].coming = Some(coming);
        }

        let home = self.platform.home_dir();
        let old: Vec<Game> = self.model.games.iter().filter(|game| game.is_awaited()).cloned().collect();
        let mut asked = false;
        let mut changed_covers = Vec::new();
        for game in &mut awaited {
            match old.iter().find(|old| old.path == game.path) {
                Some(old) if old.title_id == game.title_id => game.cover = old.cover.clone(),
                old => {
                    game.cover = library::cover_of(&home, game);
                    if old.is_some_and(|old| old.cover != game.cover) {
                        changed_covers.push(game.key());
                    }
                    asked |= page::published(game).is_some();
                }
            }
        }
        if old.iter().map(|game| &game.path).eq(awaited.iter().map(|game| &game.path)) {
            for game in awaited {
                if let Some(place) = self.model.games.iter_mut().find(|old| old.path == game.path) {
                    *place = game;
                }
            }
        } else {
            for gone in old.iter().filter(|old| !awaited.iter().any(|game| game.path == old.path)) {
                // One that was cancelled is no favourite any more.
                self.model.config.favourites.retain(|key| *key != gone.key());
                self.art.forget(&gone.key(), store);
            }
            self.reshape(None, |games| {
                games.retain(|game| !game.is_awaited());
                games.extend(awaited);
            });
            self.apply_names();
        }
        // Its page may have fewer buttons than it had.
        for at in 0..self.model.overlays.len() {
            if let Overlay::Page(page) = &self.model.overlays[at] {
                let last = page::choices(&self.model, page.game).len().saturating_sub(1);
                if let Overlay::Page(page) = &mut self.model.overlays[at] {
                    page.at = page.at.min(last);
                }
            }
        }
        for key in changed_covers {
            if let Some(at) = self.model.games.iter().position(|game| game.key() == key) {
                self.reload_cover(at, store);
            }
        }
        if asked {
            // Its cover and details are fetched while the game itself is.
            self.prepare_screenshots();
            if self.downloads.is_some() {
                self.fetch_again = true;
            } else {
                self.fetch_missing();
            }
        }
        true
    }

    /// Looks, away from the drawing, at what game a download brought.
    fn land(&mut self, title: &Title, path: &Path) {
        let Some(volume) = self.model.volumes.iter().find(|volume| path.starts_with(&volume.root)).cloned() else {
            self.rescan();
            return;
        };
        let shown = self.model.games.iter().find(|game| game.coming.as_ref().is_some_and(|coming| coming.files.iter().any(|file| *file == title.file)));
        let name = shown.map_or_else(|| title.plain_name(), |game| game.name.clone());
        let game = shown.filter(|game| game.is_awaited()).cloned().map(|mut game| {
            if let Some(coming) = &mut game.coming {
                (coming.stage, coming.fraction, coming.beside, coming.installed, coming.disc) = (Stage::Installing, 1.0, 1.0, 1.0, None);
            }
            game
        });
        // A disc that only adds to a game brings none.
        let expected = game.is_some();
        let (send, answer) = mpsc::channel();
        let (home, at, worker) = (self.platform.home_dir(), path.to_path_buf(), self.platform.worker());
        let started = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
            worker();
            let _ = send.send(library::look_at(&home, &volume, &at));
        });
        if started.is_err() {
            self.rescan();
            return;
        }
        self.landings.push(Landing { game, name, path: path.to_path_buf(), expected, answer });
    }

    /// Puts the games that downloads brought in their places. True when the
    /// screen changed.
    fn take_landings(&mut self, store: &mut dyn TextureStore) -> bool {
        if self.model.scanning.is_some() {
            return false;
        }
        let mut answers = Vec::new();
        self.landings.retain_mut(|landing| match landing.answer.try_recv() {
            Ok(found) => {
                answers.push((landing.game.take(), std::mem::take(&mut landing.name), std::mem::take(&mut landing.path), landing.expected, Some(found)));
                false
            }
            Err(TryRecvError::Empty) => true,
            Err(TryRecvError::Disconnected) => {
                answers.push((landing.game.take(), String::new(), PathBuf::new(), true, None));
                false
            }
        });
        let changed = !answers.is_empty();
        for (shown, name, path, expected, found) in answers {
            self.coming_stale = true;
            let Some(found) = found.filter(|found| !found.games.is_empty()) else {
                // It may be somewhere Flux did not think of.
                if expected {
                    self.rescan();
                }
                continue;
            };
            let holds = |game: &&Game| game.path.starts_with(&path) || game.discs.iter().any(|disc| disc.path == path);
            let game = found.games.iter().find(holds).unwrap_or(&found.games[0]);
            let (key, title_id, cover) = (game.key(), game.title_id, game.cover.clone());
            if let Some(id) = title_id.filter(|&id| id != 0) {
                self.model.store.learn_of(&name, id);
            }
            let old = shown.map(|game| (game.key(), game.cover));
            if let Some((old, had)) = &old {
                if self.model.config.is_favourite(old) {
                    self.model.config.toggle_favourite(old);
                    if !self.model.config.is_favourite(&key) {
                        self.model.config.toggle_favourite(&key);
                    }
                    self.save();
                }
                if *had == cover && cover.is_some() {
                    self.art.rename(old, &key);
                }
            }
            self.reshape(old.as_ref().map(|(old, _)| (old.as_str(), key.as_str())), |games| {
                let mut coming: Vec<Game> = games.extract_if(.., |game| game.is_awaited()).collect();
                coming.retain(|game| Some(game.key()) != old.as_ref().map(|(old, _)| old.clone()));
                library::merge(games, found);
                games.extend(coming);
            });
            self.apply_names();
            // The disc in the drive may be of it.
            if self.drive.as_ref().is_some_and(|disc| disc.title_id.is_some() && disc.title_id == title_id) {
                self.place_disc(store);
            }
            if self.downloads.is_some() {
                self.fetch_again = true;
            } else {
                self.fetch_missing();
            }
        }
        changed
    }

    /// Takes in a change of disc. True when the screen changed.
    fn watch_disc(&mut self, store: &mut dyn TextureStore) -> bool {
        let Some(found) = self.watcher.as_mut().and_then(disc::Watcher::poll) else {
            return false;
        };
        match &found {
            Some(disc) => {
                self.platform.note(&format!("disc: {:08X} {}", disc.title_id.unwrap_or(0), disc.name.as_deref().unwrap_or("unnamed")));
                self.model.tray_open = false;
                self.model.disc_in.value = 0.0;
                self.model.disc_in.target = 1.0;
            }
            None => self.platform.note("disc: none"),
        }
        self.drive = found;
        self.place_disc(store);
        true
    }

    /// Puts the game in the drive among the games, or notes which of them it
    /// is.
    fn place_disc(&mut self, store: &mut dyn TextureStore) {
        if let Some(InDrive { at, added: true }) = self.model.disc.take()
            && at + 1 == self.model.games.len()
            && let Some(game) = self.model.games.pop()
        {
            self.art.forget(&game.key(), store);
            self.close_pages(at);
        }
        let Some(disc) = self.drive.clone() else {
            return;
        };
        let installed = disc.title_id.and_then(|id| {
            self.model.games.iter().position(|game| {
                game.title_id == Some(id) && matches!(game.category, Category::Xbox360 | Category::Arcade | Category::Originals)
            })
        });
        if let Some(at) = installed {
            self.model.disc = Some(InDrive { at, added: false });
            return;
        }
        let home = self.platform.home_dir();
        let name = disc.name.or_else(|| details::title(&home.join("Details"), disc.title_id?)).unwrap_or_else(|| "Game Disc".into());
        let category = if disc.kind == LaunchKind::Xbe { Category::Originals } else { Category::Xbox360 };
        self.model.disc = Some(InDrive { at: self.model.games.len(), added: true });
        let mut game = Game { name, path: disc.path, kind: disc.kind, category, title_id: disc.title_id, cover: None, thumbnail: disc.thumbnail, volume: DISC_VOLUME.into(), discs: Vec::new(), coming: None };
        game.cover = library::cover_of(&home, &game);
        self.model.games.push(game);
        self.apply_names();
        if self.downloads.is_some() {
            self.fetch_again = true;
        } else {
            self.fetch_missing();
        }
    }

    /// Reads what is saved about the games, now rather than while drawing,
    /// when the drive may be busy, and has their pictures made ready.
    fn prepare_screenshots(&mut self) {
        for id in store_ids(&self.model.games) {
            if let Some(path) = self.art.details.get(id).picture {
                self.prepare_screenshot(path);
            }
        }
    }

    /// Has a picture made ready at the size the theme shows it.
    fn prepare_screenshot(&mut self, path: PathBuf) {
        if self.model.config.theme == ThemeKind::Prism {
            self.art.prepare_wide(path.clone());
        }
        self.art.prepare_file(path);
    }

    /// Starts fetching the covers, details and pictures that games are missing.
    fn fetch_missing(&mut self) {
        if self.downloads.is_some() || self.model.scanning.is_some() || !self.model.config.download_covers || !self.platform.online() {
            return;
        }
        let home = self.platform.home_dir();
        let folders = Folders { covers: home.join("Covers"), details: home.join("Details") };
        let mut tried = std::mem::take(&mut self.tried_theirs);
        let wants: Vec<Want> = store_ids(&self.model.games)
            .into_iter()
            .filter_map(|title_id| {
                let theirs = self.model.games.iter().filter(|game| game.title_id == Some(title_id)).find_map(page::theirs);
                // What LaunchBox has and is not here yet is asked for once
                // each start, whatever the others said before.
                let untried = !tried.contains(&title_id);
                let scan = untried && theirs.is_some_and(|theirs| theirs.front.is_some());
                let wide = untried && theirs.is_some_and(|theirs| theirs.back.is_some() || !theirs.shots().is_empty());
                // A cover the user put there is left alone.
                let cover = self.model.games.iter().filter(|game| game.title_id == Some(title_id)).any(|game| {
                    let fetched = game.cover.as_deref().is_some_and(|path| path.starts_with(&folders.covers));
                    // Nor one fetched already and not yet written.
                    (game.cover.is_none() || fetched) && !covers::on_the_way(&folders.covers, title_id) && (covers::wanted(&folders.covers, title_id, game.cover.is_some()) || (scan && game.cover.is_none()))
                });
                let details = details::wanted(&folders.details, title_id) || (wide && details::picture(&folders.details, title_id).is_none());
                (cover || details).then_some(Want { title_id, cover, details, theirs })
            })
            .collect();
        tried.extend(wants.iter().map(|want| want.title_id));
        self.tried_theirs = tried;
        if !wants.is_empty() {
            self.platform.note(&format!("fetching what {} titles are missing", wants.len()));
            self.downloads = Downloader::start(folders, wants, self.platform.worker());
        }
    }

    /// Has the picture of the game at `index` follow its cover, which has
    /// changed.
    fn reload_cover(&mut self, index: usize, store: &mut dyn TextureStore) {
        let Some(game) = self.model.games.get(index) else { return };
        let (key, cover) = (game.key(), game.cover.clone());
        // A picture on screen stays until the new one is ready.
        if cover.is_some() && self.art.refresh(index, &key) {
            return;
        }
        self.art.forget(&key, store);
        if let Some(path) = cover {
            self.art.prepare_cover(key, path);
        }
    }

    /// Takes in what the fetching has done. True when the screen changed.
    fn take_downloads(&mut self, store: &mut dyn TextureStore) -> bool {
        let Some(downloads) = &mut self.downloads else {
            return false;
        };
        let Some(event) = downloads.poll() else {
            return false;
        };
        match event {
            covers::Event::Saved { title_id, path } => {
                for at in 0..self.model.games.len() {
                    let game = &mut self.model.games[at];
                    if game.title_id == Some(title_id) && game.cover.as_ref().is_none_or(|old| old.parent() == path.parent()) {
                        game.cover = Some(path.clone());
                        self.reload_cover(at, store);
                    }
                }
                true
            }
            covers::Event::Front { path } => {
                self.art.forget_file(&path, store);
                true
            }
            covers::Event::Described { title_id, info, name } => {
                if let Some(path) = info.picture.clone() {
                    self.prepare_screenshot(path);
                }
                self.art.details.put(title_id, info);
                // A disc with no name of its own now has the store's.
                if let Some(InDrive { at, added: true }) = self.model.disc
                    && let Some(game) = self.model.games.get_mut(at)
                    && game.title_id == Some(title_id)
                    && game.name == "Game Disc"
                    && !name.is_empty()
                {
                    game.name = name;
                }
                true
            }
            covers::Event::Progress(progress) => {
                self.model.downloading = Some(progress);
                true
            }
            covers::Event::Note(line) => {
                self.platform.note(&line);
                false
            }
            covers::Event::Done { got, offline } => {
                self.downloads = None;
                self.model.downloading = None;
                if std::mem::take(&mut self.fetch_again) && !offline {
                    self.fetch_missing();
                }
                if offline {
                    self.platform.note("downloads: nothing answered; trying again at the next scan");
                    self.model.show("Game art could not be downloaded");
                } else if got.covers + got.screenshots > 0 {
                    self.model.show(format!("Downloaded {} and {}", theme::counted(got.covers, "cover"), theme::counted(got.screenshots, "screenshot")));
                }
                true
            }
        }
    }

    /// Opens the screen of covers for the game at `index`.
    fn show_covers(&mut self, index: usize) {
        let Some(game) = self.model.games.get(index) else { return };
        let Some(title_id) = page::published(game) else { return };
        let mut picker = Picker::new(game.key(), game.name.clone(), title_id);
        picker.current = game.cover.as_ref().and_then(|path| fs::metadata(path).ok()).map(|file| file.len());
        picker.picked = game.cover.as_deref().and_then(Path::parent).is_some_and(|folder| folder.ends_with(library::CHOSEN));
        if self.platform.online() {
            // A list already had for this title is not asked for again.
            let known = self.listed.as_ref().filter(|(id, _)| *id == title_id).map(|(_, list)| list.clone());
            picker.start(covers::Sources::default().unity, known, self.platform.worker());
        } else {
            picker.list = Some(Err("no network".to_string()));
        }
        self.model.overlays.push(Overlay::Covers(picker));
    }

    /// Downloads the cover chosen on that screen for its game.
    fn use_cover(&mut self) {
        let Some(Overlay::Covers(picker)) = self.model.overlays.last_mut() else { return };
        let Some(wrap) = picker.wraps().get(picker.at) else { return };
        let Some(game) = self.model.games.iter().find(|game| game.key() == picker.key) else { return };
        let folder = self.platform.home_dir().join("Covers").join(library::CHOSEN);
        let done = picker::save(wrap.url.clone(), folder, library::chosen_stem(game), self.platform.worker());
        picker.saving = done.is_some();
        self.choosing = done.map(|done| (picker.key.clone(), done));
    }

    /// Forgets the cover picked for the game on that screen.
    fn usual_cover(&mut self) {
        let Some(Overlay::Covers(picker)) = self.model.overlays.pop() else { return };
        let home = self.platform.home_dir();
        let Some(game) = self.model.games.iter_mut().find(|game| game.key() == picker.key) else { return };
        covers::remove(&home.join("Covers").join(library::CHOSEN), &library::chosen_stem(game));
        game.cover = library::cover_of(&home, game);
        self.changed_cover = Some(picker.key);
        self.model.show("Back to the usual cover");
        self.fetch_missing();
    }

    /// Takes in what the screen of covers is waiting for. True when the screen
    /// changed.
    fn take_covers(&mut self, store: &mut dyn TextureStore) -> bool {
        let mut changed = false;
        let open = self.model.overlays.iter_mut().find_map(|overlay| match overlay {
            Overlay::Covers(picker) => Some(picker),
            _ => None,
        });
        match open {
            Some(picker) => {
                while let Some(answer) = picker.poll() {
                    changed = true;
                    match answer {
                        picker::Answer::Listed(Ok(list)) => self.listed = Some((picker.title_id, list)),
                        picker::Answer::Listed(Err(why)) => self.platform.note(&format!("covers {:08X}: {why}", picker.title_id)),
                        picker::Answer::Front(at, Some(bytes)) => {
                            if let Some(wrap) = picker.wraps().get(at) {
                                self.art.hold(&wrap.front, bytes);
                            }
                        }
                        picker::Answer::Front(_, None) => {}
                    }
                }
            }
            None => self.art.release_held(store),
        }
        if let Some((key, done)) = &self.choosing
            && let Ok(result) = done.try_recv()
        {
            let key = key.clone();
            self.choosing = None;
            changed = true;
            match result {
                Ok(path) => {
                    self.platform.note(&format!("cover picked: {}", path.display()));
                    if let Some(game) = self.model.games.iter_mut().find(|game| game.key() == key) {
                        game.cover = Some(path);
                        self.changed_cover = Some(key.clone());
                    }
                    if matches!(self.model.overlays.last(), Some(Overlay::Covers(picker)) if picker.key == key) {
                        self.model.overlays.pop();
                    }
                    self.model.show("Cover changed");
                }
                Err(why) => {
                    self.platform.note(&format!("cover not picked: {why}"));
                    if let Some(Overlay::Covers(picker)) = self.model.overlays.last_mut() {
                        picker.saving = false;
                    }
                    self.model.show("The cover could not be downloaded");
                }
            }
        }
        // A game whose cover is another one now has it loaded afresh.
        if let Some(key) = self.changed_cover.take() {
            if let Some(at) = self.model.games.iter().position(|game| game.key() == key) {
                self.reload_cover(at, store);
            }
            changed = true;
        }
        changed
    }

    /// Closes the pages of the games from `at` on, and what is over them.
    fn close_pages(&mut self, at: usize) {
        if let Some(first) = self.model.overlays.iter().position(|o| matches!(o, Overlay::Page(page) if page.game >= at)) {
            self.model.overlays.truncate(first);
        }
    }

    /// Calls renamed games what they were renamed to, and the rest what they
    /// are called.
    fn apply_names(&mut self) {
        for game in &mut self.model.games {
            let key = game.key();
            match self.model.config.name_of(&key) {
                Some(name) => {
                    self.own_names.entry(key).or_insert_with(|| game.name.clone());
                    game.name = name.to_string();
                }
                None => {
                    if let Some(own) = self.own_names.remove(&key) {
                        game.name = own;
                    }
                }
            }
        }
    }

    fn rename(&mut self, game: &str, name: &str) {
        // The game's own name again is no renaming.
        let current = self.model.games.iter().find(|g| g.key() == game).map(|g| g.name.clone());
        let own = self.own_names.get(game).cloned().or(current);
        let name = if own.as_deref() == Some(name.trim()) { "" } else { name };
        self.model.config.set_name(game, name);
        self.apply_names();
        self.save();
    }

    fn delete(&mut self, index: usize) {
        let Some(game) = self.model.games.get(index) else { return };
        let home = self.platform.home_dir();
        let Some(paths) = library::removable(game, &self.model.volumes, &self.model.config.scan, &home) else {
            self.model.show("This game shares its folder, so use the File Manager");
            return;
        };
        let name = game.name.clone();
        let added = library::disc_content(game, &self.model.games, &self.model.volumes);
        self.platform.note(&format!("deleting {}", paths[0].display()));
        self.close_pages(0);
        let (send, done) = mpsc::channel();
        let worker = self.platform.worker();
        self.model.busy = Some(format!("Deleting {name}…"));
        let started = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
            worker();
            let remove = |path: &PathBuf| match fs::metadata(path) {
                Ok(found) if found.is_dir() => fs::remove_dir_all(path),
                Ok(_) => fs::remove_file(path),
                // A package with no folder of data beside it.
                Err(_) => Ok(()),
            };
            // What an install disc added goes with the game.
            let added = added.map(|list| library::listed(&list)).unwrap_or_default();
            let result = paths.iter().chain(&added).try_for_each(remove);
            let _ = send.send(result.map(|()| format!("Deleted {name}")).map_err(|error| format!("Could not delete it all: {error}")));
        });
        match started {
            Ok(_) => self.deleting = Some(done),
            Err(_) => self.model.busy = None,
        }
    }

    /// Where the console takes updates from: its hard drive if it has one.
    fn update_places(&self, title_id: u32) -> Option<Places> {
        let volumes = &self.model.volumes;
        let drive = volumes.iter().find(|v| v.name == "Hard drive").or_else(|| volumes.first())?;
        // The one picked first, then wherever else updates may be waiting.
        let folder = |name: &str| match volumes.iter().find(|v| v.name == name) {
            Some(volume) => volume.root.join("TitleUpdates"),
            None => self.platform.home_dir().join("TitleUpdates"),
        };
        let picked = self.model.update_drive();
        let others = self.model.update_drives().into_iter().filter(|&name| name != picked);
        let stores: Vec<PathBuf> = std::iter::once(picked).chain(others).map(folder).collect();
        Some(Places::new(&stores, &drive.root, title_id))
    }

    fn step_update_drive(&mut self, by: isize) {
        let drives = self.model.update_drives();
        let at = drives.iter().position(|&d| d == self.model.update_drive()).unwrap_or(0);
        let next = drives[(at as isize + by).rem_euclid(drives.len() as isize) as usize].to_string();
        self.model.config.update_drive = next;
        let title_id = self.model.updates.as_ref().map(|u| u.places.title_id);
        let places = title_id.and_then(|id| self.update_places(id));
        if let (Some(shown), Some(places)) = (&mut self.model.updates, places) {
            shown.places = places;
        }
        self.save();
    }

    /// Opens the Marketplace: its tab, where the theme has one, or else the
    /// screen for choosing what to get.
    fn open_store(&mut self) {
        self.model.overlays.retain(|o| !matches!(o, Overlay::Menu { .. }));
        match self.model.config.theme {
            ThemeKind::Nxe => nxe::show_market(&mut self.model),
            ThemeKind::Blades => blades::show_market(&mut self.model),
            ThemeKind::Coverflow | ThemeKind::Prism => {
                self.ready_store();
                self.model.overlays.push(Overlay::Store);
            }
        }
    }

    /// Has the Marketplace find out what there is and what is installed.
    fn ready_store(&mut self) {
        let games = self.model.games.iter().filter(|game| !game.is_awaited()).map(|game| game.name.clone()).collect();
        self.open_stock();
        self.model.store.open(self.platform.home_dir(), games, self.platform.worker());
    }

    /// Readies the store's pictures, and tells it what is on the console.
    fn open_stock(&mut self) {
        let mine = self.model.games.iter().filter(|game| !game.is_awaited()).filter_map(|game| game.title_id).collect();
        let day = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| (since.as_secs() / 86_400) as u32);
        let online = self.platform.online() && self.model.config.download_covers;
        self.model.store.stock.open(&self.platform.home_dir(), online, details::Sources::default(), self.platform.worker());
        self.model.store.stock_up(mine, day);
    }

    fn open_store_page(&mut self, page: store::Page) {
        self.ready_store();
        self.model.store.tabbed = true;
        self.model.overlays.push(Overlay::Store);
        self.model.store.enter(page, self.platform.home_dir(), download_places(&self.platform));
    }

    /// Readies the Marketplace as its tab is come to, which shows how much
    /// there is of each thing.
    fn watch_market_tab(&mut self) {
        let on = match self.model.config.theme {
            ThemeKind::Nxe => nxe::on_market(&self.model),
            ThemeKind::Blades => blades::on_market(&self.model),
            ThemeKind::Coverflow | ThemeKind::Prism => false,
        };
        if on && !self.on_market && self.model.overlays.is_empty() {
            self.ready_store();
            self.model.store.tabbed = true;
        }
        self.on_market = on;
    }

    fn step_store_drive(&mut self, by: isize) {
        let drives = self.model.store_drives();
        let Some(current) = self.model.store_volume().map(|v| v.name.clone()) else {
            self.model.show("There is no drive to put games on");
            return;
        };
        let at = drives.iter().position(|&d| d == current).unwrap_or(0);
        let next = drives[(at as isize + by).rem_euclid(drives.len().max(1) as isize) as usize].to_string();
        self.model.config.store_drive = next;
        self.save();
    }

    /// What a button does on the screen for getting games. True when it did
    /// something.
    fn store_press(&mut self, button: Button) -> bool {
        self.coming_stale = true;
        match self.model.store.press(button) {
            Ask::Nothing => return false,
            Ask::Moved => {}
            Ask::Close => drop(self.model.overlays.pop()),
            Ask::Download(at) => self.store_download(at),
            Ask::Turn(page) => {
                let home = self.platform.home_dir();
                self.model.store.enter(page, home, download_places(&self.platform));
            }
            Ask::Trainers(id) => self.show_trainers(id),
            Ask::Play(id) => match self.model.games.iter().position(|game| game.title_id == Some(id) && !game.is_awaited()) {
                Some(index) => self.perform(Action::Launch(index)),
                None => self.model.show("That game is no longer here"),
            },
            Ask::NextDrive => {
                self.step_store_drive(1);
                self.measure_offer();
            }
            Ask::Measure => self.measure_offer(),
            Ask::Refused(why) => self.model.show(why),
            Ask::Confirm => self.store_confirm(),
            Ask::Search => {
                let naming = Naming { keys: Keyboard::exact(&self.model.store.query), of: Typing::StoreSearch };
                self.model.overlays.push(Overlay::Keyboard(naming));
            }
            Ask::Type(field) => {
                let Some(form) = &self.model.store.form else { return false };
                let (keys, of) = match field {
                    Field::Email => (Keyboard::exact(&form.email), Typing::StoreEmail),
                    Field::Password => (Keyboard::secret(&form.password), Typing::StorePassword),
                };
                self.model.overlays.push(Overlay::Keyboard(Naming { keys, of }));
            }
            Ask::SignIn => self.model.store.submit(self.platform.worker()),
            Ask::Account => {
                if self.model.store.account.is_some() {
                    let question = "Sign out of the Internet Archive?".to_string();
                    self.model.overlays.push(Overlay::Menu { kind: MenuKind::Confirm { question, action: Box::new(Action::StoreSignOut) }, selected: 0 });
                } else {
                    self.model.store.show_form();
                }
            }
            Ask::StopAll => {
                // Asked first: it throws away what may have taken hours.
                let question = "Stop and delete what has downloaded?".to_string();
                self.model.overlays.push(Overlay::Menu { kind: MenuKind::Confirm { question, action: Box::new(Action::StoreStop) }, selected: 0 });
            }
        }
        true
    }

    /// Offers a game, saying what it takes, before anything is downloaded.
    fn store_download(&mut self, at: usize) {
        let model = &mut self.model;
        let Some(title) = model.store.title_at(at).cloned() else { return };
        // A game from discs is asked about as one, whichever stands for it.
        if let Some(set) = model.store.set_of(at) {
            model.store.open_pick(set, &model.config.store_region);
            // What is free has changed since the drives were last looked at.
            model.volumes = self.platform.volumes();
            self.measure_offer();
            return;
        }
        // Homebrew may be had again: it is how it is updated or mended.
        if title.brew.is_none() && model.store.is_installed(&title) {
            model.show("That is already on this console");
            return;
        }
        if model.store.is_queued(&title) {
            model.show("That is already on its way");
            return;
        }
        model.store.offer = Some(store::Offer { title, have: 0, there: false });
        // What is free has changed since the drives were last looked at.
        model.volumes = self.platform.volumes();
        self.measure_offer();
    }

    /// Looks for what of the game offered is on the drive picked already.
    fn measure_offer(&mut self) {
        let Some(root) = self.model.store_volume().map(|volume| volume.root.clone()) else { return };
        let store = &mut self.model.store;
        if let Some(pick) = &mut store.pick {
            for item in &mut pick.items {
                item.have = store.titles.get(item.disc.title as usize).map_or(0, |title| title.on_drive(&root));
            }
        }
        if let Some(offer) = &mut self.model.store.offer {
            offer.have = offer.title.on_drive(&root);
            offer.there = offer.title.brew.as_ref().is_some_and(|package| {
                let folder = package.folder(&root);
                folder != root && folder.is_dir()
            });
        }
    }

    /// Starts what was offered, or puts it in line, asking for the sign-in
    /// first if it is needed.
    fn store_confirm(&mut self) {
        let model = &mut self.model;
        let needs_account = model.store.pick.is_some() || model.store.offer.as_ref().is_some_and(|offer| offer.title.brew.is_none());
        if model.store.account.is_none() && needs_account {
            model.store.show_form();
            return;
        }
        let usb = model.store.offer.as_ref().is_some_and(store::Offer::usb);
        let Some((volume, room)) = model.store_volume().and_then(|volume| Some((volume, model.store.room(volume)?))) else {
            model.show(if usb { "It needs a USB drive: plug one in" } else { "There is no drive to put it on" });
            return;
        };
        if !room.allows() {
            let message = format!("{} needs {} more free", volume.name, theme::size_text(room.short()));
            model.show(message);
            return;
        }
        let (root, drive) = (volume.root.clone(), volume.name.clone());
        let later = model.store.active.is_some();
        let (name, count) = if let Some(pick) = &model.store.pick {
            // The region picked is offered first next time.
            let region = model.store.sets.get(pick.set).and_then(|set| model.store.sets.versions(set).get(pick.version)).map(|version| crate::discsets::read(&model.store.titles[version.title as usize].file).regions.to_string());
            if let Some(region) = region.filter(|region| *region != self.model.config.store_region) {
                self.model.config.store_region = region;
                self.save();
            }
            let Some(queued) = self.model.store.enqueue_pick(&root, &drive) else { return };
            queued
        } else {
            let Some(store::Offer { title, .. }) = model.store.offer.take() else { return };
            let name = title.name.to_string();
            model.store.enqueue(title, root, drive, false, None);
            (name, 1)
        };
        self.model.store.start_next(download_places(&self.platform));
        self.coming_stale = true;
        let discs = if count > 1 { format!(", {count} discs") } else { String::new() };
        self.model.show(if later { format!("{name} is added to the list{discs}") } else { format!("Getting {name}{discs}") });
    }

    /// Carries on with what was being downloaded when the dashboard closed,
    /// once it has had time to come up and the network with it. True when
    /// that happened.
    fn resume_downloads(&mut self, dt: f32) -> bool {
        let Some(left) = &mut self.resume_in else { return false };
        *left -= dt;
        if *left > 0.0 {
            return false;
        }
        self.resume_in = None;
        let roots: Vec<PathBuf> = self.platform.volumes().into_iter().map(|volume| volume.root).collect();
        self.model.store.resume(&roots, download_places(&self.platform));
        let waiting = self.model.store.waiting();
        if let Some(active) = &self.model.store.active {
            let more = if waiting > 0 { format!(", and {waiting} more") } else { String::new() };
            let message = format!("Carrying on with {}{more}", active.name());
            self.platform.note(&format!("archive: {message}"));
            self.model.show(message);
        } else if waiting > 0 {
            self.model.show("Sign in on the Marketplace to carry on downloading");
        }
        true
    }

    /// Does what was asked from another machine, and says how things go. True
    /// when the screen is to change.
    fn follow_remote(&mut self, dt: f32) -> bool {
        self.remote_told += dt;
        if self.remote_told >= 1.0 {
            self.remote_told = 0.0;
            let download = self.model.store.active.as_ref().map_or_else(
                || format!("not downloading; {} waiting", self.model.store.waiting()),
                |active| format!("downloading {}: {} of {} bytes at {:.0} KB/s", active.title.file, active.done, active.total, active.speed / 1024.0),
            );
            self.remote.say(download);
        }
        let mut changed = false;
        while let Some(command) = self.remote.next() {
            match command {
                Command::Status => {}
                Command::Restart => {
                    let own = self.platform.home_dir().join("flux.xex");
                    if let Err(why) = self.platform.launch(&own, LaunchKind::Xex) {
                        self.remote.note(&format!("remote: could not restart: {why}"));
                    }
                }
                Command::Download(file) => {
                    self.model.store.read_list(self.platform.worker());
                    self.asked_for = Some(file);
                }
                Command::Stop(file) => {
                    let stopped = self.model.store.stop_these(std::slice::from_ref(&file));
                    self.model.store.start_next(download_places(&self.platform));
                    self.remote.note(&format!("remote: {} {file}", if stopped { "stopped" } else { "was not downloading" }));
                    self.coming_stale = true;
                    changed = true;
                }
            }
        }
        // Once the Archive's list has been read.
        if self.asked_for.is_some() && !self.model.store.titles.is_empty() {
            let Some(file) = self.asked_for.take() else { return changed };
            let title = self.model.store.titles.iter().find(|title| title.file == file).cloned();
            let drive = self.model.store_volume().map(|volume| (volume.root.clone(), volume.name.clone()));
            let said = match (title, drive) {
                // A download of the user's own is never put behind one of these.
                _ if self.model.store.downloads().next().is_some() => "something else is downloading".to_string(),
                (None, _) => format!("not in the list: {file}"),
                (_, None) => "there is no drive to put games on".to_string(),
                (Some(title), Some((root, drive))) => {
                    self.model.store.enqueue(title, root, drive, false, None);
                    self.model.store.start_next(download_places(&self.platform));
                    self.coming_stale = true;
                    changed = true;
                    if self.model.store.active.is_some() { format!("began {file}") } else { "it waits to be signed in".to_string() }
                }
            };
            self.remote.note(&format!("remote: {said}"));
        }
        changed
    }

    /// Takes in what the threads getting games have said. True when the
    /// screen is to change.
    fn take_store(&mut self) -> bool {
        let mut changed = false;
        // Downloading takes more memory than anything else here: should it
        // ever run out, the log is to show it going.
        if self.model.store.active.is_some() && self.memory_noted.is_none_or(|at| at.elapsed() >= Duration::from_secs(10)) {
            self.memory_noted = Some(Instant::now());
            if let Some(memory) = self.platform.memory() {
                self.platform.note(&format!("memory: {memory}"));
            }
        }
        if let Some(trace) = crate::http::take_trace() {
            for line in trace.lines() {
                self.platform.note(line);
                self.remote.note(line);
            }
        }
        for event in self.model.store.poll() {
            changed = true;
            self.coming_stale = true;
            let home = self.platform.home_dir();
            match event {
                Event::Progress => {}
                Event::About(id, info) => self.art.details.put(id, info),
                Event::Note(name, note) => self.model.show(format!("{name}: {note}")),
                Event::Listed(took) => self.platform.note(&format!("archive: list of {} titles in {took} ms", self.model.store.titles.len())),
                Event::Checked(Ok(count), took) => self.platform.note(&format!("homebrew: {count} packages in {took} ms")),
                Event::Checked(Err(why), took) => self.platform.note(&format!("homebrew: nothing in {took} ms: {why}")),
                Event::SignedIn(account) => {
                    if let Err(error) = archive::save_account(&home, &account) {
                        self.platform.note(&format!("archive: sign-in not kept: {error}"));
                    }
                    self.platform.note("archive: signed in");
                    // What was offered is still there, to be accepted.
                    self.model.store.form = None;
                    self.model.show(format!("Signed in as {}", account.name));
                    // Nor does what waited for this wait any longer.
                    self.model.store.start_next(download_places(&self.platform));
                }
                Event::Done(title, Ok(path), seconds) => {
                    let speed = size_per_second(title.size, seconds);
                    self.platform.note(&format!("archive: {} installed at {} in {seconds} s{speed}", title.file, path.display()));
                    match &title.brew {
                        Some(package) => {
                            let record = homebrew::Installed { key: package.key.clone(), version: package.version.clone(), folder: path.clone() };
                            homebrew::mark_installed(&home, &record);
                            self.model.store.brew_installed.retain(|old| old.key != record.key);
                            self.model.store.brew_installed.push(record);
                            // The updates there were may have gone.
                            self.model.store.refresh();
                        }
                        None => {
                            archive::mark_installed(&home, &title.file, &path);
                            self.model.store.installed.push(title.file.to_string());
                        }
                    }
                    self.model.show(format!("{} is installed", title.name));
                    self.model.store.start_next(download_places(&self.platform));
                    if coming::category(&title).is_some() {
                        self.land(&title, &path);
                    } else if self.model.store.active.is_none() && !matches!(title.kind, Kind::AddOn | Kind::Update) {
                        self.rescan();
                    }
                    // An open store learns of what can now be played.
                    if self.model.overlays.iter().any(|overlay| matches!(overlay, Overlay::Store)) {
                        self.open_stock();
                    }
                }
                Event::Done(title, Err(why), _) => {
                    self.platform.note(&format!("archive: {} not got: {why}", title.file));
                    if why == archive::STOPPED {
                        self.model.show("Stopped");
                    } else {
                        self.model.show(format!("{} could not be got", title.name));
                    }
                    self.model.store.start_next(download_places(&self.platform));
                }
            }
        }
        changed
    }

    fn show_updates(&mut self, index: usize) {
        let Some(game) = self.model.games.get(index) else { return };
        let Some(title_id) = page::published(game) else { return };
        let Some(places) = self.update_places(title_id) else { return };
        let media_id = library::read_start(&game.path, formats::HEADER_BYTES).as_deref().and_then(formats::media_id);
        let held = updates::held(&places);
        // A list already had for this title is kept: XboxUnity turns away
        // those who ask again too soon.
        let known = self.model.updates.take().filter(|u| u.places.title_id == title_id).and_then(|u| u.offered).filter(Result::is_ok);
        self.asking = (known.is_none() && self.platform.online()).then(|| updates::ask(title_id, self.platform.worker())).flatten();
        let offered = known.or_else(|| self.asking.is_none().then(|| Err("no network".to_string())));
        let archived = if self.platform.online() { updates::archived(title_id, &game.name) } else { Vec::new() };
        self.model.updates = Some(TitleUpdates { places, media_id, held, offered, archived });
        self.model.overlays.push(Overlay::Menu { kind: MenuKind::Updates, selected: 1 });
    }

    fn use_update(&mut self, file: Option<String>) {
        let Some(shown) = &self.model.updates else { return };
        // One download lands before anything is moved about.
        if self.model.download.as_ref().is_some_and(|d| d.title_id == shown.places.title_id) {
            return;
        }
        self.platform.note(&format!("title update {:08X}: taking {}", shown.places.title_id, file.as_deref().unwrap_or("none")));
        self.deleting_update = false;
        self.changing_since = Instant::now();
        self.changing = updates::change(shown.places.clone(), file, self.platform.worker());
        if self.changing.is_some() {
            self.model.busy = Some("Changing the title update…".into());
        }
    }

    /// The drives as the FTP server names them.
    fn ftp_drives(&self) -> Vec<(String, PathBuf)> {
        self.model.volumes.iter().filter_map(|v| Some((ftp::drive_name(&v.name)?, v.root.clone()))).collect()
    }

    fn share_drives(&self) {
        if let Some(server) = &self.ftp {
            server.set_drives(self.ftp_drives());
        }
    }

    fn start_ftp(&mut self) {
        let address = self.platform.system_info().address.map(Ipv4Addr::from);
        let config = &self.model.config;
        match ftp::Server::start(config.ftp_port, &config.ftp_password, self.ftp_drives(), address, self.platform.worker()) {
            Ok(server) => {
                let port = server.port();
                self.platform.note(&format!("ftp: listening on port {port}"));
                self.model.ftp_at = Some(match address {
                    Some(address) => format!("{address} · port {port}"),
                    None => "No network".into(),
                });
                self.ftp = Some(server);
            }
            Err(error) => {
                self.platform.note(&format!("ftp: could not start: {error}"));
                self.model.show(format!("The FTP server could not start: {error}"));
            }
        }
    }

    fn set_ftp_password(&mut self, password: &str) {
        let password = password.trim();
        if password.is_empty() {
            self.model.show("The password cannot be empty");
            return;
        }
        self.model.config.ftp_password = password.to_string();
        if let Some(server) = &self.ftp {
            server.set_password(password);
        }
        self.save();
    }

    /// Whether leaving now would cut a transfer short, and says so if it would.
    fn holding_for_ftp(&mut self) -> bool {
        let busy = self.ftp.as_ref().is_some_and(ftp::Server::transferring);
        if busy {
            self.model.show("A file is being sent over FTP. Try again when it has finished");
        }
        busy
    }

    fn delete_update(&mut self, file: String) {
        let Some(shown) = &self.model.updates else { return };
        self.platform.note(&format!("title update {:08X}: deleting {file}", shown.places.title_id));
        self.changing = updates::remove(shown.places.clone(), file, self.platform.worker());
        self.deleting_update = true;
        self.changing_since = Instant::now();
        if self.changing.is_some() {
            self.model.busy = Some("Deleting the title update…".into());
        }
    }

    fn get_update(&mut self, at: usize) {
        if self.model.download.is_some() {
            self.model.show("Another update is still downloading");
            return;
        }
        let worker = self.platform.worker();
        let Some(shown) = &self.model.updates else { return };
        let fits = shown.to_get().1;
        let Some(Ok(offered)) = &shown.offered else { return };
        let Some(mut offer) = offered.get(at).cloned() else { return };
        offer.name = offered_name(&offer, fits);
        let stop = Arc::new(AtomicBool::new(false));
        let download = Download { title_id: shown.places.title_id, name: offer.name.clone(), got: 0, size: offer.size, stop: stop.clone() };
        // Its line, under those already here, is where to look.
        let line = HELD_LINE + shown.held.len();
        self.fetching_update = updates::download(shown.places.clone(), offer, stop, worker);
        if self.fetching_update.is_some() {
            self.model.download = Some(download);
            self.choose_line(line);
        }
    }

    fn get_archive_update(&mut self, at: usize) {
        if self.model.download.is_some() {
            self.model.show("Another update is still downloading");
            return;
        }
        let Some(account) = &self.model.store.account else {
            self.model.show("Sign in to the Internet Archive first: open the Marketplace and press Start");
            return;
        };
        let Some(shown) = &self.model.updates else { return };
        let Some((offer, item)) = shown.archived.get(at).and_then(|offer| Some((offer, offer.item.clone()?))) else { return };
        let title_id = shown.places.title_id;
        let wanted = archive::Update { item, file: offer.file.clone(), size: offer.size, name: offer.name.clone(), title_id, into: shown.places.store.clone() };
        let stop = Arc::new(AtomicBool::new(false));
        let download = Download { title_id, name: offer.name.clone(), got: 0, size: offer.size, stop: stop.clone() };
        let line = HELD_LINE + shown.held.len();
        self.platform.note(&format!("title update {title_id:08X}: getting {} from the Archive", wanted.file));
        self.archive_update = archive::start_update(wanted, account.credentials.clone(), download_places(&self.platform), stop);
        if self.archive_update.is_some() {
            self.model.download = Some(download);
            self.choose_line(line);
        }
    }

    /// The download of an update has ended: `got` is the file it left, or why
    /// there is none.
    fn update_arrived(&mut self, got: Result<String, String>) {
        let Some(download) = self.model.download.take() else { return };
        // The list may be another title's by now.
        let shown = self.model.updates.as_mut().filter(|u| u.places.title_id == download.title_id);
        if let Some(line) = shown.map(|shown| {
            shown.held = updates::held(&shown.places);
            let at = got.as_ref().ok().and_then(|file| shown.held.iter().position(|held| held.file == *file));
            at.map_or(HELD_LINE - 1, |at| HELD_LINE + at)
        }) {
            self.choose_line(line);
        }
        match got {
            Ok(_) => self.model.show(format!("Downloaded {}. Choose it to use it", download.name)),
            Err(why) if why == archive::STOPPED => self.model.show("Stopped"),
            Err(why) => {
                self.platform.note(&format!("title update not downloaded: {why}"));
                self.model.show(why);
            }
        }
    }

    /// Moves the choice in the list of updates, if it is open.
    fn choose_line(&mut self, line: usize) {
        if let Some(Overlay::Menu { kind: MenuKind::Updates, selected }) = self.model.overlays.last_mut() {
            *selected = line;
        }
    }

    /// Takes in what XboxUnity, the drives and the deleting have come back
    /// with. True when the screen changed.
    fn take_answers(&mut self) -> bool {
        let mut changed = false;
        if let Some(done) = self.deleting.as_ref().and_then(|done| done.try_recv().ok()) {
            self.deleting = None;
            self.model.busy = None;
            let said = done.unwrap_or_else(|why| why);
            self.platform.note(&said);
            self.model.show(said);
            self.rescan();
            changed = true;
        }
        if let Some(updates::Answer::Offered(offered)) = self.asking.as_ref().and_then(|answer| answer.try_recv().ok()) {
            self.asking = None;
            if let Err(why) = &offered {
                self.platform.note(&format!("title updates: {why}"));
            }
            // What is chosen stays so as XboxUnity's come in around it.
            let chosen = match self.model.overlays.last() {
                Some(Overlay::Menu { kind: MenuKind::Updates, selected }) => self.model.menu_items(&MenuKind::Updates).into_iter().nth(*selected).map(|line| line.label),
                _ => None,
            };
            if let Some(shown) = &mut self.model.updates {
                shown.offered = Some(offered);
            }
            if let Some(at) = chosen.and_then(|label| self.model.menu_items(&MenuKind::Updates).iter().position(|line| line.label == label)) {
                self.choose_line(at);
            }
            changed = true;
        }
        if let Some(updates::Answer::Changed(held, result)) = self.changing.as_ref().and_then(|answer| answer.try_recv().ok()) {
            self.changing = None;
            self.model.busy = None;
            let using = held.iter().any(|held| held.in_use);
            if let Some(shown) = &mut self.model.updates {
                shown.held = held;
            }
            match result {
                Ok(()) => {
                    self.platform.note(&format!("title update changed in {} ms", self.changing_since.elapsed().as_millis()));
                    if self.deleting_update {
                        // The line it was on is another's now.
                        self.choose_line(HELD_LINE - 1);
                        self.model.show("Title update deleted");
                    } else {
                        self.model.show(if using { "Update in use from the next start of the game" } else { "No update in use" });
                    }
                }
                Err(error) => {
                    self.platform.note(&format!("title update not changed: {error}"));
                    self.model.show(format!("Could not change the update: {error}"));
                }
            }
            changed = true;
        }
        while let Some(progress) = self.archive_update.as_ref().and_then(|progress| progress.try_recv().ok()) {
            match progress {
                archive::Progress::Downloading { done, .. } | archive::Progress::Alongside { done, .. } => {
                    changed = true;
                    if let Some(download) = &mut self.model.download {
                        download.got = done;
                    }
                }
                archive::Progress::Finished(got) => {
                    changed = true;
                    self.archive_update = None;
                    self.update_arrived(got.map(|path| path.file_name().map_or_else(String::new, |name| name.to_string_lossy().into_owned())));
                }
                _ => {}
            }
        }
        while let Some(answer) = self.fetching_update.as_ref().and_then(|answer| answer.try_recv().ok()) {
            changed = true;
            match answer {
                updates::Answer::Arrived(bytes) => {
                    if let Some(download) = &mut self.model.download {
                        download.got = bytes;
                    }
                }
                updates::Answer::Downloaded(got) => {
                    self.fetching_update = None;
                    self.update_arrived(got);
                }
                _ => {}
            }
        }
        changed
    }

    fn save(&mut self) {
        if self.model.config.save(&self.platform.home_dir()).is_err() {
            self.model.show("Settings could not be saved");
        }
    }

    /// Starts `path`, remembering it in the recent games as `key`.
    fn launch(&mut self, key: String, path: PathBuf, kind: LaunchKind) {
        if self.holding_for_ftp() {
            return;
        }
        // With cheats on it is asked first, so that they are never a surprise.
        if let Some(pending) = self.trainer_for(&key, &path, kind) {
            let selected = usize::from(pending.trouble.is_some());
            self.model.trainers.pending = Some(pending);
            self.model.overlays.push(Overlay::Menu { kind: MenuKind::TrainerStart, selected });
            return;
        }
        self.platform.arm_trainer(None);
        self.start(key, path, kind);
    }

    /// Starts it, with whatever has been armed.
    fn start(&mut self, key: String, path: PathBuf, kind: LaunchKind) {
        let previous = self.model.config.recent.clone();
        self.model.config.played(&key);
        self.save();
        // Returns only on failure, where the launch is not remembered.
        if let Err(error) = self.platform.launch(&path, kind) {
            self.platform.arm_trainer(None);
            self.model.config.recent = previous;
            self.save();
            self.model.show(error);
        }
    }

    /// Starts one disc of a game of several, seeing first that the game can
    /// be given the others.
    fn launch_disc(&mut self, index: usize, number: u8, ask: bool) {
        let Some(game) = self.model.games.get(index) else { return };
        let Some(disc) = game.discs.iter().find(|disc| disc.number == number) else { return };
        let (key, path, kind) = (game.key(), disc.path.clone(), game.kind);
        self.model.config.set_disc(&key, number);
        if self.platform.disc_swap() == Some(false) {
            match self.model.config.disc_swap {
                Some(true) => {
                    if !self.platform.enable_disc_swap() {
                        self.platform.note("disc swapping could not be turned on");
                    }
                }
                None if ask => {
                    self.model.overlays.push(Overlay::Menu { kind: MenuKind::Swap(index, number), selected: 0 });
                    return;
                }
                _ => {}
            }
        }
        self.model.overlays.clear();
        self.launch(key, path, kind);
    }

    fn set_tray(&mut self, open: bool) {
        match self.platform.set_tray(open) {
            Ok(()) => {
                self.model.tray_open = open;
                self.model.show(if open { "Disc tray opened" } else { "Disc tray closed" });
            }
            Err(error) => self.model.show(error),
        }
    }

    fn play_disc(&mut self) {
        // As the drive was last seen: what is known of it from the watcher.
        match (self.drive.clone(), self.model.disc_game().map(Game::key)) {
            (Some(disc), Some(key)) => {
                self.model.overlays.clear();
                self.launch(key, disc.path, disc.kind);
            }
            _ => self.model.show("No game disc in the drive"),
        }
    }

    pub fn perform(&mut self, action: Action) {
        self.coming_stale = true;
        let model = &mut self.model;
        let step = |v: &mut u8, count: usize| *v = (usize::from(*v) + 1).rem_euclid(count) as u8;
        let mut changed = false;
        let mut fetch = false;
        match action {
            // There is nothing to start yet: what there is, is its page.
            Action::Launch(index) if model.games.get(index).is_some_and(Game::is_awaited) => return self.perform(Action::Details(index)),
            Action::Launch(index) => {
                if let Some(game) = model.games.get(index) {
                    // Of several discs, one is chosen: the last is offered.
                    if game.discs.is_empty() {
                        let (key, path, kind) = (game.key(), game.path.clone(), game.kind);
                        model.overlays.clear();
                        self.launch(key, path, kind);
                    } else {
                        let last = model.config.disc_of(&game.key());
                        let selected = game.discs.iter().position(|disc| Some(disc.number) == last).unwrap_or(0);
                        model.overlays.push(Overlay::Menu { kind: MenuKind::Discs(index), selected });
                    }
                }
            }
            Action::LaunchDisc(index, number) => self.launch_disc(index, number, true),
            Action::AllowSwap(yes, index, number) => {
                model.config.disc_swap = Some(yes);
                self.save();
                self.launch_disc(index, number, false);
            }
            Action::NextDiscSwap => {
                model.config.disc_swap = match model.config.disc_swap {
                    None => Some(true),
                    Some(true) => Some(false),
                    Some(false) => None,
                };
                changed = true;
            }
            Action::ToggleFavourite(index) => {
                if let Some(game) = model.games.get(index) {
                    let key = game.key();
                    model.config.toggle_favourite(&key);
                    changed = true;
                }
            }
            Action::PlayDisc => self.play_disc(),
            Action::ToggleTray => {
                let open = !model.tray_open;
                self.set_tray(open);
            }
            Action::Menu(kind) => {
                let selected = self.first_line(&kind);
                self.model.overlays.push(Overlay::Menu { kind, selected });
            }
            Action::OpenStore => self.open_store(),
            Action::OpenStorePage(page) => self.open_store_page(page),
            Action::StoreSignOut => {
                archive::forget_account(&self.platform.home_dir());
                model.store.sign_out();
                model.show("Signed out");
            }
            Action::StoreStop => {
                model.store.stop_all();
                model.show("Stopping and deleting");
            }
            Action::CancelDownload(files) => {
                // It may have finished while this was being asked.
                let stopped = model.store.stop_these(&files);
                model.store.start_next(download_places(&self.platform));
                model.show(if stopped { "Download stopped" } else { "It has finished downloading" });
            }
            Action::HurryDownload(files) => {
                model.store.hurry(&files);
                model.store.start_next(download_places(&self.platform));
                let under_way = model.store.active.as_ref().is_some_and(|active| files.iter().any(|file| *file == active.title.file));
                model.show(if under_way { "Downloading" } else { "It is next to download" });
            }
            Action::StoreAddons(id) => {
                self.ready_store();
                self.model.store.tabbed = false;
                self.model.overlays.push(Overlay::Store);
                self.model.store.show_addons(id);
            }
            Action::StoreSignIn => {
                self.open_store_page(store::Page::Home);
                self.model.store.show_form();
            }
            Action::StepStoreDrive(by) => self.step_store_drive(by),
            Action::Details(index) => {
                if index < model.games.len() {
                    // The 2D list has no case to fly from.
                    let spin = model.config.game_list() != GameList::List;
                    model.overlays.push(Overlay::Page(Page::new(index, spin)));
                    // Whether the store has add-ons for it is to be known.
                    model.store.read_list(self.platform.worker());
                    self.look_for_trainer(index);
                }
            }
            Action::Eject => self.set_tray(true),
            Action::Rename(index) => {
                if let Some(game) = model.games.get(index) {
                    let naming = Naming { keys: Keyboard::new(&game.name), of: Typing::Name(game.key()) };
                    model.overlays.push(Overlay::Keyboard(naming));
                }
            }
            Action::Hide(index) => {
                if let Some(game) = model.games.get(index) {
                    let key = game.key();
                    model.config.set_hidden(&key, true);
                    model.show("Hidden. Bring it back under Settings, Library");
                    self.close_pages(0);
                    changed = true;
                }
            }
            Action::Unhide(key) => {
                model.config.set_hidden(&key, false);
                if model.config.hidden.is_empty() {
                    model.overlays.pop();
                }
                changed = true;
            }
            Action::Delete(index) => self.delete(index),
            Action::Updates(index) => self.show_updates(index),
            Action::Trainers(title_id) => self.show_trainers(title_id),
            Action::GetTrainer(at) => self.get_trainer(at),
            Action::ToggleCheat(at, cheat) => self.toggle_cheat(at, cheat),
            Action::CheatsOff(at) => self.cheats_off(at),
            Action::LoadIdle(at) => self.load_idle(at),
            Action::ToggleTrainerMenu => {
                self.model.config.trainer_menu = !self.model.config.trainer_menu;
                self.save();
            }
            Action::CheckUpdate => self.check_update(),
            Action::InstallUpdate => self.install_update(),
            Action::SkipUpdate => self.skip_update(),
            Action::ToggleUpdateCheck => self.toggle_update_check(),
            Action::HideMissing => {
                model.config.warn_missing = false;
                model.overlays.retain(|o| !matches!(o, Overlay::Menu { kind: MenuKind::Missing, .. }));
                changed = true;
            }
            Action::DeleteTrainer(at) => self.delete_trainer(at),
            Action::StartWithTrainer(with) => self.start_with_trainer(with),
            Action::TrainerUpdates => self.trainer_updates(),
            Action::ChooseCover(index) => self.show_covers(index),
            Action::UseUpdate(file) => self.use_update(file),
            Action::StepUpdateDrive(by) => self.step_update_drive(by),
            Action::DeleteUpdate(file) => self.delete_update(file),
            Action::ToggleFtp => {
                model.config.ftp = !model.config.ftp;
                if model.config.ftp {
                    self.start_ftp();
                } else {
                    self.ftp = None;
                    model.ftp_at = None;
                    self.platform.note("ftp: stopped");
                }
                changed = true;
            }
            Action::FtpPassword => {
                let naming = Naming { keys: Keyboard::exact(&model.config.ftp_password), of: Typing::FtpPassword };
                model.overlays.push(Overlay::Keyboard(naming));
            }
            Action::GetUpdate(at) => self.get_update(at),
            Action::GetArchiveUpdate(at) => self.get_archive_update(at),
            Action::StopUpdate => {
                if let Some(download) = &self.model.download {
                    download.stop.store(true, Ordering::Relaxed);
                }
            }
            Action::Nothing => {}
            Action::Files(dir) => {
                model.overlays.retain(|o| !matches!(o, Overlay::Menu { .. }));
                model.overlays.push(Overlay::Files(FileManager::new(dir, &model.volumes)));
            }
            Action::SystemInfo => {
                model.info = self.platform.system_info();
                model.volumes = self.platform.volumes();
                model.overlays.push(Overlay::SystemInfo);
                self.share_drives();
            }
            Action::SwitchTheme => {
                model.config.theme = model.config.theme.next();
                changed = true;
                if model.config.theme == ThemeKind::Prism {
                    self.prepare_screenshots();
                }
            }
            Action::NextAccent => {
                step(&mut model.config.accent, theme::ACCENTS);
                changed = true;
            }
            Action::NextSmoothing => {
                model.config.next_smoothing();
                changed = true;
            }
            Action::ToggleAvatar => {
                model.config.avatar ^= true;
                changed = true;
            }
            Action::SignIn => {
                if let Err(error) = self.platform.sign_in() {
                    model.show(error);
                }
            }
            Action::NextRest => {
                model.config.rest_after = match model.config.rest_after {
                    0 => 30,
                    30 => 60,
                    60 => 300,
                    _ => 0,
                };
                changed = true;
            }
            Action::ToggleClock => {
                model.config.clock_24h ^= true;
                changed = true;
            }
            Action::ToggleBoxes => {
                model.config.boxes = match model.config.boxes {
                    BoxStyle::Solid => BoxStyle::Flat,
                    BoxStyle::Flat => BoxStyle::Solid,
                };
                changed = true;
            }
            Action::StepGameList(by) => {
                model.config.step_game_list(by);
                changed = true;
            }
            Action::ToggleSounds => {
                model.config.sounds ^= true;
                changed = true;
            }
            Action::ToggleDownloads => {
                model.config.download_covers ^= true;
                changed = true;
                fetch = model.config.download_covers;
            }
            Action::Setup => self.open_setup(),
            Action::Rescan => {
                model.overlays.clear();
                model.show("Scanning drives…");
                // What could not be found before is looked for again.
                covers::forget_misses(&self.platform.home_dir().join("Covers"));
                self.rescan();
            }
            Action::PickFolder => model.overlays.push(Overlay::Files(FileManager::picker(&model.volumes))),
            Action::AddFolder(folder) => {
                let text = folder.to_string_lossy().into_owned();
                if model.volumes.iter().any(|v| v.root == folder) {
                    model.show("Choose a folder, not a whole drive");
                } else if model.config.scan.iter().any(|f| f.eq_ignore_ascii_case(&text)) {
                    model.show("That folder is already searched");
                } else if model.config.scan.len() >= FOLDER_LIMIT {
                    model.show("Remove a folder first");
                } else {
                    model.config.scan.push(text);
                    model.overlays.retain(|o| !matches!(o, Overlay::Files(_)));
                    model.show("Folder added. Scanning…");
                    changed = true;
                    self.rescan();
                }
            }
            Action::RemoveFolder(index) => {
                if index < model.config.scan.len() {
                    model.config.scan.remove(index);
                    // The list is shorter now.
                    if let Some(Overlay::Menu { selected, .. }) = model.overlays.last_mut() {
                        *selected = 0;
                    }
                    model.show("Folder removed. Scanning…");
                    changed = true;
                    self.rescan();
                }
            }
            Action::Exit(how) => {
                model.overlays.clear();
                if self.holding_for_ftp() {
                } else if let Err(error) = self.platform.exit(how) {
                    self.model.show(error);
                }
            }
            Action::Back => {
                model.overlays.pop();
            }
            Action::File(op) => self.file_op(op),
        }
        if changed {
            self.save();
        }
        if fetch {
            self.fetch_missing();
        }
    }

    fn file_op(&mut self, op: files::Op) {
        // Close the menu the operation came from.
        while matches!(self.model.overlays.last(), Some(Overlay::Menu { .. })) {
            self.model.overlays.pop();
        }
        if let files::Op::Launch(path, kind) = op {
            self.launch(path.to_string_lossy().into_owned(), path, kind);
            return;
        }
        let Some(Overlay::Files(manager)) = self.model.overlays.last_mut() else {
            return;
        };
        match manager.perform(op) {
            Ok(Some(job)) => self.model.overlays.push(Overlay::Copy(job)),
            Ok(None) => {}
            Err(error) => self.model.show(error),
        }
    }

    /// Where the controller is, to tell what a press did.
    fn place(&self) -> Place {
        let model = &self.model;
        let (channel, inside, card) = match model.config.theme {
            ThemeKind::Nxe => nxe::whereabouts(model),
            ThemeKind::Coverflow => coverflow::whereabouts(model),
            ThemeKind::Blades => blades::whereabouts(model),
            ThemeKind::Prism => prism::whereabouts(model),
        };
        let (selected, folder) = match model.overlays.last() {
            Some(Overlay::Menu { selected, .. }) => (*selected, None),
            Some(Overlay::Files(manager)) => (manager.cursor, manager.dir.clone()),
            Some(Overlay::Page(page)) => (page.at, None),
            Some(Overlay::Keyboard(naming)) => (naming.keys.row * 16 + naming.keys.column, None),
            Some(Overlay::Covers(picker)) => (picker.at, None),
            // The page too, so that going into one sounds as going into anything.
            Some(Overlay::Store) => (model.store.whereabouts(), None),
            _ => (0, None),
        };
        Place { overlays: model.overlays.len(), selected, folder, channel, inside, card }
    }

    /// Does what `button` does, with the sound that goes with it.
    fn press(&mut self, button: Button) {
        let before = self.place();
        let acted = self.act(button);
        let sound = sound::cue(self.model.config.theme, &before, &self.place(), button, acted);
        if let Some(sound) = sound.filter(|_| self.model.config.sounds) {
            self.platform.play(sound);
        }
    }

    /// True when the press asked for something to be done.
    fn act(&mut self, button: Button) -> bool {
        if self.model.busy.is_some() {
            return false;
        }
        if self.model.setup.as_ref().is_some_and(|setup| setup.shown) {
            // Its sounds are its own.
            self.setup_press(button);
            return false;
        }
        if let Some(Overlay::Keyboard(naming)) = self.model.overlays.last_mut() {
            let typed = naming.keys.press(button);
            if typed != Typed::More {
                let (of, text) = (naming.of.clone(), naming.keys.text.clone());
                self.model.overlays.pop();
                if typed == Typed::Done {
                    match of {
                        Typing::Name(game) => self.rename(&game, &text),
                        Typing::FtpPassword => self.set_ftp_password(&text),
                        Typing::StoreSearch => {
                            // Homebrew is looked through too.
                            if self.model.store.brew.is_empty() {
                                self.model.store.fetch_homebrew(self.platform.home_dir(), download_places(&self.platform));
                            }
                            self.model.store.search(&text);
                        }
                        Typing::StoreEmail => {
                            self.model.store.set_field(Field::Email, &text);
                            // On to the password, as it is what is wanted next.
                            if self.model.store.form.as_ref().is_some_and(|form| form.password.is_empty()) {
                                let naming = Naming { keys: Keyboard::secret(""), of: Typing::StorePassword };
                                self.model.overlays.push(Overlay::Keyboard(naming));
                            }
                        }
                        Typing::StorePassword => {
                            self.model.store.set_field(Field::Password, &text);
                            self.model.store.submit(self.platform.worker());
                        }
                    }
                }
            }
            return true;
        }
        if matches!(self.model.overlays.last(), Some(Overlay::Store)) {
            return self.store_press(button);
        }
        if let Some(Overlay::Covers(picker)) = self.model.overlays.last_mut() {
            match picker.press(button) {
                Press::Nothing => return false,
                Press::Close => drop(self.model.overlays.pop()),
                Press::Use => self.use_cover(),
                Press::Usual => self.usual_cover(),
            }
            return true;
        }
        if let Some(Overlay::Page(page)) = self.model.overlays.last() {
            let choices = page::choices(&self.model, page.game);
            let Some(Overlay::Page(page)) = self.model.overlays.last_mut() else { return false };
            page.at = page.at.min(choices.len().saturating_sub(1));
            let action = page.press(button, &choices);
            let acted = action.is_some();
            if let Some(action) = action {
                self.perform(action);
            }
            return acted;
        }
        let model = &mut self.model;
        let action = match model.overlays.last_mut() {
            Some(Overlay::Menu { kind, selected }) => {
                let (kind, mut at) = (kind.clone(), *selected);
                let items = model.menu_items(&kind);
                let count = items.len().max(1);
                let mut action = None;
                match button {
                    Button::Up | Button::Down => {
                        let step = if button == Button::Up { count - 1 } else { 1 };
                        for _ in 0..count {
                            at = (at + step) % count;
                            if !items.get(at).is_some_and(|item| item.note) {
                                break;
                            }
                        }
                    }
                    Button::A => action = items.get(at).map(|i| i.action.clone()),
                    // Values are also changed with left and right.
                    // Among a trainer's lines, only the cheats are.
                    Button::Left | Button::Right if matches!(kind, MenuKind::Trainers | MenuKind::Trainer(_) | MenuKind::TrainerStart) => {
                        action = items.get(at).map(|i| i.action.clone()).filter(|action| matches!(action, Action::ToggleCheat(..)));
                    }
                    // Among Flux's updates, only whether to look is a value.
                    Button::Left | Button::Right if kind == MenuKind::Update => {
                        action = items.get(at).map(|i| i.action.clone()).filter(|action| matches!(action, Action::ToggleUpdateCheck));
                    }
                    // Among the updates, only the drive is a value.
                    Button::Left | Button::Right if kind == MenuKind::Updates => {
                        let by = if button == Button::Left { -1 } else { 1 };
                        action = matches!(items.get(at), Some(MenuItem { action: Action::StepUpdateDrive(_), .. })).then_some(Action::StepUpdateDrive(by));
                    }
                    Button::Left | Button::Right => {
                        action = items.get(at).filter(|i| !i.value.is_empty()).map(|i| i.action.clone());
                        action = action.filter(|a| !matches!(a, Action::Menu(_) | Action::LaunchDisc(..)));
                        if button == Button::Left && matches!(action, Some(Action::StepGameList(_))) {
                            action = Some(Action::StepGameList(-1));
                        }
                    }
                    Button::B | Button::Start => action = Some(Action::Back),
                    Button::X if matches!(kind, MenuKind::Trainers | MenuKind::Trainer(_)) => {
                        let shown = match (&kind, items.get(at)) {
                            (MenuKind::Trainer(shown), _) => Some(*shown),
                            (_, Some(MenuItem { action: Action::Menu(MenuKind::Trainer(shown)), .. })) => Some(*shown),
                            _ => None,
                        };
                        if let Some(shown) = shown {
                            self.ask_delete_trainer(shown);
                        }
                        return true;
                    }
                    // Not while one is on its way: the list is being added to.
                    Button::X if model.download.is_none() => {
                        if let Some(MenuItem { action: Action::UseUpdate(Some(file)), .. }) = items.get(at) {
                            let question = "Delete this title update?".to_string();
                            let then = Box::new(Action::DeleteUpdate(file.clone()));
                            action = Some(Action::Menu(MenuKind::Confirm { question, action: then }));
                        }
                    }
                    _ => {}
                }
                if let Some(Overlay::Menu { selected, .. }) = model.overlays.last_mut() {
                    *selected = at;
                }
                // A choice in a question answers it.
                if matches!(kind, MenuKind::Confirm { .. }) && button == Button::A {
                    model.overlays.pop();
                    if action == Some(Action::Back) {
                        action = None;
                    }
                }
                action
            }
            Some(Overlay::Files(manager)) => manager.press(button),
            Some(Overlay::SystemInfo) => matches!(button, Button::A | Button::B | Button::Start).then_some(Action::Back),
            // Both are seen to above.
            Some(Overlay::Page(_) | Overlay::Keyboard(_) | Overlay::Covers(_) | Overlay::Store) => None,
            Some(Overlay::Copy(job)) => {
                if button == Button::B {
                    job.cancel();
                }
                None
            }
            None => {
                if button == Button::Start {
                    Some(Action::Menu(MenuKind::Start))
                } else {
                    match model.config.theme {
                        ThemeKind::Nxe => nxe::press(model, button),
                        ThemeKind::Coverflow => coverflow::press(model, button),
                        ThemeKind::Blades => blades::press(model, button),
                        ThemeKind::Prism => prism::press(model, button),
                    }
                }
            }
        };
        let acted = action.is_some();
        if let Some(action) = action {
            self.perform(action);
        }
        acted
    }

    /// Does a step of what starting up waits for: a drive scanned, or pictures
    /// taken in. No button is read and nothing moves, so that all of it is
    /// still to be seen once the splash has gone. There is more while
    /// [`Self::is_busy`], once [`Self::draw`] has asked for its pictures.
    pub fn load(&mut self, store: &mut dyn TextureStore) {
        self.scan_step(store);
        self.art.load_some(&self.model.games, store);
        self.update_avatar(store);
        self.time_loading();
    }

    /// Advances `dt` seconds with the controller in state `pad`.
    pub fn update(&mut self, pad: &PadState, dt: f32, store: &mut dyn TextureStore) -> Redraw {
        let presses = self.input.update(pad, dt);
        let mut redraw = Redraw::No;
        let was_resting = self.model.resting();
        self.model.idle = if presses.is_empty() { self.model.idle + dt } else { 0.0 };
        for button in presses {
            redraw = Redraw::Yes;
            self.press(button);
        }

        // One slow job a frame, so the pictures keep coming while it runs.
        if let Some(Overlay::Copy(job)) = self.model.overlays.last_mut() {
            redraw = Redraw::Yes;
            self.model.idle = 0.0;
            if let Some(result) = job.step() {
                self.model.overlays.pop();
                if let Some(Overlay::Files(manager)) = self.model.overlays.last_mut() {
                    manager.refresh();
                }
                self.model.show(result);
            }
        } else if self.load_card_art(store) {
            redraw = Redraw::Yes;
        } else if {
            self.scan_step(store) || self.art.load_some(&self.model.games, store)
        } {
            redraw = Redraw::Yes;
        }

        if self.update_avatar(store) {
            redraw = Redraw::Yes;
        }
        for line in self.ftp.iter().flat_map(ftp::Server::notes) {
            self.platform.note(&line);
        }
        if self.take_answers() | self.take_trainer() {
            redraw = Redraw::Yes;
        }
        // Said once a start, when the first setup is out of the way.
        if self.model.warn_missing && self.model.overlays.is_empty() && self.model.setup.is_none() {
            self.model.warn_missing = false;
            // With "OK" chosen.
            self.model.overlays.push(Overlay::Menu { kind: MenuKind::Missing, selected: 3 });
            redraw = Redraw::Yes;
        }
        for overlay in &mut self.model.overlays {
            if let Overlay::Page(page) = overlay
                && page.step(dt)
            {
                redraw = Redraw::Yes;
            }
        }
        self.model.overlays.retain(|o| !matches!(o, Overlay::Page(page) if page.gone()));
        if self.watch_disc(store) {
            redraw = Redraw::Yes;
        }
        if self.take_downloads(store) {
            redraw = Redraw::Yes;
        }
        if self.take_covers(store) {
            redraw = Redraw::Yes;
        }
        self.watch_market_tab();
        if self.take_store() {
            redraw = Redraw::Yes;
        }
        if self.follow_remote(dt) {
            redraw = Redraw::Yes;
        }
        if self.follow_upgrade(dt) {
            redraw = Redraw::Yes;
        }
        if self.follow_setup(dt) {
            redraw = Redraw::Yes;
        }
        if self.resume_downloads(dt) {
            self.coming_stale = true;
            redraw = Redraw::Yes;
        }
        if self.take_landings(store) | self.sync_coming(store) {
            redraw = Redraw::Yes;
        }
        self.time_loading();
        let saving = drive::backlog();
        if saving != std::mem::replace(&mut self.model.saving, saving) {
            redraw = Redraw::Yes;
        }

        self.profile_poll += dt;
        if self.profile_poll >= PROFILE_SECONDS {
            self.profile_poll = 0.0;
            if self.read_profile(store) {
                redraw = Redraw::Yes;
            }
        }

        self.poll += dt;
        if self.poll >= POLL_SECONDS {
            self.poll = 0.0;
            let clock = self.platform.local_time();
            if clock != self.model.clock {
                self.model.clock = clock;
                redraw = Redraw::Yes;
            }
            if !self.model.resting() {
                let info = self.platform.system_info();
                if info.temperatures != self.model.info.temperatures {
                    redraw = Redraw::Yes;
                }
                self.model.info = info;
            }
        }

        if let Some((_, left)) = &mut self.model.toast {
            *left -= dt;
            if *left <= 0.0 {
                self.model.toast = None;
                redraw = Redraw::Yes;
            }
        }

        let moving = nxe::step(&mut self.model, dt) | coverflow::step(&mut self.model, dt) | blades::step(&mut self.model, dt) | prism::step(&mut self.model, &mut self.art, dt) | self.model.disc_in.step(dt) | self.model.store.step(dt);
        if moving || self.art.is_loading() {
            redraw = Redraw::Yes;
        }
        // The picture changes back from rest.
        if was_resting != self.model.resting() {
            redraw = Redraw::Yes;
        }
        if self.animate_avatar(dt) {
            redraw = redraw.max(Redraw::Ambient);
        }
        redraw
    }

    /// Notes, the first few times, how long pictures took to load and the
    /// longest gap between frames while they did.
    fn time_loading(&mut self) {
        for line in self.art.take_notes().into_iter().chain(drive::take_notes()) {
            self.platform.note(&line);
        }
        if let Some((count, took)) = self.art.take_prepared() {
            self.platform.note(&format!("{count} pictures prepared in {took} ms"));
        }
        let now = Instant::now();
        if self.art.is_loading() {
            let loading = self.loading.get_or_insert(Loading { since: now, last: now, longest: Duration::ZERO, before: self.art.loaded() });
            loading.longest = loading.longest.max(now - loading.last);
            loading.last = now;
        } else if let Some(loading) = self.loading.take() {
            let count = self.art.loaded() - loading.before;
            if count > 0 && self.loads_noted < 5 {
                self.loads_noted += 1;
                let line = format!("{count} pictures loaded in {} ms, longest frame {} ms", loading.since.elapsed().as_millis(), loading.longest.as_millis());
                self.platform.note(&line);
            }
        }
    }

    /// Whether something is still being loaded in the background.
    pub fn busy(&self) -> bool {
        self.art.is_loading() || self.downloads.is_some() || (matches!(self.model.overlays.last(), Some(Overlay::Store)) && self.model.store.stock.busy())
    }

    /// Draws the screen into `list`, scaled to `width` by `height` pixels.
    pub fn draw(&mut self, list: &mut DrawList, width: u32, height: u32) {
        list.clear();
        self.art.begin_frame();
        // The avatar's picture is drawn before the frame that shows it. It
        // keeps what was drawn while the avatar is off the screen.
        if let Some(actor) = &mut self.actor
            && nxe::shows_avatar(&self.model)
        {
            actor.draw(list);
        }
        let mut canvas = Canvas::new(list, &self.assets);
        canvas.fit_screen(width as f32, height as f32);
        canvas.smoothed = self.smoothed;
        canvas.progress = theme::progress::Look::new(self.model.config.theme, self.model.config.accent, theme::colours(&self.model));
        let page = self.model.overlays.iter().find_map(|o| match o {
            Overlay::Page(page) => Some(page),
            _ => None,
        });
        // Setup and Get Games fill the screen, so what is under is not drawn.
        if let Some(setup) = self.model.setup.as_deref().filter(|setup| setup.shown) {
            theme::setup::draw(&mut canvas, &self.model, setup);
        } else if !self.model.overlays.iter().any(|o| matches!(o, Overlay::Store)) {
            // The case its page flies from is noted, and left out, as the
            // theme is drawn.
            canvas.focus = page.filter(|page| page.spin).map(|page| page.game);
            match self.model.config.theme {
                ThemeKind::Nxe => nxe::draw(&mut canvas, &mut self.art, &self.model),
                ThemeKind::Coverflow => coverflow::draw(&mut canvas, &mut self.art, &self.model),
                ThemeKind::Blades => blades::draw(&mut canvas, &mut self.art, &self.model),
                ThemeKind::Prism => prism::draw(&mut canvas, &mut self.art, &self.model),
            }
            canvas.focus = None;
            match page {
                Some(page) => theme::page::draw(&mut canvas, &mut self.art, &self.model, page),
                None => theme::draw_downloads(&mut canvas, &self.model),
            }
        }
        theme::draw_overlays(&mut canvas, &mut self.art, &self.model);
        self.aisle = canvas.aisle;
    }

    /// Puts setup on the screen: the one whose jobs are going, or a new one.
    fn open_setup(&mut self) {
        self.model.overlays.clear();
        match &mut self.model.setup {
            Some(setup) if setup.working() => setup.shown = true,
            _ => {
                let before = Some(self.model.config.old_default.clone()).filter(|before| !before.is_empty());
                let setup = Setup::new(self.platform.console_setup(), before);
                let found = format!("setup: DashLaunch {}, starts {:?}, Original Xbox {:?}, indie update {}", setup.console.dash_launch, setup.current, setup.xbox, setup.indie);
                self.platform.note(&found);
                self.model.setup = Some(Box::new(setup));
            }
        }
    }

    fn setup_press(&mut self, button: Button) {
        let Some(setup) = &mut self.model.setup else { return };
        let reply = setup.press(button);
        let sound = match reply {
            Reply::Nothing => None,
            Reply::Moved => Some(Sound::Focus),
            _ if button == Button::B => Some(Sound::Back),
            _ => Some(Sound::Select),
        };
        match reply {
            Reply::Start => {
                if let Some(before) = setup.begin(self.platform.home_dir().join(EMULATOR_BEFORE), self.platform.worker()) {
                    self.model.config.old_default = before;
                    self.save();
                }
            }
            Reply::Leave => {
                if setup.working() {
                    setup.shown = false;
                } else {
                    self.model.setup = None;
                }
                self.model.config.setup_done = true;
                self.save();
            }
            _ => {}
        }
        if let Some(sound) = sound.filter(|_| self.model.config.sounds) {
            self.platform.play(sound);
        }
    }

    /// Moves setup's screen and takes word of its jobs. True when there is
    /// something new to draw.
    fn follow_setup(&mut self, dt: f32) -> bool {
        let resting = self.model.resting();
        let Some(setup) = &mut self.model.setup else { return false };
        let working = setup.working();
        let mut changed = setup.listen();
        // What is arriving arrives even when all else is resting.
        if setup.shown && (!resting || setup.since < 3.0) {
            setup.step(dt);
            changed = true;
        }
        if working && !setup.working() {
            self.model.config.emulator_pending = setup.emulator_waits();
            self.model.starts_flux = setup::starts_flux(&setup.console);
            if !setup.shown {
                let good = !setup.tasks.iter().any(|task| matches!(task.state, setup::State::Failed(_)));
                self.model.setup = None;
                self.model.show(if good { "Setup finished" } else { "Setup could not finish: see Settings, Set up this console" });
            }
            self.save();
        }
        changed
    }

    /// True while drives, pictures or files are still being worked on.
    pub fn is_busy(&self) -> bool {
        self.model.scanning.is_some() || self.art.is_loading() || self.choosing.is_some() || self.model.busy.is_some() || matches!(self.model.overlays.last(), Some(Overlay::Copy(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn updates_from_both_sources_are_one_list() {
        let offer = |name: &str, version, media_id, item: Option<&str>| Offer { file: name.into(), name: name.into(), version, media_id, size: 1, url: String::new(), item: item.map(Into::into) };
        let archive = Some("title-updates");
        let mut updates = TitleUpdates {
            places: Places::new(&[], Path::new("hdd"), 7),
            media_id: Some(0xAA),
            held: Vec::new(),
            offered: Some(Ok(vec![offer("Unity 3", 3, 0xAA, None), offer("Unity 1", 1, 0xAA, None), offer("Unity 3 of another", 3, 0xBB, None)])),
            archived: vec![offer("Archive 4", 4, 0, archive), offer("Archive 3", 3, 0, archive), offer("Archive 2", 2, 0, archive), offer("Archive 2", 2, 0, Some("digital_part1")), offer("Archive 2 of another", 2, 0xBB, archive)],
        };
        let names = |updates: &TitleUpdates| updates.choices().iter().map(|(_, offer)| offer.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&updates), ["Archive 4", "Unity 3", "Archive 2", "Unity 1"]);
        // Each keeps its place in its own source's list.
        assert_eq!(updates.choices().iter().map(|&(at, _)| at).collect::<Vec<_>>(), [0, 0, 2, 1]);
        // With nothing from XboxUnity, the Archive's are all there is.
        updates.offered = None;
        assert_eq!(names(&updates), ["Archive 4", "Archive 3", "Archive 2", "Archive 2 of another"]);
    }
}
