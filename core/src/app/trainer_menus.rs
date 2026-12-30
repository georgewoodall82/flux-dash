//! The window of a game's trainers: what there is, which cheats are on, and
//! what is asked before a game with one is started.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;


use super::{Action, App, MenuItem, MenuKind, Model, Overlay, item};
use crate::assets::Icon;
use crate::formats;
use crate::library::{Category, Game, read_start};
use crate::page;
use crate::platform::{LaunchKind, Platform};
use crate::trainers::{self, Entry, Trouble};
use crate::updates;

/// The trainers of one title, while they are being looked at.
pub struct TitleTrainers {
    pub title_id: u32,
    /// What the game is called.
    pub name: String,
    /// The game on the console they are for, if it is here.
    pub key: Option<String>,
    /// The pressing of that game, and the number of the title update it has in
    /// use, 0 being none: where those can be told.
    pub media_id: Option<u32>,
    pub update: Option<u32>,
    pub entries: Vec<Entry>,
}

/// A game that is to start once it has been said whether with its trainer.
pub struct Pending {
    pub key: String,
    pub path: PathBuf,
    pub kind: LaunchKind,
    pub name: String,
    pub trainer: PathBuf,
    pub cheats: u32,
    /// The names of the cheats that are on.
    pub on: Vec<String>,
    /// What may keep it from working, in words.
    pub trouble: Option<String>,
    /// The game has title updates to choose from that might put that right.
    pub updates: bool,
}

/// What the app holds for trainers.
#[derive(Default)]
pub struct Trainers {
    pub shown: Option<TitleTrainers>,
    pub pending: Option<Pending>,
    /// Title ids with a trainer's file on the console.
    pub kept: Vec<u32>,
    /// The file being downloaded.
    pub fetching: Option<(u32, String)>,
    /// Whether the console can run one.
    pub runs: bool,
}

/// What a trouble is, as one line.
fn words(trouble: Trouble, wanted: &str) -> String {
    match trouble {
        Trouble::OtherCopy => "Made for another copy of this game".to_string(),
        Trouble::Update(0) => format!("Needs {wanted}: you have none"),
        Trouble::Update(have) => format!("Needs {wanted}: you have {have}"),
    }
}

impl Model {
    /// The title id trainers would know this game by.
    fn trainer_title(game: &Game) -> Option<u32> {
        page::published(game).filter(|_| game.category != Category::Originals)
    }

    /// Whether there is a trainer to be had for this game, or one here.
    pub fn has_trainers(&self, game: &Game) -> bool {
        Self::trainer_title(game).is_some_and(|id| self.trainers.kept.contains(&id) || !trainers::of(id).is_empty() && trainers::suits(id, &game.name))
    }

    /// How many cheats this game is to be started with, if it is to be started
    /// with a trainer.
    pub fn cheats_on(&self, game: &Game) -> Option<u32> {
        Self::trainer_title(game).filter(|&id| trainers::suits(id, &game.name)).and_then(|id| self.config.trainer_of(id)).map(|(_, cheats)| cheats.count_ones())
    }

    /// The bits on for the trainer in `file`, if it is the chosen one.
    fn chosen(&self, title_id: u32, file: &str) -> Option<u32> {
        self.config.trainer_of(title_id).filter(|(chosen, _)| chosen.eq_ignore_ascii_case(file)).map(|(_, cheats)| cheats)
    }

    /// The bits on for it: none unless it is the chosen one.
    fn bits(&self, title_id: u32, file: &str) -> u32 {
        self.chosen(title_id, file).unwrap_or(0)
    }

    fn fetching(&self, title_id: u32, file: &str) -> bool {
        self.trainers.fetching.as_ref().is_some_and(|(id, name)| *id == title_id && name == file)
    }

