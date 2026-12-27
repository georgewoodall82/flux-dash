//! Choosing a game's cover from those XboxUnity has: the list, the small
//! pictures of each front, and fetching the one picked.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::Duration;

use crate::covers::{self, Wrap};
use crate::http;
use crate::input::Button;

/// Covers across the screen, and rows of them.
pub const COLUMNS: usize = 6;
pub const ROWS: usize = 2;
const PAGE: usize = COLUMNS * ROWS;
/// The most a small picture of a front may weigh.
const FRONT_LIMIT: usize = 1 << 20;
/// A whole cover can be over a megabyte.
const PATIENCE: Duration = Duration::from_secs(90);

pub enum Answer {
    Listed(Result<Vec<Wrap>, String>),
    /// The picture of the front of one in the list, if it could be had.
    Front(usize, Option<Vec<u8>>),
}

/// What a button asked of the screen.
#[derive(Debug, PartialEq, Eq)]
pub enum Press {
    Nothing,
    Close,
    /// Take the chosen one.
    Use,
    /// Go back to the cover the game had before one was picked.
    Usual,
}

/// The screen of covers, while it is open.
pub struct Picker {
    /// The game, by what settings know it as, and what it is called.
    pub key: String,
    pub name: String,
    pub title_id: u32,
    pub at: usize,
    pub list: Option<Result<Vec<Wrap>, String>>,
    /// For each in the list, whether its picture came, once it is known.
    pub fronts: Vec<Option<bool>>,
    /// The size of the cover the game has, to mark it among them.
    pub current: Option<u64>,
    /// Whether one was picked for this game before.
    pub picked: bool,
    /// The chosen one is being downloaded.
    pub saving: bool,
    answers: Option<Receiver<Answer>>,
    look: Option<Sender<usize>>,
}

/// The next picture to fetch: from the start of the page being looked at.
fn next(wanted: &[bool], at: usize) -> Option<usize> {
    let start = at / PAGE * PAGE;
    (start..wanted.len()).chain(0..start.min(wanted.len())).find(|&i| wanted[i])
}

/// Sends the list, then the pictures, those being looked at first.
fn browse(unity: String, title_id: u32, known: Option<Vec<Wrap>>, send: Sender<Answer>, look: Receiver<usize>) {
    let list = known.map_or_else(|| covers::list(&unity, title_id), Ok);
    let wraps = list.clone().unwrap_or_default();
    if send.send(Answer::Listed(list)).is_err() {
        return;
    }
    let mut wanted = vec![true; wraps.len()];
    let mut at = 0;
    loop {
        loop {
            match look.try_recv() {
                Ok(now) => at = now,
                Err(TryRecvError::Empty) => break,
                // The screen has been closed.
                Err(TryRecvError::Disconnected) => return,
            }
        }
        let Some(one) = next(&wanted, at) else { return };
        wanted[one] = false;
        let front = http::get(&wraps[one].front, FRONT_LIMIT).ok().filter(|r| r.status == 200 && covers::picture_type(&r.body).is_some());
        if send.send(Answer::Front(one, front.map(|r| r.body))).is_err() {
            return;
        }
    }
}

/// Downloads the cover at `url` to `folder` as `stem`, on a thread of its own.
pub fn save(url: String, folder: PathBuf, stem: String, worker: fn()) -> Option<Receiver<Result<PathBuf, String>>> {
    let (send, done) = mpsc::channel();
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(move || {
            worker();
            let got = match http::get_within(&url, covers::LIMIT, PATIENCE) {
                Ok(answer) if answer.status == 200 => covers::put(&folder, &stem, &answer.body).map_err(|error| error.to_string()),
                Ok(answer) => Err(format!("status {}", answer.status)),
                Err(error) => Err(error.to_string()),
            };
            let _ = send.send(got);
        })
        .ok()?;
    Some(done)
}

impl Picker {
    pub fn new(key: String, name: String, title_id: u32) -> Self {
        Self { key, name, title_id, at: 0, list: None, fronts: Vec::new(), current: None, picked: false, saving: false, answers: None, look: None }
    }

