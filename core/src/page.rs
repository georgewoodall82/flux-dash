//! A game's own page: its case, what it is, and what can be done with it.
//!
//! Opening it spins the case out of wherever it was and across to the left,
//! and the words come in behind it.

use crate::app::{Action, MenuKind, Model};
use crate::art::Art;
use crate::assets::Icon;
use crate::coming::Stage;
use crate::details::Info;
use crate::input::Button;
use crate::launchbox;
use crate::library::{Category, DISC_VOLUME, Game};

/// Seconds the case takes to arrive; it leaves in half that.
const ARRIVES: f32 = 0.75;

#[derive(Debug)]
pub struct Page {
    /// The game, as a position among the games.
    pub game: usize,
    /// The button chosen.
    pub at: usize,
    /// From 0, not there, to 1, all there.
    pub t: f32,
    pub closing: bool,
    /// Whether its case flies from where it stood.
    pub spin: bool,
}

/// A button along the foot of the page.
pub struct Choice {
    pub icon: Icon,
    pub label: &'static str,
    pub action: Action,
}

/// Whether the store and XboxUnity know of this game: homebrew's title ids are
/// made up.
pub fn published(game: &Game) -> Option<u32> {
    game.title_id.filter(|&id| id != 0 && matches!(game.category, Category::Xbox360 | Category::Arcade | Category::Originals))
}

/// What LaunchBox has of this game. Homebrew is not looked up: a name of its
/// own may be a published game's.
pub fn theirs(game: &Game) -> Option<&'static launchbox::Game> {
    matches!(game.category, Category::Xbox360 | Category::Arcade).then(|| launchbox::game(game.title_id.filter(|&id| id != 0), &game.name)).flatten()
}

/// What is known of a game: what was fetched for its title id, with what that
/// leaves out as LaunchBox has it.
pub fn info(art: &mut Art, game: &Game) -> Info {
    let mut info = published(game).map(|id| art.details.get(id)).unwrap_or_default();
    if let Some(theirs) = theirs(game) {
        info.fill(theirs);
    }
    info
}

pub fn choices(model: &Model, index: usize) -> Vec<Choice> {
    let Some(game) = model.games.get(index) else {
        return Vec::new();
    };
    let only_disc = game.volume == DISC_VOLUME;
    let choice = |icon, label, action| Choice { icon, label, action };
    let star = || {
        let favourite = model.config.is_favourite(&game.key());
        choice(Icon::Star, if favourite { "Unfavourite" } else { "Favourite" }, Action::ToggleFavourite(index))
    };
    // What there is to do with a download: of a game not here, all there is.
    let mut fetching = Vec::new();
    if let Some(coming) = &game.coming {
        match coming.stage {
            Stage::Stopped => fetching.push(choice(Icon::Refresh, "Try Again", Action::HurryDownload(coming.files.clone()))),
            Stage::SignIn => fetching.push(choice(Icon::Person, "Sign In", Action::StoreSignIn)),
            Stage::Waiting(ahead) if ahead > 1 || model.store.active.is_none() => fetching.push(choice(Icon::Clock, "Download Next", Action::HurryDownload(coming.files.clone()))),
            _ => {}
        }
        let question = if coming.fraction > 0.0 { "Stop this download and delete what has come?" } else { "Stop this download?" };
        let label = if game.is_awaited() { "Stop" } else { "Stop Disc" };
        let action = Box::new(Action::CancelDownload(coming.files.clone()));
        fetching.push(choice(Icon::Trash, label, Action::Menu(MenuKind::Confirm { question: question.to_string(), action })));
        if game.is_awaited() {
            fetching.insert(fetching.len() - 1, star());
            if published(game).is_some() {
                fetching.insert(fetching.len() - 1, choice(Icon::Grid, "Cover", Action::ChooseCover(index)));
            }
            return fetching;
        }
    }
    let mut list = vec![choice(Icon::Play, "Play", Action::Launch(index))];
    if model.disc.is_some_and(|disc| disc.at == index) {
        list.push(choice(Icon::Eject, "Eject", Action::Eject));
    }
    list.push(star());
    list.push(choice(Icon::File, "Rename", Action::Rename(index)));
    if published(game).is_some() {
        list.push(choice(Icon::Grid, "Cover", Action::ChooseCover(index)));
    }
    // Updates are for this console's games.
    if published(game).is_some() && game.category != Category::Originals {
        list.push(choice(Icon::Refresh, "Updates", Action::Updates(index)));
    }
    if let Some(id) = published(game).filter(|_| model.has_trainers(game)) {
        list.push(choice(Icon::Cheat, "Trainers", Action::Trainers(id)));
    }
    // What adds to it, from the store.
    if let Some(id) = published(game).filter(|&id| game.category != Category::Originals && model.store.addons_of(id) > 0) {
        list.push(choice(Icon::Gamepad, "Add-ons", Action::StoreAddons(id)));
    }
    // Another of its discs is on its way to the same place, so that is to be
    // stopped before the game can go.
    if !fetching.is_empty() {
        list.extend(fetching);
    } else if !only_disc {
        list.push(choice(Icon::Ring, "Hide", Action::Hide(index)));
        let question = match game.discs.len() {
            0 => "Delete this game and its files?".to_string(),
            discs => format!("Delete all {discs} discs of this game?"),
        };
        let action = Box::new(Action::Delete(index));
        list.push(choice(Icon::Trash, "Delete", Action::Menu(MenuKind::Confirm { question, action })));
    }
    list
}

impl Page {
    /// A page for the game at `game`; `spin` is whether its case flies in.
    pub fn new(game: usize, spin: bool) -> Self {
        Self { game, at: 0, t: if spin { 0.0 } else { 1.0 }, closing: false, spin }
    }

    /// True when the press asked for the action given.
    pub fn press(&mut self, button: Button, choices: &[Choice]) -> Option<Action> {
        if self.closing {
            return None;
        }
        let count = choices.len().max(1);
        match button {
            Button::Left => self.at = (self.at + count - 1) % count,
            Button::Right => self.at = (self.at + 1) % count,
            Button::A => return choices.get(self.at).map(|choice| choice.action.clone()),
            // Pressed again on the page, Y goes on to the game's trainers.
            Button::Y => match choices.iter().find(|choice| matches!(choice.action, Action::Trainers(_))) {
                Some(trainers) => return Some(trainers.action.clone()),
                None => self.closing = true,
            },
            Button::B => self.closing = true,
            _ => {}
        }
        None
    }

    /// Moves the page on by `dt` seconds. True while it is moving.
    pub fn step(&mut self, dt: f32) -> bool {
        // With no case to fly, it is there or not.
        if !self.spin && self.closing {
            self.t = 0.0;
            return true;
        }
        let before = self.t;
        self.t = if self.closing { self.t - dt / (ARRIVES / 2.0) } else { self.t + dt / ARRIVES }.clamp(0.0, 1.0);
        self.t != before
    }

    /// Whether it has finished leaving.
    pub fn gone(&self) -> bool {
        self.closing && self.t <= 0.0
    }
}