    pub(super) fn trainer_list(&self) -> Vec<MenuItem> {
        let Some(shown) = &self.trainers.shown else {
            return vec![item(Icon::Info, "No trainers", "", Action::Back)];
        };
        let mut items: Vec<MenuItem> = shown
            .entries
            .iter()
            .enumerate()
            .map(|(at, entry)| {
                let trainer = &entry.trainer;
                let on = self.bits(shown.title_id, &trainer.file).count_ones();
                let trouble = trainers::trouble(trainer, shown.media_id, shown.update);
                let value = if self.fetching(shown.title_id, &trainer.file) {
                    "Downloading…".to_string()
                } else if on > 0 {
                    format!("{on} on")
                } else if trouble == Some(Trouble::OtherCopy) {
                    "Another copy".to_string()
                } else {
                    let count = trainer.cheats.len();
                    let here = if entry.held.is_some() { "here  ·  " } else { "" };
                    format!("{here}{count} cheat{}", if count == 1 { "" } else { "s" })
                };
                let updates = match trainer.updates.as_slice() {
                    [] => String::new(),
                    [0] => "  ·  no update".to_string(),
                    several => format!("  ·  TU {}", several.iter().map(u32::to_string).collect::<Vec<_>>().join(", ")),
                };
                let name = if trainer.name.is_empty() { &trainer.file } else { &trainer.name };
                item(if on > 0 { Icon::Cheat } else { Icon::Gamepad }, &format!("{name}{updates}"), value, Action::Menu(MenuKind::Trainer(at)))
            })
            .collect();
        if items.is_empty() {
            items.push(item(Icon::Info, "There are none for this game", "", Action::Back));
        }
        items
    }

    pub(super) fn trainer_items(&self, at: usize) -> Vec<MenuItem> {
        let Some((shown, entry)) = self.trainers.shown.as_ref().and_then(|shown| Some((shown, shown.entries.get(at)?))) else {
            return vec![item(Icon::Info, "That trainer is gone", "", Action::Back)];
        };
        let trainer = &entry.trainer;
        let said = |label: &str, value: String| item(Icon::Info, label, value, Action::Nothing);
        let bits = self.bits(shown.title_id, &trainer.file);
        let mut items = Vec::new();
        if !self.trainers.runs {
            items.push(said("Trainers need DashLaunch, which is not running", String::new()));
        }
        if let Some(trouble) = trainers::trouble(trainer, shown.media_id, shown.update) {
            let mut line = said(&words(trouble, &trainer.updates_named()), String::new());
            if matches!(trouble, Trouble::Update(_)) && shown.key.is_some() {
                line.value = "Updates".to_string();
                line.action = Action::TrainerUpdates;
            }
            items.push(line);
        }
        if entry.held.is_none() {
            items.push(if self.fetching(shown.title_id, &trainer.file) {
                item(Icon::Clock, "Downloading…", "", Action::Nothing)
            } else {
                item(Icon::Refresh, "Download", format!("{} KB", trainer.size.div_ceil(1024)), Action::GetTrainer(at))
            });
        }
        items.extend(trainer.cheats.iter().enumerate().map(|(n, cheat)| {
            let on = bits & (1 << n) != 0;
            item(if on { Icon::Cheat } else { Icon::Ring }, cheat, if on { "On" } else { "Off" }, Action::ToggleCheat(at, n))
        }));
        if bits != 0 {
            items.push(item(Icon::Power, "Turn them all off", "", Action::CheatsOff(at)));
        } else {
            let loaded = self.chosen(shown.title_id, &trainer.file).is_some();
            items.push(item(Icon::Play, "Load it with every cheat off", if loaded { "Yes" } else { "No" }, Action::LoadIdle(at)));
        }
        items.push(item(Icon::Gear, "Trainer menu in the Guide", if self.config.trainer_menu { "On" } else { "Off" }, Action::ToggleTrainerMenu));
        if !trainer.about.is_empty() {
            items.push(said(&trainer.about, String::new()));
        }
        let by = if trainer.author.is_empty() { "Its maker is not named".to_string() } else { format!("By {}", trainer.author) };
        items.push(said(&by, format!("For {}", trainer.updates_named())));
        items
    }

    pub(super) fn trainer_start_items(&self) -> Vec<MenuItem> {
        let Some(pending) = &self.trainers.pending else {
            return vec![item(Icon::Info, "Nothing to start", "", Action::Back)];
        };
        let with = if pending.trouble.is_some() { "Try it with the trainer" } else { "Play with the trainer" };
        let mut items = vec![item(Icon::Cheat, with, "", Action::StartWithTrainer(true)), item(Icon::Play, "Play without it", "", Action::StartWithTrainer(false))];
        if self.config.trainer_menu {
            items.push(item(Icon::Info, "Cheats in the game", "Guide, then Trainer", Action::Nothing));
        }
        if pending.on.is_empty() {
            items.push(item(Icon::Info, "Every cheat starts off", "", Action::Nothing));
        }
        if let Some(trouble) = &pending.trouble {
            items.push(item(Icon::Info, trouble, "", Action::Nothing));
            if pending.updates {
                items.push(item(Icon::Refresh, "Choose a title update", "", Action::TrainerUpdates));
            }
        }
        items.extend(pending.on.iter().map(|cheat| item(Icon::Dot, cheat, "On", Action::Nothing)));
        items
    }

