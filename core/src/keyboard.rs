//! An on-screen keyboard, for naming things with the controller.

use crate::input::Button;

/// The keys, row by row. The last row is the words below them.
pub const ROWS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm-.&"];
/// The same places, as marks: what an email address or a password needs.
pub const MARKS: [&str; 4] = ["!@#$%^&*()", "[]{}<>\\|/~`", "-_=+;:'\",.", "@._-+=!?:/"];
pub const WORDS: [&str; 5] = ["Shift", "Marks", "Space", "Delete", "Done"];
/// The longest a name may be.
const LIMIT: usize = 60;

#[derive(Debug)]
pub struct Keyboard {
    pub text: String,
    pub row: usize,
    pub column: usize,
    pub shift: bool,
    /// Whether the keys are the marks.
    pub marks: bool,
    /// Whether what is typed is hidden, as a password is, unless `reveal`.
    pub hidden: bool,
    pub reveal: bool,
    /// Whether words are given capitals, as names are.
    capitals: bool,
}

/// What a press came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Typed {
    More,
    Done,
    Cancelled,
}

impl Keyboard {
    pub fn new(text: &str) -> Self {
        Self { text: text.to_string(), row: 1, column: 0, shift: false, marks: false, hidden: false, reveal: false, capitals: true }
    }

    /// For what has to be typed letter for letter, such as an email address.
    pub fn exact(text: &str) -> Self {
        Self { capitals: false, ..Self::new(text) }
    }

    /// For a password: letter for letter, and shown as dots.
    pub fn secret(text: &str) -> Self {
        Self { hidden: true, ..Self::exact(text) }
    }

    /// What the field shows of what is typed.
    pub fn shown(&self) -> String {
        if self.hidden && !self.reveal { "\u{2022}".repeat(self.text.chars().count()) } else { self.text.clone() }
    }

    fn width(&self, row: usize) -> usize {
        self.keys(row).map_or(WORDS.len(), |keys| keys.chars().count())
    }

    /// The keys of a row, letters or marks.
    fn keys(&self, row: usize) -> Option<&'static str> {
        if self.marks { MARKS.get(row).copied() } else { ROWS.get(row).copied() }
    }

    /// The key at `column` of a row, as it would be typed now.
    pub fn key(&self, row: usize, column: usize) -> Option<char> {
        let key = self.keys(row)?.chars().nth(column)?;
        if self.marks {
            return Some(key);
        }
        // A name starts with a capital, and so does each word of it.
        let capital = self.shift != (self.capitals && (self.text.is_empty() || self.text.ends_with(' ')));
        Some(if capital { key.to_ascii_uppercase() } else { key })
    }

    fn add(&mut self, key: char) {
        if self.text.chars().count() < LIMIT {
            self.text.push(key);
        }
    }

    pub fn press(&mut self, button: Button) -> Typed {
        let width = self.width(self.row);
        match button {
            Button::Left => self.column = (self.column + width - 1) % width,
            Button::Right => self.column = (self.column + 1) % width,
            Button::Up | Button::Down => {
                let rows = ROWS.len() + 1;
                let row = (self.row + if button == Button::Up { rows - 1 } else { 1 }) % rows;
                // To the key most nearly under this one.
                self.column = (self.column * 2 + 1) * self.width(row) / (width * 2);
                self.row = row;
            }
            Button::A => match self.key(self.row, self.column) {
                Some(key) => {
                    self.add(key);
                    self.shift = false;
                }
                None => match self.column {
                    0 => self.shift = !self.shift,
                    1 => self.marks = !self.marks,
                    2 => self.add(' '),
                    3 => {
                        self.text.pop();
                    }
                    _ => return Typed::Done,
                },
            },
            Button::X => {
                self.text.pop();
            }
            Button::Y => self.add(' '),
            Button::Lt | Button::Lb => self.shift = !self.shift,
            Button::Rb | Button::Rt => self.reveal = !self.reveal,
            Button::Start => return Typed::Done,
            Button::B | Button::Back => return Typed::Cancelled,
        }
        Typed::More
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_a_name_with_capitals_and_finishes() {
        let mut keys = Keyboard::new("");
        // q on the row it starts on, then over to the words.
        keys.press(Button::A);
        keys.press(Button::A);
        assert_eq!(keys.text, "Qq");
        keys.press(Button::Y);
        keys.press(Button::A);
        assert_eq!(keys.text, "Qq Q");
        keys.press(Button::X);
        assert_eq!(keys.text, "Qq ");
        keys.press(Button::Up);
        keys.press(Button::Up);
        assert_eq!(keys.row, ROWS.len());
        keys.column = 4;
        assert_eq!(keys.press(Button::A), Typed::Done);
        assert_eq!(keys.press(Button::B), Typed::Cancelled);
        let mut password = Keyboard::exact("");
        password.press(Button::A);
        assert_eq!(password.text, "q");
    }

    #[test]
    fn types_marks_and_hides_a_password() {
        let mut keys = Keyboard::secret("");
        // To the marks: down to the words, over to the second, press it.
        keys.row = ROWS.len();
        keys.column = 1;
        keys.press(Button::A);
        assert!(keys.marks);
        // The last row of marks starts with the @ of an address.
        keys.row = 3;
        keys.column = 0;
        keys.press(Button::A);
        assert_eq!(keys.text, "@");
        assert_eq!(keys.shown(), "\u{2022}");
        keys.press(Button::Rb);
        assert_eq!(keys.shown(), "@");
        // Letters again.
        keys.row = ROWS.len();
        keys.column = 1;
        keys.press(Button::A);
        assert!(!keys.marks);
    }
}