    /// Starts asking for the list, unless it is `known`, and for the pictures.
    pub fn start(&mut self, unity: String, known: Option<Vec<Wrap>>, worker: fn()) {
        let (send, answers) = mpsc::channel();
        let (look, looking) = mpsc::channel();
        let title_id = self.title_id;
        let started = std::thread::Builder::new().stack_size(256 << 10).spawn(move || {
            worker();
            browse(unity, title_id, known, send, looking);
        });
        match started {
            Ok(_) => (self.answers, self.look) = (Some(answers), Some(look)),
            Err(error) => self.list = Some(Err(error.to_string())),
        }
    }

    pub fn poll(&mut self) -> Option<Answer> {
        let answer = self.answers.as_ref()?.try_recv().ok()?;
        match &answer {
            Answer::Listed(list) => {
                self.fronts = vec![None; list.as_ref().map_or(0, Vec::len)];
                self.list = Some(list.clone());
            }
            Answer::Front(at, bytes) => {
                if let Some(front) = self.fronts.get_mut(*at) {
                    *front = Some(bytes.is_some());
                }
            }
        }
        Some(answer)
    }

    pub fn wraps(&self) -> &[Wrap] {
        match &self.list {
            Some(Ok(wraps)) => wraps,
            _ => &[],
        }
    }

    /// The first of those on the screen.
    pub fn first(&self) -> usize {
        self.at / PAGE * PAGE
    }

    pub fn press(&mut self, button: Button) -> Press {
        if button == Button::B {
            return Press::Close;
        }
        if self.saving {
            return Press::Nothing;
        }
        let count = self.wraps().len();
        let last = count.saturating_sub(1);
        let before = self.at;
        match button {
            Button::Left => self.at = self.at.saturating_sub(1),
            Button::Right => self.at = (self.at + 1).min(last),
            Button::Up if self.at >= COLUMNS => self.at -= COLUMNS,
            // Down into a short last row goes to its end.
            Button::Down if self.at / COLUMNS < last / COLUMNS => self.at = (self.at + COLUMNS).min(last),
            Button::Lb | Button::Lt => self.at = self.at.saturating_sub(PAGE),
            Button::Rb | Button::Rt => self.at = (self.at + PAGE).min(last),
            Button::A if count > 0 => return Press::Use,
            Button::X if self.picked => return Press::Usual,
            _ => {}
        }
        if self.at != before
            && let Some(look) = &self.look
        {
            // The thread has gone when there are none left to fetch.
            let _ = look.send(self.at);
        }
        Press::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(count: usize) -> Picker {
        let mut picker = Picker::new("game".into(), "Game".into(), 1);
        let wrap = Wrap { url: String::new(), front: String::new(), official: true, rating: 0.0, year: String::new(), size: 0 };
        picker.list = Some(Ok(vec![wrap; count]));
        picker
    }

    #[test]
    fn moves_about_the_covers_without_leaving_them() {
        let mut picker = with(15);
        picker.press(Button::Left);
        picker.press(Button::Up);
        assert_eq!(picker.at, 0);
        picker.press(Button::Rb);
        assert_eq!((picker.at, picker.first()), (12, 12));
        picker.press(Button::Down);
        assert_eq!(picker.at, 12, "there is no row below");
        picker.press(Button::Up);
        picker.press(Button::Right);
        picker.press(Button::Down);
        assert_eq!(picker.at, 13);
        picker.at = 11;
        picker.press(Button::Down);
        assert_eq!(picker.at, 14, "a short row is reached at its end");
        assert_eq!(picker.press(Button::X), Press::Nothing);
        assert_eq!(picker.press(Button::A), Press::Use);
        assert_eq!(with(0).press(Button::A), Press::Nothing);
    }

    #[test]
    fn fetches_the_pictures_on_screen_first() {
        let mut wanted = vec![true; 30];
        assert_eq!(next(&wanted, 14), Some(12));
        wanted[12..].fill(false);
        assert_eq!(next(&wanted, 14), Some(0));
        assert_eq!(next(&[false; 3], 0), None);
    }
}