    pub(super) fn trainer_menu_title(&self, kind: &MenuKind) -> String {
        match (kind, &self.trainers.shown, &self.trainers.pending) {
            (MenuKind::TrainerStart, _, Some(pending)) => pending.name.clone(),
            (MenuKind::Trainer(at), Some(shown), _) => shown.entries.get(*at).map_or_else(String::new, |entry| entry.trainer.name.clone()),
            (_, Some(shown), _) => format!("Trainers  ·  {}", shown.name),
            _ => "Trainers".to_string(),
        }
    }
}

impl<P: Platform> App<P> {
    /// The number of the title update a title has in use, 0 for none; `None`
    /// where that cannot be told.
    fn update_in_use(&self, title_id: u32) -> Option<u32> {
        let places = self.update_places(title_id)?;
        let Some(held) = updates::held(&places).into_iter().find(|held| held.in_use) else { return Some(0) };
        let called = read_start(&held.at, 0x511).and_then(|start| trainers::package_name(&start));
        called.and_then(|name| trainers::update_number(&name)).or_else(|| trainers::update_number(&held.name))
    }

    /// Opens the trainers of a title: straight at the only one, where there is
    /// but one.
    pub(super) fn show_trainers(&mut self, title_id: u32) {
        let here = self.model.games.iter().find(|game| !game.is_awaited() && Model::trainer_title(game) == Some(title_id) && trainers::suits(title_id, &game.name));
        let key = here.map(Game::key);
        let media_id = here.and_then(|game| read_start(&game.path, formats::HEADER_BYTES)).as_deref().and_then(formats::media_id);
        let store_name = || Some(self.model.store.trained_name(title_id).to_string()).filter(|name| !name.is_empty());
        let name = here.map(|game| game.name.clone()).or_else(store_name).unwrap_or_default();
        let update = key.is_some().then(|| self.update_in_use(title_id)).flatten();
        let entries = trainers::entries(&self.platform.home_dir(), title_id);
        self.model.trainers.runs = self.platform.runs_trainers();
        self.platform.note(&format!("trainers {title_id:08X}: {} listed, title update in use {update:?}, media {media_id:08X?}", entries.len()));
        let only = entries.len() == 1;
        self.model.trainers.shown = Some(TitleTrainers { title_id, name, key, media_id, update, entries });
        let kind = if only { MenuKind::Trainer(0) } else { MenuKind::Trainers };
        let selected = self.first_line(&kind);
        self.model.overlays.push(Overlay::Menu { kind, selected });
    }

    /// Where a trainer's window starts: at what is to be done first.
    pub(super) fn first_line(&self, kind: &MenuKind) -> usize {
        match kind {
            MenuKind::Trainer(at) => self.model.trainer_items(*at).iter().position(|line| !matches!(line.action, Action::Nothing | Action::TrainerUpdates)).unwrap_or(0),
            _ => 0,
        }
    }

    /// Starts the download of a trainer of those shown.
    pub(super) fn get_trainer(&mut self, at: usize) {
        let Some(shown) = &self.model.trainers.shown else { return };
        let Some(entry) = shown.entries.get(at).filter(|entry| entry.held.is_none()) else { return };
        if self.model.trainers.fetching.is_some() {
            self.model.show("Another trainer is still downloading");
            return;
        }
        if !self.platform.online() {
            self.model.show("There is no network to download it over");
            return;
        }
        let (trainer, title_id) = (entry.trainer.clone(), shown.title_id);
        let file = trainer.file.clone();
        self.platform.note(&format!("trainer {title_id:08X}: getting {file}"));
        self.trainer_answer = trainers::fetch(self.platform.home_dir(), trainer, self.platform.worker());
        if self.trainer_answer.is_some() {
            self.model.trainers.fetching = Some((title_id, file));
        }
    }

    pub(super) fn toggle_cheat(&mut self, at: usize, cheat: usize) {
        let Some((shown, entry)) = self.model.trainers.shown.as_ref().and_then(|shown| Some((shown, shown.entries.get(at)?))) else { return };
        let (title_id, file, held) = (shown.title_id, entry.trainer.file.clone(), entry.held.is_some());
        let bits = self.model.bits(title_id, &file) ^ (1 << cheat);
        // A trainer that is not here comes with the first cheat turned on.
        if bits != 0 && !held && !self.model.fetching(title_id, &file) {
            self.get_trainer(at);
            if !self.model.fetching(title_id, &file) {
                return;
            }
        }
        // The line for turning them all off comes and goes under the cursor.
        self.keep_line(|app| {
            app.model.config.set_trainer(title_id, &file, bits);
            app.save();
        });
    }

