//! The dashboard: what it knows, what the buttons do, what is on screen.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use xbox360_draw::draw::{DrawList, TextureId};
use xbox360_draw::texture::TextureStore;

use crate::art::{Art, Picture};
use crate::assets::{Assets, Icon};
use crate::canvas::Canvas;
use crate::card_art::CardArt;
use crate::config::{BoxStyle, Config, ThemeKind};
use crate::covers::{self, Downloader};
use crate::files::{self, FileManager};
use crate::input::{Button, Input, PadState};
use crate::library::{Category, Game, Scanner};
use crate::avatar::Actor;
use crate::platform::{Exit, LaunchKind, Platform, Profile, SystemInfo, Volume};
use crate::theme::{self, coverflow, nxe};
use crate::sound::{self, Place};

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

#[derive(Clone, Debug, PartialEq)]
pub enum MenuKind {
    Start,
    Settings,
    Appearance,
    Library,
    Power,
    Game(usize),
    File(PathBuf),
    Confirm { question: String, action: Box<Action> },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Launch(usize),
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
    /// Opens the folder picker.
    PickFolder,
    AddFolder(PathBuf),
    RemoveFolder(usize),
    Exit(Exit),
    Back,
    File(files::Op),
}

#[derive(Clone, Debug)]
pub struct MenuItem {
    pub label: String,
    pub value: String,
    pub icon: Icon,
    pub action: Action,
}

fn item(icon: Icon, label: &str, value: impl Into<String>, action: Action) -> MenuItem {
    MenuItem { label: label.into(), value: value.into(), icon, action }
}

pub enum Overlay {
    Menu { kind: MenuKind, selected: usize },
    Files(FileManager),
    SystemInfo,
    Copy(files::CopyJob),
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

pub struct Model {
    pub config: Config,
    pub games: Vec<Game>,
    pub volumes: Vec<Volume>,
    pub nxe: nxe::State,
    pub flow: coverflow::State,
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
}

impl Model {
    /// Indices into `games`, in the order they are shown.
    pub fn games_in(&self, filter: Filter) -> Vec<usize> {
        let by_key = |keys: &[String]| -> Vec<usize> {
            keys.iter().filter_map(|key| self.games.iter().position(|g| &g.key() == key)).collect()
        };
        match filter {
            Filter::All => (0..self.games.len()).collect(),
            Filter::Favourites => (0..self.games.len()).filter(|&i| self.config.is_favourite(&self.games[i].key())).collect(),
            Filter::Recent => by_key(&self.config.recent),
            Filter::Category(category) => (0..self.games.len()).filter(|&i| self.games[i].category == category).collect(),
        }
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
                item(Icon::Disc, "Play Disc", "", Action::PlayDisc),
                item(Icon::Eject, tray, "", Action::ToggleTray),
                item(Icon::Folder, "File Manager", "", Action::Files(None)),
                item(Icon::Gear, "Settings", "", Action::Menu(MenuKind::Settings)),
                item(Icon::Info, "System Information", "", Action::SystemInfo),
                item(Icon::Power, "Power", "", Action::Menu(MenuKind::Power)),
            ],
            MenuKind::Settings => vec![
                item(Icon::Palette, "Appearance", "", Action::Menu(MenuKind::Appearance)),
                item(Icon::Grid, "Library", format!("{} games", self.games.len()), Action::Menu(MenuKind::Library)),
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
                items.push(item(Icon::Disc, "Download covers", downloads, Action::ToggleDownloads));
                items.push(item(Icon::Refresh, "Scan drives again", "", Action::Rescan));
                items
            }
            MenuKind::Power => vec![
                item(Icon::Home, "Xbox Dashboard", "", Action::Exit(Exit::XboxDashboard)),
                item(Icon::Refresh, "Restart console", "", Action::Exit(Exit::Restart)),
                item(Icon::Power, "Turn off console", "", Action::Exit(Exit::PowerOff)),
            ],
            MenuKind::Game(index) => {
                let favourite = self.games.get(*index).is_some_and(|g| self.config.is_favourite(&g.key()));
                let folder = self.games.get(*index).and_then(|g| g.path.parent()).map(PathBuf::from);
                vec![
                    item(Icon::Play, "Play", "", Action::Launch(*index)),
                    item(
                        Icon::Star,
                        if favourite { "Remove from Favourites" } else { "Add to Favourites" },
                        "",
                        Action::ToggleFavourite(*index),
                    ),
                    item(Icon::Folder, "Show files", "", Action::Files(folder)),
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
            MenuKind::Confirm { action, .. } => vec![
                item(Icon::Refresh, "Cancel", "", Action::Back),
                item(Icon::Play, "Yes", "", (**action).clone()),
            ],
        }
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
            MenuKind::Settings => "Settings".into(),
            MenuKind::Appearance => "Appearance".into(),
            MenuKind::Library => "Library".into(),
            MenuKind::Power => "Power".into(),
            MenuKind::Game(index) => self.games.get(*index).map(|g| g.name.clone()).unwrap_or_default(),
            MenuKind::File(path) => path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into()),
            MenuKind::Confirm { question, .. } => question.clone(),
        }
    }

    pub fn show(&mut self, message: impl Into<String>) {
        self.toast = Some((message.into(), TOAST_SECONDS));
    }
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

