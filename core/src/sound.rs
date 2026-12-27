//! The sounds the dashboard makes: which one goes with what a button did, and
//! reading them from the `sounds` folder beside the dashboard.

use std::fs;
use std::path::{Path, PathBuf};

use crate::config::ThemeKind;
use crate::input::Button;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sound {
    /// To the section or library list above.
    ChannelUp,
    ChannelDown,
    CardLeft,
    CardRight,
    /// Into a row of games, and back out of it.
    Into,
    From,
    /// Along the covers in Coverflow.
    Cover,
    /// Down or up a menu.
    Focus,
    Select,
    Back,
    /// Along the blades, and into and out of a list on one.
    BladeLeft,
    BladeRight,
    BladeOpen,
    BladeClose,
}

impl Sound {
    /// In the order of the variants.
    pub const ALL: [Sound; 14] = [
        Self::ChannelUp,
        Self::ChannelDown,
        Self::CardLeft,
        Self::CardRight,
        Self::Into,
        Self::From,
        Self::Cover,
        Self::Focus,
        Self::Select,
        Self::Back,
        Self::BladeLeft,
        Self::BladeRight,
        Self::BladeOpen,
        Self::BladeClose,
    ];

    /// The file holding it, named as the NXE dashboard names it. A menu's
    /// highlight and Coverflow are not the NXE's: FreeStyle Dash names them.
    pub fn file_name(self) -> &'static str {
        match self {
            Self::ChannelUp => "snd_channelup.wav",
            Self::ChannelDown => "snd_channeldown.wav",
            Self::CardLeft => "snd_panelleft.wav",
            Self::CardRight => "snd_panelright.wav",
            Self::Into => "snd_transitioninto.wav",
            Self::From => "snd_transitionfrom.wav",
            Self::Cover => "coverflow.wav",
            Self::Focus => "btn_focus.wav",
            Self::Select => "snd_buttonselect.wav",
            Self::Back => "snd_buttonback.wav",
            Self::BladeLeft => "blades/left.wav",
            Self::BladeRight => "blades/right.wav",
            Self::BladeOpen => "blades/open.wav",
            Self::BladeClose => "blades/close.wav",
        }
    }
}

/// 16-bit samples, the channels interleaved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pcm {
    pub rate: u32,
    pub channels: usize,
    pub samples: Vec<i16>,
}

/// Reads a WAV file of 16-bit samples.
pub fn parse_wav(data: &[u8]) -> Option<Pcm> {
    let word = |at: usize| Some(u16::from_le_bytes(data.get(at..at + 2)?.try_into().ok()?));
    let long = |at: usize| Some(u32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if data.get(..4)? != b"RIFF" || data.get(8..12)? != b"WAVE" {
        return None;
    }
    let (mut at, mut format) = (12, None);
    loop {
        let size = long(at + 4)? as usize;
        let body = at + 8;
        match data.get(at..at + 4)? {
            // Plain samples, 16 bits each.
            b"fmt " if word(body)? == 1 && word(body + 14)? == 16 => format = Some((long(body + 4)?, usize::from(word(body + 2)?))),
            b"data" => {
                let (rate, channels) = format?;
                let bytes = data.get(body..body.checked_add(size)?)?;
                let samples = bytes.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
                return Some(Pcm { rate, channels, samples });
            }
            _ => {}
        }
        // Chunks start on even offsets.
        at = body.checked_add(size + size % 2)?;
    }
}

/// Those of the sounds that `folder` holds.
pub fn load(folder: &Path) -> Vec<(Sound, Pcm)> {
    Sound::ALL.into_iter().filter_map(|sound| Some((sound, parse_wav(&fs::read(folder.join(sound.file_name())).ok()?)?))).collect()
}

/// Where the controller is in the dashboard, as far as sounds care.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    /// Menus and windows open, and what is selected in the top one.
    pub overlays: usize,
    pub selected: usize,
    /// The folder a file window shows.
    pub folder: Option<PathBuf>,
    /// The section or library list on show, whether a row of games has been
    /// entered from it, and the card selected.
    pub channel: usize,
    pub inside: bool,
    pub card: usize,
}