    pub(super) fn cheats_off(&mut self, at: usize) {
        let Some((shown, entry)) = self.model.trainers.shown.as_ref().and_then(|shown| Some((shown, shown.entries.get(at)?))) else { return };
        let (title_id, file) = (shown.title_id, entry.trainer.file.clone());
        self.model.config.set_trainer(title_id, &file, 0);
        self.save();
    }

    /// Whether a trainer goes with its game though no cheat is on.
    pub(super) fn load_idle(&mut self, at: usize) {
        let Some((shown, entry)) = self.model.trainers.shown.as_ref().and_then(|shown| Some((shown, shown.entries.get(at)?))) else { return };
        let (title_id, file, held) = (shown.title_id, entry.trainer.file.clone(), entry.held.is_some());
        let loaded = self.model.chosen(title_id, &file).is_some();
        // As with a cheat: one that is not here comes when it is chosen.
        if !loaded && !held && !self.model.fetching(title_id, &file) {
            self.get_trainer(at);
            if !self.model.fetching(title_id, &file) {
                return;
            }
        }
        if loaded {
            self.model.config.set_trainer(title_id, &file, 0);
        } else {
            self.model.config.choose_trainer(title_id, &file, 0);
        }
        self.save();
    }

    /// Does `change`, keeping the cursor of a trainer's window on the line it
    /// was on.
    fn keep_line(&mut self, change: impl FnOnce(&mut Self)) {
        let line = |app: &Self| match app.model.overlays.last() {
            Some(Overlay::Menu { kind: kind @ (MenuKind::Trainers | MenuKind::Trainer(_)), selected }) => app.model.menu_items(kind).into_iter().nth(*selected).map(|line| (line.label, *selected)),
            _ => None,
        };
        let was = line(self);
        change(self);
        let Some((label, at)) = was else { return };
        let Some(Overlay::Menu { kind, .. }) = self.model.overlays.last() else { return };
        let items = self.model.menu_items(kind);
        let to = items.iter().position(|line| line.label == label).unwrap_or(at.min(items.len().saturating_sub(1)));
        if let Some(Overlay::Menu { selected, .. }) = self.model.overlays.last_mut() {
            *selected = to;
        }
    }

    /// The download of a trainer has ended.
    pub(super) fn take_trainer(&mut self) -> bool {
        let Some(got) = self.trainer_answer.as_ref().and_then(|answer| answer.try_recv().ok()) else { return false };
        self.trainer_answer = None;
        let Some((title_id, file)) = self.model.trainers.fetching.take() else { return false };
        self.keep_line(|app| match got {
            Ok(path) => {
                app.platform.note(&format!("trainer {title_id:08X}: {file} is here"));
                if !app.model.trainers.kept.contains(&title_id) {
                    app.model.trainers.kept.push(title_id);
                }
                let shown = app.model.trainers.shown.as_mut().filter(|shown| shown.title_id == title_id);
                if let Some(entry) = shown.and_then(|shown| shown.entries.iter_mut().find(|entry| entry.trainer.file == file)) {
                    entry.held = Some(path);
                }
                app.model.show("Trainer downloaded");
            }
            Err(why) => {
                app.platform.note(&format!("trainer {title_id:08X}: {file} did not come: {why}"));
                // What was turned on cannot be.
                if app.model.chosen(title_id, &file).is_some() {
                    app.model.config.set_trainer(title_id, &file, 0);
                    app.save();
                }
                app.model.show(why);
            }
        });
        true
    }

    /// Asks before a trainer's file is deleted.
    pub(super) fn ask_delete_trainer(&mut self, at: usize) {
        let held = self.model.trainers.shown.as_ref().and_then(|shown| shown.entries.get(at)).is_some_and(|entry| entry.held.is_some());
        if held {
            let question = "Delete this trainer?".to_string();
            self.model.overlays.push(Overlay::Menu { kind: MenuKind::Confirm { question, action: Box::new(Action::DeleteTrainer(at)) }, selected: 0 });
        }
    }

