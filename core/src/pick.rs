//! What is asked of a game from discs before it is downloaded: which release,
//! which of its discs, and how to install them. It opens with everything that
//! makes up the game already chosen and the button to get it under the cursor,
//! so that a second press is all it takes.

use crate::archive::{Install, Title};
use crate::discsets::{self, Disc, Named, Role, Sets, Version};
use crate::input::Button;

/// Whether a disc is to be had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Chosen,
    Left,
    /// It is on the console already.
    Installed,
    /// It is being downloaded, or waits to be.
    Queued,
}

/// A disc of the release chosen.
#[derive(Clone, Copy, Debug)]
pub struct Item {
    pub disc: Disc,
    pub state: State,
    /// What of it an earlier attempt left on the drive picked.
    pub have: u64,
}

/// A line the cursor can be on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Line {
    Version,
    Disc(usize),
    /// Games on Demand or a folder.
    Format,
    Download,
}

/// What a button asked for beyond the dialog itself.
#[derive(Debug, PartialEq, Eq)]
pub enum Response {
    Nothing,
    Moved,
    Close,
    Confirm,
    NextDrive,
    /// Another release was chosen: its discs are to be listed.
    Version(usize),
    /// Why that cannot be done.
    Refused(&'static str),
}

#[derive(Debug)]
pub struct Pick {
    /// The game, among the sets.
    pub set: usize,
    /// Which of its releases.
    pub version: usize,
    pub items: Vec<Item>,
    /// The line the cursor is on, of [`lines`](Self::lines).
    pub at: usize,
    /// The discs go to folders, not packages.
    pub extract: bool,
    /// The list of releases is open, its cursor here.
    pub choosing: Option<usize>,
    /// How many releases there are.
    pub versions: usize,
}

impl Pick {
    pub fn lines(&self) -> Vec<Line> {
        let mut lines = Vec::with_capacity(self.items.len() + 3);
        if self.versions > 1 {
            lines.push(Line::Version);
        }
        // A game on one disc has nothing to pick of them.
        if self.items.len() > 1 {
            lines.extend((0..self.items.len()).map(Line::Disc));
        }
        lines.push(Line::Format);
        lines.push(Line::Download);
        lines
    }

    pub fn line(&self) -> Line {
        let lines = self.lines();
        lines[self.at.min(lines.len() - 1)]
    }

    /// Puts the cursor on the button.
    pub fn to_download(&mut self) {
        self.at = self.lines().len() - 1;
    }

    /// The discs to be had.
    pub fn chosen(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|item| item.state == State::Chosen)
    }

