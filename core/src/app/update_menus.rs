//! Flux's own updates, from the user's side: the look at GitHub at each start,
//! the window that offers a newer version, and carrying the update out.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use super::{Action, App, MenuItem, MenuKind, Model, Overlay, item};
use crate::archive::STACK;
use crate::assets::Icon;
use crate::platform::{LaunchKind, Platform};
use crate::upgrade::{self, Release};

/// Seconds after the start before GitHub is asked, so that the dashboard is
/// up and the network with it.
const FIRST_LOOK: f32 = 10.0;

/// An update being fetched and put in place.
pub struct Fetching {
    pub tag: String,
    pub size: u64,
    done: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    answer: Receiver<Result<(), String>>,
    /// Put in place: the dashboard is about to start anew.
    finished: bool,
}

/// What the app holds of updates.
pub struct Upgrade {
    /// Seconds until the first look, if one is to be made.
    first: Option<f32>,
    looking: Option<Receiver<Result<Option<Release>, String>>>,
    /// The look was asked for by the user, so its answer is always said.
    asked: bool,
    /// A newer release, if the last look found one.
    pub found: Option<Release>,
    /// What the last look came to, when it found nothing.
    pub said: Option<String>,
    /// The window has been shown for this release already.
    offered: bool,
    pub fetching: Option<Fetching>,
}

impl Default for Upgrade {
    fn default() -> Self {
        Upgrade { first: Some(FIRST_LOOK), looking: None, asked: false, found: None, said: None, offered: false, fetching: None }
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / 1e6)
}

impl Model {
    pub fn flux_update_items(&self) -> Vec<MenuItem> {
        let upgrade = &self.upgrade;
        if let Some(fetching) = &upgrade.fetching {
            let done = fetching.done.load(Ordering::Relaxed);
            let state = if fetching.finished { "Restarting".to_string() } else { format!("{}%", done * 100 / fetching.size.max(1)) };
            let mut items = vec![item(Icon::Refresh, &format!("Getting Flux {}", fetching.tag), state, Action::Nothing)];
            if !fetching.finished {
                items.push(item(Icon::Info, "B stops it", "", Action::Nothing));
            }
            return items;
        }
        if let Some(release) = &upgrade.found {
            let mut items = vec![
                item(Icon::Refresh, "Update and restart", megabytes(release.size), Action::InstallUpdate),
                item(Icon::Clock, "Not now", "", Action::Back),
                item(Icon::Ring, "Skip this version", "", Action::SkipUpdate),
            ];
            if self.store.active.is_some() {
                items.push(item(Icon::Info, "The download carries on afterwards", "", Action::Nothing));
            }
            items.extend(release.notes.iter().map(|line| item(Icon::Dot, line, "", Action::Nothing)));
            return items;
        }
        let checking = upgrade.looking.is_some();
        vec![
            item(Icon::Info, &format!("Flux {}", upgrade::VERSION), upgrade.said.clone().unwrap_or_default(), Action::Nothing),
            item(Icon::Refresh, "Check for updates", if checking { "Checking" } else { "" }, Action::CheckUpdate),
            item(Icon::Network, "Check at start", if self.config.update_check { "On" } else { "Off" }, Action::ToggleUpdateCheck),
        ]
    }

    pub fn update_title(&self) -> String {
        match (&self.upgrade.fetching, &self.upgrade.found) {
            (Some(_), _) => "Updating Flux".into(),
            (None, Some(release)) => format!("Flux {} is out", release.tag.trim_start_matches('v')),
            _ => "Flux updates".into(),
        }
    }

    /// What Settings says of updates.
    pub fn update_value(&self) -> String {
        self.upgrade.found.as_ref().map_or_else(|| format!("v{}", upgrade::VERSION), |release| format!("{} is out", release.tag))
    }
}

impl<P: Platform> App<P> {
    /// Asks GitHub, in the background.
    fn look_for_update(&mut self, by_hand: bool) {
        if self.model.upgrade.looking.is_some() || self.model.upgrade.fetching.is_some() {
            return;
        }
        if !self.platform.online() {
            if by_hand {
                self.model.show("Not online");
            }
            return;
        }
        let (send, answer) = mpsc::channel();
        let (worker, token) = (self.platform.worker(), self.model.config.update_token.clone());
        let started = std::thread::Builder::new().stack_size(STACK).spawn(move || {
            worker();
            let _ = send.send(upgrade::check(upgrade::API, upgrade::REPOSITORY, &token));
        });
        if started.is_ok() {
            self.model.upgrade.looking = Some(answer);
            self.model.upgrade.asked = by_hand;
        }
    }

    pub(super) fn check_update(&mut self) {
        self.model.upgrade.said = None;
        self.look_for_update(true);
    }

    pub(super) fn toggle_update_check(&mut self) {
        self.model.config.update_check = !self.model.config.update_check;
        self.save();
    }

    pub(super) fn skip_update(&mut self) {
        if let Some(release) = self.model.upgrade.found.take() {
            self.model.config.update_skip = release.tag;
            self.save();
        }
        self.model.overlays.pop();
    }

