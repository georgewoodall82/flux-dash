//! Settings, favourites and recently played games, kept in `flux.ini` next
//! to the dashboard.

use crate::ftp;
use std::fs;
use std::io;
use std::path::Path;

pub const FILE_NAME: &str = "flux.ini";
const RECENT_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    Nxe,
    Coverflow,
    /// Coloured panels that slide across one another, one to a part of the
    /// dashboard.
    Blades,
    /// The chosen game's picture over the whole screen, in its colours.
    #[default]
    Prism,
}

impl ThemeKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Nxe => "NXE",
            Self::Coverflow => "Coverflow",
            Self::Blades => "Blades",
            Self::Prism => "Prism",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Nxe => Self::Coverflow,
            Self::Coverflow => Self::Blades,
            Self::Blades => Self::Prism,
            Self::Prism => Self::Nxe,
        }
    }
}

/// How a game is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoxStyle {
    /// A case with depth, turned.
    Solid,
    /// Its front alone.
    Flat,
}

impl BoxStyle {
    pub fn name(self) -> &'static str {
        match self {
            Self::Solid => "3D",
            Self::Flat => "Flat",
        }
    }
}

/// How a theme lays out a library of games.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GameList {
    /// A line of covers, the chosen one in the middle.
    #[default]
    Coverflow,
    /// The NXE's row, receding to the right of the chosen one.
    Nxe,
    /// Spines running into the distance, the chosen game out in front.
    Aisle,
    /// Fronts round a curve, the chosen one largest.
    Carousel,
    /// Fronts in a straight line, the chosen one larger.
    Lineup,
    /// Spines side by side, the chosen game out in front.
    Bookshelf,
    /// Names down the left, a picture of the chosen game and what it is about
    /// on the right.
    List,
    /// Prism's own: covers along the foot of the screen. No other theme has it.
    Posters,
}

impl GameList {
    pub const ALL: [GameList; 7] = [Self::Coverflow, Self::Nxe, Self::Aisle, Self::Carousel, Self::Lineup, Self::Bookshelf, Self::List];

    pub fn name(self) -> &'static str {
        match self {
            Self::Coverflow => "Coverflow",
            Self::Nxe => "NXE",
            Self::Aisle => "Aisle",
            Self::Carousel => "Carousel",
            Self::Lineup => "Lineup",
            Self::Bookshelf => "Bookshelf",
            Self::List => "List",
            Self::Posters => "Posters",
        }
    }

    /// The one `by` places after this in [`ALL`](Self::ALL), going round.
    pub fn step(self, by: isize) -> Self {
        let at = Self::ALL.iter().position(|&list| list == self).unwrap_or_default();
        Self::ALL[(at as isize + by).rem_euclid(Self::ALL.len() as isize) as usize]
    }

    /// Whether past the last game comes the first again.
    pub fn loops(self) -> bool {
        !matches!(self, Self::Coverflow | Self::Nxe | Self::List | Self::Posters)
    }

    /// Where `by` places from `cursor` among `count` games is, and how many
    /// times that went round: 1 past the end, -1 past the start.
    pub fn travel(self, cursor: usize, by: isize, count: usize) -> (usize, isize) {
        if count == 0 {
            return (0, 0);
        }
        let to = cursor as isize + by;
        if self.loops() {
            (to.rem_euclid(count as isize) as usize, to.div_euclid(count as isize))
        } else {
            (to.clamp(0, count as isize - 1) as usize, 0)
        }
    }

    fn parse(value: &str) -> Self {
        Self::ALL.into_iter().find(|list| list.name().eq_ignore_ascii_case(value)).unwrap_or_default()
    }
}