    pub(super) fn delete_trainer(&mut self, at: usize) {
        let home = self.platform.home_dir();
        let Some(shown) = &mut self.model.trainers.shown else { return };
        let Some(entry) = shown.entries.get_mut(at) else { return };
        let Some(path) = entry.held.clone() else { return };
        if let Err(error) = fs::remove_file(&path) {
            self.model.show(format!("Could not delete it: {error}"));
            return;
        }
        let (title_id, file) = (shown.title_id, entry.trainer.file.clone());
        entry.held = None;
        // One of the pack's can be had again; another is gone from the list.
        let gone = entry.trainer.source.is_none();
        if gone {
            shown.entries.remove(at);
            self.model.overlays.retain(|o| !matches!(o, Overlay::Menu { kind: MenuKind::Trainer(_), .. }));
        }
        if self.model.chosen(title_id, &file).is_some() {
            self.model.config.set_trainer(title_id, &file, 0);
            self.save();
        }
        self.model.trainers.kept = trainers::kept_titles(&home);
        self.model.show("Trainer deleted");
    }

    /// Notes a title whose folder has gained a trainer by other means, such as
    /// over FTP.
    pub(super) fn look_for_trainer(&mut self, index: usize) {
        let Some(id) = self.model.games.get(index).and_then(Model::trainer_title) else { return };
        let folder = trainers::folder(&self.platform.home_dir(), id);
        let has = fs::read_dir(folder).is_ok_and(|mut files| files.any(|file| file.is_ok_and(|file| file.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".xex"))));
        if has && !self.model.trainers.kept.contains(&id) {
            self.model.trainers.kept.push(id);
        }
    }

    /// What is to be asked before `path` starts, if its game has cheats on.
    pub(super) fn trainer_for(&mut self, key: &str, path: &std::path::Path, kind: LaunchKind) -> Option<Pending> {
        if !self.platform.runs_trainers() {
            return None;
        }
        let game = self.model.games.iter().find(|game| game.key() == key)?;
        let title_id = Model::trainer_title(game).filter(|&id| trainers::suits(id, &game.name))?;
        let (file, cheats) = self.model.config.trainer_of(title_id)?;
        let trainer = trainers::folder(&self.platform.home_dir(), title_id).join(file);
        if !trainer.is_file() {
            self.platform.note(&format!("trainer {title_id:08X}: {} is not there", trainer.display()));
            return None;
        }
        let known = trainers::of(title_id).iter().find(|known| known.file.eq_ignore_ascii_case(file)).cloned();
        let known = known.or_else(|| trainers::read(&fs::read(&trainer).ok()?))?;
        let on = known.cheats.iter().enumerate().filter(|&(n, _)| cheats & (1 << n) != 0).map(|(_, name)| name.clone()).collect();
        let name = game.name.clone();
        let media_id = read_start(&game.path, formats::HEADER_BYTES).as_deref().and_then(formats::media_id);
        let update = self.update_in_use(title_id);
        let trouble = trainers::trouble(&known, media_id, update);
        self.platform.note(&format!("trainer {title_id:08X}: cheats {cheats:08X} on, title update {update:?}, {trouble:?}"));
        Some(Pending {
            key: key.to_string(),
            path: path.to_path_buf(),
            kind,
            name,
            trainer,
            cheats,
            on,
            updates: matches!(trouble, Some(Trouble::Update(_))),
            trouble: trouble.map(|trouble| words(trouble, &known.updates_named())),
        })
    }

    /// The answer to whether to play with the trainer.
    pub(super) fn start_with_trainer(&mut self, with: bool) {
        let Some(pending) = self.model.trainers.pending.take() else { return };
        self.model.overlays.clear();
        self.platform.arm_trainer(with.then_some((pending.trainer, pending.cheats, self.model.config.trainer_menu)));
        self.start(pending.key, pending.path, pending.kind);
    }

    /// Goes to the title updates of the game whose trainer wants another.
    pub(super) fn trainer_updates(&mut self) {
        let asked = self.model.trainers.pending.take().map(|pending| pending.key);
        let key = asked.or_else(|| self.model.trainers.shown.as_ref().and_then(|shown| shown.key.clone()));
        let Some(index) = key.and_then(|key| self.model.games.iter().position(|game| game.key() == key)) else { return };
        self.model.overlays.retain(|o| !matches!(o, Overlay::Menu { .. }));
        self.show_updates(index);
    }
}

pub(super) type Answer = Receiver<Result<PathBuf, String>>;