    /// Why there is nothing to get, if there is not.
    pub fn nothing(&self) -> Option<&'static str> {
        if self.chosen().next().is_some() {
            return None;
        }
        Some(if self.items.iter().all(|item| item.state == State::Installed) {
            "All of it is on this console"
        } else if self.items.iter().all(|item| matches!(item.state, State::Installed | State::Queued)) {
            "It is all on its way"
        } else {
            "Choose a disc to get"
        })
    }

    fn toggle(&mut self, disc: usize) -> Response {
        let Some(item) = self.items.get_mut(disc) else { return Response::Nothing };
        match item.state {
            State::Chosen if item.disc.needed => Response::Refused("The game does not run without that disc"),
            State::Chosen => {
                item.state = State::Left;
                Response::Moved
            }
            State::Left => {
                item.state = State::Chosen;
                Response::Moved
            }
            State::Installed => Response::Refused("That disc is on this console already"),
            State::Queued => Response::Refused("That disc is on its way"),
        }
    }

    pub fn press(&mut self, button: Button) -> Response {
        if let Some(at) = self.choosing {
            return match button {
                Button::Up | Button::Down => {
                    let by = if button == Button::Up { self.versions - 1 } else { 1 };
                    self.choosing = Some((at + by) % self.versions);
                    Response::Moved
                }
                Button::A => {
                    self.choosing = None;
                    Response::Version(at)
                }
                Button::B => {
                    self.choosing = None;
                    Response::Moved
                }
                _ => Response::Nothing,
            };
        }
        let count = self.lines().len();
        match button {
            Button::Up | Button::Down => {
                let by = if button == Button::Up { count - 1 } else { 1 };
                self.at = (self.at + by) % count;
                Response::Moved
            }
            Button::Left | Button::Right => match self.line() {
                Line::Version => {
                    let by = if button == Button::Left { self.versions - 1 } else { 1 };
                    Response::Version((self.version + by) % self.versions)
                }
                Line::Format => {
                    self.extract = button == Button::Right;
                    Response::Moved
                }
                Line::Disc(disc) => self.toggle(disc),
                Line::Download => Response::Nothing,
            },
            Button::A => match self.line() {
                Line::Version => {
                    self.choosing = Some(self.version);
                    Response::Moved
                }
                Line::Disc(disc) => self.toggle(disc),
                Line::Format => {
                    self.extract = !self.extract;
                    Response::Moved
                }
                Line::Download => self.nothing().map_or(Response::Confirm, Response::Refused),
            },
            // From any line.
            Button::Start => self.nothing().map_or(Response::Confirm, Response::Refused),
            Button::X => Response::NextDrive,
            Button::B => Response::Close,
            _ => Response::Nothing,
        }
    }
}

/// The discs of `version`, ticked as they would be taken: those `installed` or
/// `queued` are not again.
pub fn items(sets: &Sets, version: &Version, installed: impl Fn(usize) -> bool, queued: impl Fn(usize) -> bool) -> Vec<Item> {
    sets.discs(version)
        .iter()
        .map(|&disc| {
            let at = disc.title as usize;
            let state = if installed(at) {
                State::Installed
            } else if queued(at) {
                State::Queued
            } else if disc.chosen() {
                State::Chosen
            } else {
                State::Left
            };
            Item { disc, state, have: 0 }
        })
        .collect()
}

/// The release to offer first: one there is something of already, so that the
/// rest of it is what is added, or else the best, of the region last picked if
/// it has as good a one.
pub fn best(sets: &Sets, titles: &[Title], set: usize, region: &str, mine: impl Fn(usize) -> bool) -> usize {
    let Some(set) = sets.get(set) else { return 0 };
    let versions = sets.versions(set);
    // The release with the most of what is here; the best of those with as
    // much.
    let had = |version: &Version| sets.discs(version).iter().filter(|disc| !disc.extra && mine(disc.title as usize)).count();
    let most = versions.iter().map(had).max().unwrap_or(0);
    if most > 0 {
        return versions.iter().position(|version| had(version) == most).unwrap_or(0);
    }
    let Some(first) = versions.first() else { return 0 };
    let named = |version: &Version| discsets::read(&titles[version.title as usize].file);
    let top = named(first);
    versions
        .iter()
        .position(|version| {
            let other = named(version);
            other.regions == region && other.english() == top.english() && version.edition == first.edition && other.unfinished.is_empty()
        })
        .unwrap_or(0)
}

/// Whether `disc` is one the game is played from.
fn played(disc: &Disc) -> bool {
    matches!(disc.role, Role::Game | Role::Multiplayer)
}

/// What the file of `item` is installed as, among the discs of its release.
pub fn install(name: &str, items: &[Item], item: &Item) -> Install {
    let several = items.iter().filter(|i| played(&i.disc) && i.disc.number > 0).count() > 1;
    Install { name: name.to_string(), disk: (several && played(&item.disc) && item.disc.number > 0).then_some(item.disc.number), what: if item.disc.role == Role::Multiplayer { "Multiplayer" } else { "" }, adds: matches!(item.disc.role, Role::Install | Role::Content) }
}

