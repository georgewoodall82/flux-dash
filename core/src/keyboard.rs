//! An on-screen keyboard, for naming things with the controller.

use crate::input::Button;

/// The keys, row by row. The last row is the words below them.
pub const ROWS: [&str; 4] = ["1234567890", "qwertyuiop", "asdfghjkl'", "zxcvbnm-.&"];
pub const WORDS: [&str; 4] = ["Shift", "Space", "Delete", "Done"];
/// The longest a name may be.
const LIMIT: usize = 60;

#[derive(Debug)]
pub struct Keyboard {
    pub text: String,
    pub row: usize,
    pub column: usize,
    pub shift: bool,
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
        Self { text: text.to_string(), row: 1, column: 0, shift: false, capitals: true }
    }

    /// For what has to be typed letter for letter, such as a password.
    pub fn exact(text: &str) -> Self {
        Self { capitals: false, ..Self::new(text) }
    }

    fn width(row: usize) -> usize {
        ROWS.get(row).map_or(WORDS.len(), |keys| keys.chars().count())
    }

    /// The key at `column` of a row of letters, as it would be typed now.
    pub fn key(&self, row: usize, column: usize) -> Option<char> {
        let key = ROWS.get(row)?.chars().nth(column)?;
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
        let width = Self::width(self.row);
        match button {
            Button::Left => self.column = (self.column + width - 1) % width,
            Button::Right => self.column = (self.column + 1) % width,
            Button::Up | Button::Down => {
                let rows = ROWS.len() + 1;
                let row = (self.row + if button == Button::Up { rows - 1 } else { 1 }) % rows;
                // To the key most nearly under this one.
                self.column = (self.column * 2 + 1) * Self::width(row) / (width * 2);
                self.row = row;
            }
            Button::A => match self.key(self.row, self.column) {
                Some(key) => {
                    self.add(key);
                    self.shift = false;
                }
                None => match self.column {
                    0 => self.shift = !self.shift,
                    1 => self.add(' '),
                    2 => {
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
            Button::Start => return Typed::Done,
            Button::B | Button::Back => return Typed::Cancelled,
            _ => {}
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
        keys.column = 3;
        assert_eq!(keys.press(Button::A), Typed::Done);
        assert_eq!(keys.press(Button::B), Typed::Cancelled);
        let mut password = Keyboard::exact("");
        password.press(Button::A);
        assert_eq!(password.text, "q");
    }
}