/// The choices of [`Config::smoothing`].
const SMOOTHING: [u8; 3] = [1, 2, 4];

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// How each theme lays out its games.
    pub nxe_list: GameList,
    pub coverflow_list: GameList,
    pub blades_list: GameList,
    /// [`GameList::Posters`] or [`GameList::List`].
    pub prism_list: GameList,
    /// How games are shown in the rows.
    pub boxes: BoxStyle,
    /// Samples of each pixel on the console, which smooth edges: 1, 2 or 4.
    pub smoothing: u8,
    /// Sounds as the controller moves about.
    pub sounds: bool,
    /// Fetch missing covers from the internet.
    pub download_covers: bool,
    pub theme: ThemeKind,
    /// Index into the accent colors.
    pub accent: u8,
    /// Whether the avatar stands on the NXE home screen.
    pub avatar: bool,
    /// Seconds without input before motion stops; 0 is never.
    pub rest_after: u32,
    pub clock_24h: bool,
    /// Folders the user chose to search for games, as full paths.
    pub scan: Vec<String>,
    pub favourites: Vec<String>,
    /// The trainer each title is started with: its title id, the file in the
    /// title's trainer folder, and a bit for each cheat turned on.
    pub trainers: Vec<(u32, String, u32)>,
    /// The buttons that open a trainer's cheats in a game.
    pub trainer_menu: bool,
    /// Most recent first.
    pub recent: Vec<String>,
    /// Games left out of every list.
    pub hidden: Vec<String>,
    /// Games given another name: what names the game, and the name.
    pub names: Vec<(String, String)>,
    /// Where title updates are downloaded to: a drive's name, or
    /// [`BESIDE_FLUX`]. Empty until one is picked.
    pub update_drive: String,
    /// The drive games are downloaded to, by name.
    pub store_drive: String,
    /// The region last picked for a game from discs.
    pub store_region: String,
    /// The disc last started of games on several: what names the game, and its
    /// number.
    pub discs: Vec<(String, u8)>,
    /// Whether DashLaunch's disc swapping is to be turned on for such a game:
    /// `None` until asked.
    pub disc_swap: Option<bool>,
    /// Whether the FTP server runs, the password it asks for, and its port.
    pub ftp: bool,
    pub ftp_password: String,
    pub ftp_port: u16,
    /// Whether the first-run setup has been gone through, or turned down.
    pub setup_done: bool,
    /// What `launch.ini` started before Flux took its place.
    pub old_default: String,
    /// The emulator is to be fetched once a restart has brought its new
    /// partition up.
    pub emulator_pending: bool,
    /// Whether GitHub is asked at each start for a newer Flux.
    pub update_check: bool,
    /// A version the user said no to, as its tag.
    pub update_skip: String,
    /// A GitHub token that may read the releases, for a private repository.
    pub update_token: String,
}

/// Title updates kept in the dashboard's own folder.
pub const BESIDE_FLUX: &str = "Beside Flux";

impl Default for Config {
    fn default() -> Self {
        Self {
            nxe_list: GameList::Coverflow,
            coverflow_list: GameList::Coverflow,
            blades_list: GameList::List,
            prism_list: GameList::Posters,
            boxes: BoxStyle::Solid,
            smoothing: 4,
            sounds: true,
            download_covers: true,
            theme: ThemeKind::Prism,
            accent: 0,
            avatar: true,
            rest_after: 60,
            clock_24h: true,
            scan: Vec::new(),
            favourites: Vec::new(),
            trainers: Vec::new(),
            trainer_menu: true,
            recent: Vec::new(),
            hidden: Vec::new(),
            names: Vec::new(),
            update_drive: String::new(),
            store_drive: String::new(),
            store_region: String::new(),
            discs: Vec::new(),
            disc_swap: None,
            ftp: false,
            ftp_password: ftp::PASSWORD.to_string(),
            ftp_port: ftp::PORT,
            setup_done: false,
            old_default: String::new(),
            emulator_pending: false,
            update_check: true,
            update_skip: String::new(),
            update_token: String::new(),
        }
    }
}