pub struct App<P: Platform> {
    /// Set where the renderer smooths edges itself.
    pub smoothed: bool,
    pub platform: P,
    pub model: Model,
    pub assets: Assets,
    art: Art,
    /// The pictures being loaded now, timed to show whether it slows frames.
    loading: Option<Loading>,
    loads_noted: u8,
    /// Covers being fetched.
    downloads: Option<Downloader>,
    input: Input,
    /// Which set of card pictures is loaded: the grey one or not.
    card_art_grey: Option<bool>,
    /// The avatar is still to be asked for.
    avatar_wanted: bool,
    /// The avatar on show.
    actor: Option<Actor>,
    poll: f32,
    profile_poll: f32,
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
        };
        let art = Art::new(platform.loaders(), platform.home_dir().join("Cache"));
        let mut app = Self { smoothed: false, platform, model, assets: Assets::new(store), art, downloads: None, loading: None, loads_noted: 0, input: Input::default(), card_art_grey: None, avatar_wanted: true, actor: None, poll: 0.0, profile_poll: 0.0 };
        app.rescan();
        app.read_profile(store);
        app.load_card_art(store);
        app.platform.load_sounds(sound::load(&home.join("sounds")));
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
            // Menus that name games by position are stale now.
            self.model.overlays.retain(|o| !matches!(o, Overlay::Menu { kind: MenuKind::Game(_), .. }));
            self.fetch_covers();
        }
        true
    }

    /// Starts fetching the covers that games are missing.
    fn fetch_covers(&mut self) {
        if self.downloads.is_some() || self.model.scanning.is_some() || !self.model.config.download_covers || !self.platform.online() {
            return;
        }
        let dir = self.platform.home_dir().join("Covers");
        let mut ids: Vec<u32> = Vec::new();
        for game in &self.model.games {
            let Some(id) = game.title_id.filter(|&id| id != 0) else { continue };
            // Homebrew carries made-up ids, which would find other games.
            if !matches!(game.category, Category::Xbox360 | Category::Arcade | Category::Originals) || ids.contains(&id) {
                continue;
            }
            // A cover the user put there is left alone.
            let fetched = game.cover.as_deref().is_some_and(|path| path.starts_with(&dir));
            if (game.cover.is_none() || fetched) && covers::wanted(&dir, id, game.cover.is_some()) {
                ids.push(id);
            }
        }
        if !ids.is_empty() {
            self.platform.note(&format!("looking for {} covers", ids.len()));
            self.downloads = Downloader::start(dir, ids, self.platform.worker());
        }
    }

    /// Takes in what the fetching has done. True when the screen changed.
    fn take_covers(&mut self, store: &mut dyn TextureStore) -> bool {
        let Some(downloads) = &mut self.downloads else {
            return false;
        };
        let Some(event) = downloads.poll() else {
            return false;
        };
        match event {
            covers::Event::Saved { title_id, path } => {
                for game in self.model.games.iter_mut().filter(|game| game.title_id == Some(title_id)) {
                    let replaceable = game.cover.as_ref().is_none_or(|old| old.parent() == path.parent());
                    if replaceable {
                        game.cover = Some(path.clone());
                        self.art.forget(&game.key(), store);
                        self.art.prepare_cover(game.key(), path.clone());
                    }
                }
                true
            }
            covers::Event::Note(line) => {
                self.platform.note(&line);
                false
            }
            covers::Event::Done { saved, offline } => {
                self.downloads = None;
                if offline {
                    self.platform.note("covers: nothing answered; trying again at the next scan");
                    self.model.show("Covers could not be downloaded");
                } else if saved > 0 {
                    self.model.show(format!("Downloaded {saved} {}", if saved == 1 { "cover" } else { "covers" }));
                }
                true
            }
        }
    }

    fn save(&mut self) {
        if self.model.config.save(&self.platform.home_dir()).is_err() {
            self.model.show("Settings could not be saved");
        }
    }

    fn launch(&mut self, path: PathBuf, kind: LaunchKind) {
        let key = path.to_string_lossy().into_owned();
        let previous = self.model.config.recent.clone();
        self.model.config.played(&key);
        self.save();
        // Returns only on failure, where the launch is not remembered.
        if let Err(error) = self.platform.launch(&path, kind) {
            self.model.config.recent = previous;
            self.save();
            self.model.show(error);
        }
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
        let found = self.platform.disc_root().and_then(|root| {
            let entries = crate::library::list(&root).ok()?;
            let named = |name: &str| entries.iter().find(|(n, ..)| n.eq_ignore_ascii_case(name)).map(|e| e.1.clone());
            named("default.xex")
                .map(|p| (p, LaunchKind::Xex))
                .or_else(|| named("default.xbe").map(|p| (p, LaunchKind::Xbe)))
        });
        match found {
            Some((path, kind)) => {
                if let Err(error) = self.platform.launch(&path, kind) {
                    self.model.show(error);
                }
            }
            None => self.model.show("No game disc in the drive"),
        }
    }

    pub fn perform(&mut self, action: Action) {
        let model = &mut self.model;
        let step = |v: &mut u8, count: usize| *v = (usize::from(*v) + 1).rem_euclid(count) as u8;
        let mut changed = false;
        let mut fetch = false;
        match action {
            Action::Launch(index) => {
                if let Some(game) = model.games.get(index) {
                    let (path, kind) = (game.path.clone(), game.kind);
                    model.overlays.clear();
                    self.launch(path, kind);
                }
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
            Action::Menu(kind) => model.overlays.push(Overlay::Menu { kind, selected: 0 }),
            Action::Files(dir) => {
                model.overlays.retain(|o| !matches!(o, Overlay::Menu { .. }));
                model.overlays.push(Overlay::Files(FileManager::new(dir, &model.volumes)));
            }
            Action::SystemInfo => {
                model.info = self.platform.system_info();
                model.volumes = self.platform.volumes();
                model.overlays.push(Overlay::SystemInfo);
            }
            Action::SwitchTheme => {
                model.config.theme = model.config.theme.next();
                changed = true;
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
                if let Err(error) = self.platform.exit(how) {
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
            self.fetch_covers();
        }
    }

    fn file_op(&mut self, op: files::Op) {
        // Close the menu the operation came from.
        while matches!(self.model.overlays.last(), Some(Overlay::Menu { .. })) {
            self.model.overlays.pop();
        }
        if let files::Op::Launch(path, kind) = op {
            self.launch(path, kind);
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
        };
        let (selected, folder) = match model.overlays.last() {
            Some(Overlay::Menu { selected, .. }) => (*selected, None),
            Some(Overlay::Files(manager)) => (manager.cursor, manager.dir.clone()),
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
        let model = &mut self.model;
        let action = match model.overlays.last_mut() {
            Some(Overlay::Menu { kind, selected }) => {
                let (kind, mut at) = (kind.clone(), *selected);
                let items = model.menu_items(&kind);
                let count = items.len().max(1);
                let mut action = None;
                match button {
                    Button::Up => at = (at + count - 1) % count,
                    Button::Down => at = (at + 1) % count,
                    Button::A => action = items.get(at).map(|i| i.action.clone()),
                    // Values are also changed with left and right.
                    Button::Left | Button::Right => {
                        action = items.get(at).filter(|i| !i.value.is_empty()).map(|i| i.action.clone());
                        action = action.filter(|a| !matches!(a, Action::Menu(_)));
                        if button == Button::Left && matches!(action, Some(Action::StepGameList(_))) {
                            action = Some(Action::StepGameList(-1));
                        }
                    }
                    Button::B | Button::Start => action = Some(Action::Back),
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
        } else if self.scan_step(store) || self.art.load_some(&self.model.games, store) {
            redraw = Redraw::Yes;
        }

        if self.update_avatar(store) {
            redraw = Redraw::Yes;
        }
        if self.take_covers(store) {
            redraw = Redraw::Yes;
        }
        self.time_loading();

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

        let moving = nxe::step(&mut self.model, dt) | coverflow::step(&mut self.model, dt);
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
        if let Some((count, took)) = self.art.take_prepared() {
            self.platform.note(&format!("{count} covers prepared in {took} ms"));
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
        self.art.is_loading() || self.downloads.is_some()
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
        match self.model.config.theme {
            ThemeKind::Nxe => nxe::draw(&mut canvas, &mut self.art, &self.model),
            ThemeKind::Coverflow => coverflow::draw(&mut canvas, &mut self.art, &self.model),
        }
        theme::draw_overlays(&mut canvas, &self.model);
    }

    /// True while drives, pictures or files are still being worked on.
    pub fn is_busy(&self) -> bool {
        self.model.scanning.is_some() || self.art.is_loading() || matches!(self.model.overlays.last(), Some(Overlay::Copy(_)))
    }
}