    pub(super) fn install_update(&mut self) {
        let Some(release) = self.model.upgrade.found.clone() else { return };
        if self.model.upgrade.fetching.is_some() {
            return;
        }
        let home = self.platform.home_dir();
        let (done, stop, token) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(false)), self.model.config.update_token.clone());
        let (send, answer) = mpsc::channel();
        let (theirs, halt, worker, size, tag) = (done.clone(), stop.clone(), self.platform.worker(), release.size, release.tag.clone());
        let started = std::thread::Builder::new().stack_size(STACK).spawn(move || {
            worker();
            upgrade::tidy(&home);
            let result = upgrade::download(&release, upgrade::API, &token, &home, &halt, &mut |n| theirs.store(n, Ordering::Relaxed)).and_then(|_| upgrade::install(&home));
            let _ = send.send(result);
        });
        if started.is_err() {
            self.model.show("Could not start the update");
            return;
        }
        self.model.upgrade.fetching = Some(Fetching { tag, size, done, stop, answer, finished: false });
    }

    /// Takes what the background work has said. True when the screen is to
    /// change.
    pub(super) fn follow_upgrade(&mut self, dt: f32) -> bool {
        let mut changed = false;
        if let Some(wait) = &mut self.model.upgrade.first {
            *wait -= dt;
            if *wait <= 0.0 {
                self.model.upgrade.first = None;
                if self.model.config.update_check {
                    self.look_for_update(false);
                }
            }
        }
        if let Some(answer) = &self.model.upgrade.looking {
            let by_hand = self.model.upgrade.asked;
            let heard = match answer.try_recv() {
                Ok(heard) => Some(heard),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("the check ended".to_string())),
            };
            if let Some(heard) = heard {
                self.model.upgrade.looking = None;
                changed = true;
                match heard {
                    Ok(Some(release)) => {
                        // A version said no to is not offered unprompted.
                        let skipped = self.model.config.update_skip == release.tag && !by_hand;
                        self.platform.note(&format!("update: {} is out", release.tag));
                        if !skipped {
                            self.model.upgrade.offered &= self.model.upgrade.found.as_ref().is_some_and(|found| found.tag == release.tag);
                            self.model.upgrade.found = Some(release);
                            if by_hand {
                                self.model.upgrade.offered = false;
                            }
                        }
                    }
                    Ok(None) => {
                        self.platform.note("update: Flux is up to date");
                        self.model.upgrade.found = None;
                        self.model.upgrade.said = Some("Up to date".into());
                    }
                    Err(why) => {
                        self.platform.note(&format!("update: {why}"));
                        self.model.upgrade.said = Some(why.clone());
                        if by_hand {
                            self.model.show(why);
                        }
                    }
                }
            }
        }
        // Offered once, when nothing else is in the way.
        let upgrade = &self.model.upgrade;
        if upgrade.found.is_some() && !upgrade.offered && upgrade.fetching.is_none() && self.model.overlays.is_empty() && self.model.setup.is_none() {
            self.model.upgrade.offered = true;
            self.model.overlays.push(Overlay::Menu { kind: MenuKind::Update, selected: 0 });
            changed = true;
        }
        if let Some(fetching) = &self.model.upgrade.fetching {
            changed = true;
            // Closing its window stops it.
            if !fetching.finished && !self.model.overlays.iter().any(|o| matches!(o, Overlay::Menu { kind: MenuKind::Update, .. })) {
                fetching.stop.store(true, Ordering::Relaxed);
            }
            match fetching.answer.try_recv() {
                Ok(Ok(())) => {
                    self.platform.note(&format!("update: {} is in place; restarting", fetching.tag));
                    if let Some(fetching) = &mut self.model.upgrade.fetching {
                        fetching.finished = true;
                    }
                    self.restart_own();
                }
                Ok(Err(why)) => {
                    self.platform.note(&format!("update: {why}"));
                    self.model.upgrade.fetching = None;
                    self.model.overlays.retain(|o| !matches!(o, Overlay::Menu { kind: MenuKind::Update, .. }));
                    if why != "stopped" {
                        self.model.show(format!("Update failed: {why}"));
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.model.upgrade.fetching = None,
            }
        }
        changed
    }

    /// Starts this program again, which is the new one once it is in place.
    fn restart_own(&mut self) {
        self.save();
        let own = self.platform.home_dir().join(upgrade::PROGRAM);
        if let Err(why) = self.platform.launch(&own, LaunchKind::Xex) {
            self.platform.note(&format!("update: could not restart: {why}"));
            self.model.upgrade.fetching = None;
            self.model.upgrade.found = None;
            self.model.overlays.retain(|o| !matches!(o, Overlay::Menu { kind: MenuKind::Update, .. }));
            self.model.show("Updated: restart Flux to use it");
        }
    }

    /// Shows the window for a made-up release, for the preview.
    pub fn show_made_up_update(&mut self, tag: &str) {
        self.model.upgrade.found = Some(Release::sample(tag));
        self.model.upgrade.offered = true;
        self.model.overlays.push(Overlay::Menu { kind: MenuKind::Update, selected: 0 });
    }
}
