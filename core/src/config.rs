//! Settings, favourites and recently played games, kept in `flux.ini` next
//! to the dashboard.

use std::fs;
use std::io;
use std::path::Path;

pub const FILE_NAME: &str = "flux.ini";
const RECENT_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ThemeKind {
    #[default]
    Nxe,
    Coverflow,
}

impl ThemeKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Nxe => "NXE",
            Self::Coverflow => "Coverflow",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::Nxe => Self::Coverflow,
            Self::Coverflow => Self::Nxe,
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

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// How games are shown in the rows.
    pub boxes: BoxStyle,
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
    /// Most recent first.
    pub recent: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            boxes: BoxStyle::Solid,
            sounds: true,
            download_covers: true,
            theme: ThemeKind::Nxe,
            accent: 0,
            avatar: true,
            rest_after: 60,
            clock_24h: true,
            scan: Vec::new(),
            favourites: Vec::new(),
            recent: Vec::new(),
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
                    config.theme = if value.eq_ignore_ascii_case("coverflow") { ThemeKind::Coverflow } else { ThemeKind::Nxe };
                }
                "boxes" => config.boxes = if value.eq_ignore_ascii_case("flat") { BoxStyle::Flat } else { BoxStyle::Solid },
                "sounds" => config.sounds = value != "0",
                "download_covers" => config.download_covers = value != "0",
                "accent" => config.accent = byte.unwrap_or(config.accent),
                "avatar" => config.avatar = value != "0",
                "rest_after" => config.rest_after = number.unwrap_or(config.rest_after),
                "clock_24h" => config.clock_24h = value != "0",
                "scan" if !value.is_empty() => config.scan.push(value.to_string()),
                "favourite" if !value.is_empty() => config.favourites.push(value.to_string()),
                "recent" if !value.is_empty() && config.recent.len() < RECENT_LIMIT => config.recent.push(value.to_string()),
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
        line("boxes", &self.boxes.name().to_lowercase());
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
        out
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
    fn settings_survive_a_round_trip() {
        let mut config = Config { theme: ThemeKind::Coverflow, accent: 3, rest_after: 0, ..Config::default() };
        config.scan.push(r"\Device\Mass0\My Games".into());
        config.toggle_favourite(r"\Device\Mass0\Games\A = B\default.xex");
        config.played("x");
        config.played("y");
        config.played("x");
        assert_eq!(config.recent, ["x", "y"]);
        assert_eq!(Config::parse(&config.serialize()), config);
    }
}