impl Config {
    /// Unknown keys and unreadable values keep their defaults.
    pub fn parse(text: &str) -> Self {
        let mut config = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let number = value.parse::<u32>().ok();
            let byte = number.and_then(|n| u8::try_from(n).ok());
            match key {
                "theme" => {
                    let named = [ThemeKind::Nxe, ThemeKind::Coverflow, ThemeKind::Blades, ThemeKind::Prism].into_iter().find(|theme| theme.name().eq_ignore_ascii_case(value));
                    config.theme = named.unwrap_or_default();
                }
                "nxe_list" => config.nxe_list = GameList::parse(value),
                "coverflow_list" => config.coverflow_list = GameList::parse(value),
                "blades_list" => config.blades_list = GameList::parse(value),
                "prism_list" if value.eq_ignore_ascii_case("list") => config.prism_list = GameList::List,
                "boxes" => config.boxes = if value.eq_ignore_ascii_case("flat") { BoxStyle::Flat } else { BoxStyle::Solid },
                "smoothing" => config.smoothing = byte.filter(|n| SMOOTHING.contains(n)).unwrap_or(config.smoothing),
                "sounds" => config.sounds = value != "0",
                "download_covers" => config.download_covers = value != "0",
                "accent" => config.accent = byte.unwrap_or(config.accent),
                "avatar" => config.avatar = value != "0",
                "rest_after" => config.rest_after = number.unwrap_or(config.rest_after),
                "clock_24h" => config.clock_24h = value != "0",
                "scan" if !value.is_empty() => config.scan.push(value.to_string()),
                "favourite" if !value.is_empty() => config.favourites.push(value.to_string()),
                "recent" if !value.is_empty() && config.recent.len() < RECENT_LIMIT => config.recent.push(value.to_string()),
                "update_drive" => config.update_drive = value.to_string(),
                "store_drive" => config.store_drive = value.to_string(),
                "store_region" => config.store_region = value.to_string(),
                "disc_swap" => config.disc_swap = Some(value == "1"),
                // Once the buttons that opened a menu, or "off".
                "trainer_menu" => config.trainer_menu = !value.eq_ignore_ascii_case("off"),
                // No file name holds a `|`.
                "trainer" => {
                    let mut fields = value.split('|');
                    if let (Some(title_id), Some(file), Some(cheats)) = (fields.next(), fields.next(), fields.next())
                        && let (Ok(title_id), Ok(cheats)) = (u32::from_str_radix(title_id, 16), u32::from_str_radix(cheats, 16))
                    {
                        config.choose_trainer(title_id, file, cheats);
                    }
                }
                "disc" => {
                    if let Some((game, number)) = value.rsplit_once('|')
                        && let Ok(number) = number.parse()
                    {
                        config.set_disc(game, number);
                    }
                }
                "ftp" => config.ftp = value == "1",
                "setup" => config.setup_done = value == "1",
                "old_default" => config.old_default = value.to_string(),
                "emulator_pending" => config.emulator_pending = value == "1",
                "update_check" => config.update_check = value != "0",
                "update_skip" => config.update_skip = value.to_string(),
                "update_token" => config.update_token = value.to_string(),
                "ftp_password" if !value.is_empty() => config.ftp_password = value.to_string(),
                "ftp_port" => config.ftp_port = value.parse().unwrap_or(ftp::PORT),
                "hidden" if !value.is_empty() => config.hidden.push(value.to_string()),
                // No file name holds a `|`.
                "rename" => {
                    if let Some((game, name)) = value.split_once('|') {
                        config.set_name(game, name);
                    }
                }
                _ => {}
            }
        }
        config
    }

    pub fn serialize(&self) -> String {
        let mut out = String::from("# Flux dashboard settings\r\n");
        let mut line = |key: &str, value: &str| {
            out.push_str(key);
            out.push('=');
            out.push_str(value);
            out.push_str("\r\n");
        };
        line("theme", &self.theme.name().to_lowercase());
        line("nxe_list", &self.nxe_list.name().to_lowercase());
        line("coverflow_list", &self.coverflow_list.name().to_lowercase());
        line("blades_list", &self.blades_list.name().to_lowercase());
        line("prism_list", &self.prism_list.name().to_lowercase());
        line("boxes", &self.boxes.name().to_lowercase());
        line("smoothing", &self.smoothing.to_string());
        line("sounds", if self.sounds { "1" } else { "0" });
        line("download_covers", if self.download_covers { "1" } else { "0" });
        line("accent", &self.accent.to_string());
        line("avatar", if self.avatar { "1" } else { "0" });
        line("rest_after", &self.rest_after.to_string());
        line("clock_24h", if self.clock_24h { "1" } else { "0" });
        for folder in &self.scan {
            line("scan", folder);
        }
        for path in &self.favourites {
            line("favourite", path);
        }
        for path in &self.recent {
            line("recent", path);
        }
        line("ftp", if self.ftp { "1" } else { "0" });
        line("update_check", if self.update_check { "1" } else { "0" });
        if !self.update_skip.is_empty() {
            line("update_skip", &self.update_skip);
        }
        if !self.update_token.is_empty() {
            line("update_token", &self.update_token);
        }
        if self.setup_done {
            line("setup", "1");
        }
        if !self.old_default.is_empty() {
            line("old_default", &self.old_default);
        }
        if self.emulator_pending {
            line("emulator_pending", "1");
        }
        line("ftp_password", &self.ftp_password);
        if self.ftp_port != ftp::PORT {
            line("ftp_port", &self.ftp_port.to_string());
        }
        if !self.store_region.is_empty() {
            line("store_region", &self.store_region);
        }
        for (game, number) in &self.discs {
            line("disc", &format!("{game}|{number}"));
        }
        line("trainer_menu", if self.trainer_menu { "on" } else { "off" });
        for (title_id, file, cheats) in &self.trainers {
            line("trainer", &format!("{title_id:08X}|{file}|{cheats:X}"));
        }
        if let Some(on) = self.disc_swap {
            line("disc_swap", if on { "1" } else { "0" });
        }
        if !self.store_drive.is_empty() {
            line("store_drive", &self.store_drive);
        }
        if !self.update_drive.is_empty() {
            line("update_drive", &self.update_drive);
        }
        for path in &self.hidden {
            line("hidden", path);
        }
        for (game, name) in &self.names {
            line("rename", &format!("{game}|{name}"));
        }
        out
    }

    /// The game list of the theme in use.
    pub fn game_list(&self) -> GameList {
        match self.theme {
            ThemeKind::Nxe => self.nxe_list,
            ThemeKind::Coverflow => self.coverflow_list,
            ThemeKind::Blades => self.blades_list,
            ThemeKind::Prism => self.prism_list,
        }
    }

    pub fn next_smoothing(&mut self) {
        let at = SMOOTHING.iter().position(|&n| n == self.smoothing).unwrap_or(0);
        self.smoothing = SMOOTHING[(at + 1) % SMOOTHING.len()];
    }

    pub fn step_game_list(&mut self, by: isize) {
        let list = match self.theme {
            ThemeKind::Nxe => &mut self.nxe_list,
            ThemeKind::Coverflow => &mut self.coverflow_list,
            ThemeKind::Blades => &mut self.blades_list,
            // There are two to choose from.
            ThemeKind::Prism => {
                self.prism_list = if self.prism_list == GameList::List { GameList::Posters } else { GameList::List };
                return;
            }
        };
        *list = list.step(by);
    }

    /// The trainer a title is started with, and the cheats of it that are on.
    pub fn trainer_of(&self, title_id: u32) -> Option<(&str, u32)> {
        self.trainers.iter().find(|choice| choice.0 == title_id).map(|choice| (choice.1.as_str(), choice.2))
    }

    /// Sets it, in place of any other: one trainer runs at a time. With no
    /// cheat on there is none.
    pub fn set_trainer(&mut self, title_id: u32, file: &str, cheats: u32) {
        if cheats != 0 {
            self.choose_trainer(title_id, file, cheats);
        } else {
            self.trainers.retain(|choice| choice.0 != title_id);
        }
    }

    /// Sets it even with every cheat off, to be turned on in the game.
    pub fn choose_trainer(&mut self, title_id: u32, file: &str, cheats: u32) {
        self.trainers.retain(|choice| choice.0 != title_id);
        self.trainers.push((title_id, file.to_string(), cheats));
    }

    pub fn load(home: &Path) -> Self {
        fs::read_to_string(home.join(FILE_NAME)).map(|text| Self::parse(&text)).unwrap_or_default()
    }

    pub fn save(&self, home: &Path) -> io::Result<()> {
        fs::write(home.join(FILE_NAME), self.serialize())
    }

    pub fn is_favourite(&self, path: &str) -> bool {
        self.favourites.iter().any(|p| p == path)
    }

    pub fn toggle_favourite(&mut self, path: &str) {
        if self.is_favourite(path) {
            self.favourites.retain(|p| p != path);
        } else {
            self.favourites.push(path.to_string());
        }
    }

    pub fn is_hidden(&self, game: &str) -> bool {
        self.hidden.iter().any(|p| p == game)
    }

    pub fn set_hidden(&mut self, game: &str, hidden: bool) {
        self.hidden.retain(|p| p != game);
        if hidden {
            self.hidden.push(game.to_string());
        }
    }

    pub fn name_of(&self, game: &str) -> Option<&str> {
        self.names.iter().find(|(p, _)| p == game).map(|(_, name)| name.as_str())
    }

    /// The disc of `game` started last.
    pub fn disc_of(&self, game: &str) -> Option<u8> {
        self.discs.iter().find(|(key, _)| key == game).map(|(_, number)| *number)
    }

    pub fn set_disc(&mut self, game: &str, number: u8) {
        self.discs.retain(|(key, _)| key != game);
        self.discs.push((game.to_string(), number));
    }

    /// Gives a game another name; an empty one gives it its own back.
    pub fn set_name(&mut self, game: &str, name: &str) {
        self.names.retain(|(p, _)| p != game);
        let name = name.trim();
        if !name.is_empty() {
            self.names.push((game.to_string(), name.to_string()));
        }
    }

    pub fn played(&mut self, path: &str) {
        self.recent.retain(|p| p != path);
        self.recent.insert(0, path.to_string());
        self.recent.truncate(RECENT_LIMIT);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_settings_are_kept() {
        let mut config = Config::default();
        assert!(config.update_check && config.update_skip.is_empty() && config.update_token.is_empty());
        assert!(!config.serialize().contains("update_token") && !config.serialize().contains("update_skip"));
        config.update_check = false;
        config.update_skip = "v0.2.0".into();
        config.update_token = "github_pat_x".into();
        let kept = Config::parse(&config.serialize());
        assert_eq!((kept.update_check, kept.update_skip.as_str(), kept.update_token.as_str()), (false, "v0.2.0", "github_pat_x"));
    }

    #[test]
    fn prism_unless_another_theme_was_saved() {
        assert_eq!(Config::parse("").theme, ThemeKind::Prism);
        for theme in [ThemeKind::Nxe, ThemeKind::Coverflow, ThemeKind::Blades, ThemeKind::Prism] {
            assert_eq!(Config::parse(&Config { theme, ..Config::default() }.serialize()).theme, theme);
        }
    }

    #[test]
    fn a_title_keeps_one_trainer() {
        let mut config = Config::default();
        config.set_trainer(0x545407F2, "Trainer(RETROBYTE) 0a1b2c3d.xex", 5);
        config.set_trainer(0x4D5307E6, "Trainer 1.xex", 1);
        config.set_trainer(0x4D5307E6, "Trainer 2.xex", 0x8000_0000);
        let kept = Config::parse(&config.serialize());
        assert_eq!(kept.trainer_of(0x545407F2), Some(("Trainer(RETROBYTE) 0a1b2c3d.xex", 5)));
        assert_eq!(kept.trainer_of(0x4D5307E6), Some(("Trainer 2.xex", 0x8000_0000)));
        config.set_trainer(0x4D5307E6, "Trainer 2.xex", 0);
        assert_eq!(config.trainer_of(0x4D5307E6), None);
        // Chosen with everything off, it is kept, and so is the menu being off.
        config.choose_trainer(0x4D5307E6, "Trainer 2.xex", 0);
        config.trainer_menu = false;
        assert!(!Config::parse(&config.serialize()).trainer_menu);
        // What earlier builds wrote for the buttons that opened a menu.
        assert!(Config::parse("trainer_menu=back+rb").trainer_menu);
    }

    #[test]
    fn the_new_lists_go_round_and_the_old_ones_stop() {
        assert_eq!(GameList::Aisle.travel(4, 1, 5), (0, 1));
        assert_eq!(GameList::Aisle.travel(0, -1, 5), (4, -1));
        assert_eq!(GameList::Bookshelf.travel(1, 5, 2), (0, 3));
        assert_eq!(GameList::Coverflow.travel(4, 1, 5), (4, 0));
        assert_eq!(GameList::Nxe.travel(2, -5, 5), (0, 0));
        assert_eq!(GameList::Aisle.travel(0, 1, 0), (0, 0));
        assert_eq!(GameList::Coverflow.step(-1), GameList::List);
        for list in GameList::ALL {
            assert_eq!(GameList::parse(&list.name().to_lowercase()), list);
        }
    }

    #[test]
    fn settings_survive_a_round_trip() {
        let mut config = Config { theme: ThemeKind::Coverflow, nxe_list: GameList::Nxe, smoothing: 2, accent: 3, rest_after: 0, ..Config::default() };
        config.scan.push(r"\Device\Mass0\My Games".into());
        config.toggle_favourite(r"\Device\Mass0\Games\A = B\default.xex");
        config.played("x");
        config.played("y");
        config.played("x");
        assert_eq!(config.recent, ["x", "y"]);
        assert_eq!(Config::parse(&config.serialize()), config);
        config.theme = ThemeKind::Prism;
        config.step_game_list(1);
        assert_eq!(config.game_list(), GameList::List);
        assert_eq!(Config::parse(&config.serialize()), config);
        config.step_game_list(-1);
        assert_eq!(config.game_list(), GameList::Posters);
    }
}
