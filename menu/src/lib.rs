//! What the dashboard and the in-game trainer menu both use: what they are
//! called, and how the menu's list of cheats scrolls.

#![cfg_attr(not(test), no_std)]

use core::ffi::CStr;

/// What the dashboard tells the module first, so that nothing else starts it.
pub const MAGIC: u32 = 0x464C_4D4F;
/// The module's file, and the name it is loaded under.
pub const FILE: &str = "FluxCheats.xex";
pub const MODULE: &CStr = c"FluxCheats.xex";
/// Where the module writes what it does in the Guide, beside the dashboard.
pub const LOG: &str = "flux-guide.log";
/// The trainer the dashboard loaded, whose cheats the menu shows.
pub const TRAINER: &CStr = c"FluxTrainer.xex";
/// Most cheats a trainer holds.
pub const MAX_CHEATS: usize = 32;
/// Most of a cheat's name that is shown.
pub const NAME: usize = 40;
/// The cheats the menu's page has room for at once.
pub const PAGE_ROWS: usize = 11;

/// A cheat as the trainer has it now.
#[derive(Clone, Copy)]
pub struct Cheat {
    name: [u16; NAME],
    length: usize,
    pub on: bool,
}

impl Cheat {
    pub const NONE: Self = Self { name: [0; NAME], length: 0, on: false };

    pub const fn new(on: bool) -> Self {
        Self { name: [0; NAME], length: 0, on }
    }

    /// Adds to its name, up to what is shown.
    pub fn push(&mut self, unit: u16) {
        if let Some(slot) = self.name.get_mut(self.length) {
            *slot = unit;
            self.length += 1;
        }
    }

    pub fn name(&self) -> &[u16] {
        self.name.get(..self.length).unwrap_or_default()
    }
}

/// Text for the console: UTF-16 with room for the NUL after it. What does not
/// fit is left off.
pub struct Text<const N: usize> {
    units: [u16; N],
    length: usize,
}

impl<const N: usize> Text<N> {
    pub const fn new() -> Self {
        Self { units: [0; N], length: 0 }
    }

    pub fn of(text: &str) -> Self {
        let mut made = Self::new();
        made.push(text);
        made
    }

    pub fn unit(&mut self, unit: u16) {
        if self.length + 1 < N && unit != 0 {
            self.units[self.length] = unit;
            self.length += 1;
        }
    }

    pub fn push(&mut self, text: &str) {
        text.encode_utf16().for_each(|unit| self.unit(unit));
    }

    pub fn number(&mut self, value: usize) {
        if value >= 10 {
            self.number(value / 10);
        }
        self.unit(b'0' as u16 + (value % 10) as u16);
    }

    /// The text with its NUL.
    pub fn units(&self) -> &[u16] {
        self.units.get(..=self.length).unwrap_or(&[0])
    }
}

impl<const N: usize> Default for Text<N> {
    fn default() -> Self {
        Self::new()
    }
}

/// The rows a page of `count` cheats has.
pub fn rows(count: usize) -> usize {
    count.min(PAGE_ROWS)
}

/// What pressing up or down on `row` does, where the list itself must move:
/// the first cheat shown and the row to be on. `None` where the highlight can
/// just go to the next row. Past either end it goes round to the other.
pub fn scrolled(count: usize, first: usize, row: usize, down: bool) -> Option<(usize, usize)> {
    let shown = rows(count);
    if shown == 0 {
        return None;
    }
    let last = count - shown;
    let first = first.min(last);
    if down {
        (row + 1 >= shown).then(|| if first < last { (first + 1, row) } else { (0, 0) })
    } else {
        (row == 0).then(|| if first > 0 { (first - 1, 0) } else { (last, shown - 1) })
    }
}

/// What the page says beside the cheats, of which `first` is at the top.
pub fn about(cheats: &[Cheat], first: usize) -> Text<256> {
    let mut text = Text::of("Press A to turn a cheat on or off, and B to go back.\n\n");
    let on = cheats.iter().filter(|cheat| cheat.on).count();
    if on == 0 {
        text.push("Nothing is on.");
    } else {
        text.number(on);
        text.push(" of ");
        text.number(cheats.len());
        text.push(" on.");
    }
    let shown = rows(cheats.len());
    if cheats.len() > shown {
        text.push("\n\nShowing ");
        text.number(first + 1);
        text.push(" to ");
        text.number(first + shown);
        text.push(" of ");
        text.number(cheats.len());
        text.push(". Keep going up or down for the rest.");
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said<const N: usize>(text: &Text<N>) -> String {
        let units = text.units();
        assert_eq!(units.last(), Some(&0));
        String::from_utf16(&units[..units.len() - 1]).unwrap()
    }

    #[test]
    fn a_short_list_only_goes_round() {
        assert_eq!(rows(3), 3);
        assert_eq!(scrolled(3, 0, 0, true), None);
        assert_eq!(scrolled(3, 0, 2, true), Some((0, 0)));
        assert_eq!(scrolled(3, 0, 1, false), None);
        assert_eq!(scrolled(3, 0, 0, false), Some((0, 2)));
        assert_eq!(scrolled(0, 0, 0, true), None);
    }

    #[test]
    fn a_long_list_moves_under_the_highlight_at_its_edges() {
        assert_eq!(rows(28), PAGE_ROWS);
        assert_eq!(scrolled(28, 0, 9, true), None);
        assert_eq!(scrolled(28, 0, 10, true), Some((1, 10)));
        assert_eq!(scrolled(28, 17, 10, true), Some((0, 0)));
        assert_eq!(scrolled(28, 5, 0, false), Some((4, 0)));
        assert_eq!(scrolled(28, 0, 0, false), Some((17, 10)));
        // Every cheat is reached going down.
        let (mut first, mut row, mut seen) = (0, 0, vec![0]);
        for _ in 0..27 {
            (first, row) = scrolled(28, first, row, true).unwrap_or((first, row + 1));
            seen.push(first + row);
        }
        assert_eq!(seen, (0..28).collect::<Vec<_>>());
    }

    #[test]
    fn the_page_says_what_is_on_and_which_cheats_show() {
        let mut cheats = vec![Cheat::new(false); 3];
        assert!(said(&about(&cheats, 0)).ends_with("Nothing is on."));
        cheats[1].on = true;
        assert!(said(&about(&cheats, 0)).ends_with("1 of 3 on."));
        let cheats = vec![Cheat::new(true); 28];
        assert!(said(&about(&cheats, 2)).ends_with("Showing 3 to 13 of 28. Keep going up or down for the rest."));
    }

    #[test]
    fn long_text_is_cut_and_still_ends() {
        let text: Text<8> = Text::of("Infinite Ammunition");
        assert_eq!(said(&text), "Infinit");
    }
}