/// The sound for a press of `button` that took the controller from `before` to
/// `after`, and `acted` if it did something besides. A press that changed
/// nothing, at the end of a row, is silent.
pub fn cue(theme: ThemeKind, before: &Place, after: &Place, button: Button, acted: bool) -> Option<Sound> {
    let back = matches!(button, Button::B | Button::Start);
    // Menus open and close with the sounds of a choice: the NXE's sounds for
    // its panels grind, out of place on a small menu.
    if after.overlays > before.overlays {
        return Some(Sound::Select);
    }
    if after.overlays < before.overlays {
        return Some(if back { Sound::Back } else { Sound::Select });
    }
    if after.overlays > 0 {
        let moved = after.selected != before.selected;
        let turned = after.folder != before.folder;
        return match button {
            Button::B => turned.then_some(Sound::Back),
            Button::Up | Button::Down => moved.then_some(Sound::Focus),
            _ => (acted || moved || turned).then_some(Sound::Select),
        };
    }
    let up = button == Button::Up;
    if theme == ThemeKind::Blades {
        if after.inside != before.inside {
            return Some(if after.inside { Sound::BladeOpen } else { Sound::BladeClose });
        }
        if after.channel != before.channel {
            let leftward = matches!(button, Button::Left | Button::Lb);
            return Some(if leftward { Sound::BladeLeft } else { Sound::BladeRight });
        }
        if after.card != before.card {
            return Some(Sound::Focus);
        }
        return acted.then_some(Sound::Select);
    }
    if after.inside != before.inside {
        return Some(if after.inside { Sound::Into } else { Sound::From });
    }
    if after.channel != before.channel {
        return Some(match button {
            Button::B => Sound::Back,
            _ if up || (theme == ThemeKind::Prism && matches!(button, Button::Left | Button::Lb)) => Sound::ChannelUp,
            _ => Sound::ChannelDown,
        });
    }
    if after.card != before.card {
        // By the button, for past the end a list can come round to its start.
        return Some(match theme {
            _ if button == Button::B => Sound::Back,
            ThemeKind::Coverflow | ThemeKind::Prism => Sound::Cover,
            ThemeKind::Nxe if matches!(button, Button::Left | Button::Lb | Button::Lt) => Sound::CardLeft,
            _ => Sound::CardRight,
        });
    }
    acted.then_some(Sound::Select)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wav(extra: &[u8]) -> Vec<u8> {
        let mut data = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
        data.extend(48_000u32.to_le_bytes());
        data.extend([0, 0xee, 2, 0, 4, 0, 16, 0]);
        data.extend(extra);
        data.extend(b"data\x04\0\0\0\x01\0\xff\xff");
        data
    }

    #[test]
    fn a_wav_is_read_past_chunks_it_does_not_need() {
        let expected = Pcm { rate: 48_000, channels: 2, samples: vec![1, -1] };
        assert_eq!(parse_wav(&wav(b"")), Some(expected.clone()));
        assert_eq!(parse_wav(&wav(b"LIST\x03\0\0\0abc\0")), Some(expected));
        let whole = wav(b"");
        assert_eq!(parse_wav(&whole[..whole.len() - 2]), None);
        assert_eq!(parse_wav(b"RIFF\0\0\0\0XWMA"), None);
    }

    #[test]
    fn each_move_has_its_sound_and_a_stuck_one_has_none() {
        let home = Place { channel: 2, card: 1, ..Place::default() };
        let nxe = |after: &Place, button, acted| cue(ThemeKind::Nxe, &home, after, button, acted);
        assert_eq!(nxe(&home, Button::Right, false), None);
        assert_eq!(nxe(&Place { card: 0, ..home.clone() }, Button::Left, false), Some(Sound::CardLeft));
        assert_eq!(nxe(&Place { channel: 1, card: 0, ..home.clone() }, Button::Up, false), Some(Sound::ChannelUp));
        assert_eq!(nxe(&Place { inside: true, card: 0, ..home.clone() }, Button::A, false), Some(Sound::Into));
        assert_eq!(nxe(&Place { overlays: 1, ..home.clone() }, Button::Start, true), Some(Sound::Select));
        assert_eq!(nxe(&home, Button::A, true), Some(Sound::Select));
        let menu = Place { overlays: 1, ..home.clone() };
        let down = Place { selected: 1, ..menu.clone() };
        assert_eq!(cue(ThemeKind::Nxe, &menu, &down, Button::Down, false), Some(Sound::Focus));
        assert_eq!(cue(ThemeKind::Nxe, &menu, &home, Button::B, true), Some(Sound::Back));
    }
}