/// What a disc is called in the list of them.
pub fn disc_name(disc: &Disc, named: &Named) -> String {
    // What an add-on sold by itself says it adds.
    if let Some(add_on) = named.add_on {
        return add_on.to_string();
    }
    // Some tags say what is on the disc, in English.
    let telling = ["Campaign ", "Undead", "Red Dead", "Voice", "Single Player Disc", "Single-player", "Multiplayer-Co-Op", "Volume "];
    let what = if telling.iter().any(|start| named.label.starts_with(start)) && !named.label.ends_with("und Multiplayer") {
        named.label
    } else {
        match disc.role {
            Role::Game if named.label.contains("Campaign") || named.label.contains("Single") || named.label == "Campanha" => "Campaign",
            Role::Game => "Game disc",
            Role::Install => "Install disc",
            Role::Content => "Add-ons",
            Role::Multiplayer => "Multiplayer",
            Role::Bonus => "Bonus disc",
        }
    };
    match disc.number {
        0 => what.to_string(),
        // Its number says enough of a disc the game is just played from.
        number if what == "Game disc" => format!("Disc {number}"),
        number => format!("Disc {number}  ·  {what}"),
    }
}

/// What to say of whether a disc is wanted.
pub fn disc_note(disc: &Disc) -> &'static str {
    match disc.role {
        _ if disc.needed => "The game needs it",
        _ if disc.extra => "Sold by itself: optional",
        Role::Bonus => "Extras, not the game",
        Role::Content => "Added to the game",
        Role::Multiplayer => "For playing with others",
        Role::Install => "Copied to the drive",
        Role::Game => "",
    }
}

const LANGUAGES: &[(&str, &str)] = &[
    ("En", "English"), ("Ja", "Japanese"), ("Fr", "French"), ("De", "German"), ("Es", "Spanish"), ("It", "Italian"), ("Pt", "Portuguese"), ("Pl", "Polish"), ("Ru", "Russian"), ("Zh", "Chinese"), ("Ko", "Korean"), ("Nl", "Dutch"), ("Sv", "Swedish"), ("No", "Norwegian"), ("Da", "Danish"), ("Fi", "Finnish"), ("Cs", "Czech"), ("Hu", "Hungarian"), ("Sk", "Slovak"), ("Tr", "Turkish"), ("Ar", "Arabic"),
];

/// The region and edition of a release.
pub fn version_name(edition: &str, named: &Named) -> String {
    let regions = if named.regions.is_empty() { "Any region".to_string() } else { named.regions.replace(", ", " & ") };
    let mut name = if edition.is_empty() { regions } else { format!("{edition} · {regions}") };
    for extra in [named.unfinished, named.variant] {
        let extra = match extra {
            "Fukikaeban" => "Japanese voices",
            "Jimakuban" => "Japanese subtitles",
            "Alt" => "Other pressing",
            other if other.starts_with("20") => continue,
            other => other,
        };
        if !extra.is_empty() {
            name.push_str(" · ");
            name.push_str(extra);
        }
    }
    name
}

/// The languages of a release, in words.
pub fn languages(named: &Named) -> String {
    let words: Vec<&str> = named.languages.split(',').filter_map(|code| LANGUAGES.iter().find(|(c, _)| code.split('-').next() == Some(c)).map(|l| l.1)).collect();
    match words.len() {
        // The name does not say: it is what the region speaks.
        0 => {
            let speaks = [("Japan", "Japanese"), ("Germany", "German"), ("France", "French"), ("Italy", "Italian"), ("Spain", "Spanish"), ("Russia", "Russian"), ("Poland", "Polish"), ("Brazil", "Portuguese"), ("Korea", "Korean")];
            speaks.iter().find(|(region, _)| named.regions == *region).map_or_else(|| if named.english() { "English".to_string() } else { String::new() }, |s| s.1.to_string())
        }
        count @ 4.. => format!("{}, {}, {} +{}", words[0], words[1], words[2], count - 3),
        _ => words.join(", "),
    }
}
