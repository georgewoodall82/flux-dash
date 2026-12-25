//! Controller input turned into button presses with key repeat.

/// Button bits, numbered as XInput numbers them.
pub mod pad {
    pub const UP: u16 = 0x0001;
    pub const DOWN: u16 = 0x0002;
    pub const LEFT: u16 = 0x0004;
    pub const RIGHT: u16 = 0x0008;
    pub const START: u16 = 0x0010;
    pub const BACK: u16 = 0x0020;
    pub const LB: u16 = 0x0100;
    pub const RB: u16 = 0x0200;
    pub const A: u16 = 0x1000;
    pub const B: u16 = 0x2000;
    pub const X: u16 = 0x4000;
    pub const Y: u16 = 0x8000;
}

/// The controller as it is now.
#[derive(Clone, Copy, Debug, Default)]
pub struct PadState {
    pub buttons: u16,
    pub left_x: i16,
    pub left_y: i16,
    pub left_trigger: u8,
    pub right_trigger: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    Lb,
    Rb,
    Lt,
    Rt,
    Start,
    Back,
}

const BUTTONS: [Button; 14] = [
    Button::Up,
    Button::Down,
    Button::Left,
    Button::Right,
    Button::A,
    Button::B,
    Button::X,
    Button::Y,
    Button::Lb,
    Button::Rb,
    Button::Lt,
    Button::Rt,
    Button::Start,
    Button::Back,
];

/// How far the stick must be pushed to press a direction, and how far it must
/// come back to let go: apart, so that a wobble at the edge is one press.
const STICK_THRESHOLD: i16 = 16000;
const STICK_RELEASE: i16 = 10000;
const TRIGGER_THRESHOLD: u8 = 80;
const REPEAT_DELAY: f32 = 0.36;
const REPEAT_PERIOD: f32 = 0.09;

/// How far the stick is pushed towards `direction`.
fn push(state: &PadState, direction: Button) -> i16 {
    match direction {
        Button::Up => state.left_y,
        Button::Down => state.left_y.saturating_neg(),
        Button::Left => state.left_x.saturating_neg(),
        Button::Right => state.left_x,
        _ => 0,
    }
}

/// The one direction the stick presses, given the one it pressed before. A
/// diagonal counts as whichever way it leans furthest.
fn stick_direction(state: &PadState, before: Option<Button>) -> Option<Button> {
    if let Some(direction) = before.filter(|&d| push(state, d) > STICK_RELEASE) {
        return Some(direction);
    }
    [Button::Up, Button::Down, Button::Left, Button::Right]
        .into_iter()
        .filter(|&d| push(state, d) > STICK_THRESHOLD)
        .max_by_key(|&d| push(state, d))
}

fn held(state: &PadState, stick: Option<Button>, button: Button) -> bool {
    let bit = |b: u16| state.buttons & b != 0;
    match button {
        Button::Up => bit(pad::UP) || stick == Some(button),
        Button::Down => bit(pad::DOWN) || stick == Some(button),
        Button::Left => bit(pad::LEFT) || stick == Some(button),
        Button::Right => bit(pad::RIGHT) || stick == Some(button),
        Button::A => bit(pad::A),
        Button::B => bit(pad::B),
        Button::X => bit(pad::X),
        Button::Y => bit(pad::Y),
        Button::Lb => bit(pad::LB),
        Button::Rb => bit(pad::RB),
        Button::Lt => state.left_trigger > TRIGGER_THRESHOLD,
        Button::Rt => state.right_trigger > TRIGGER_THRESHOLD,
        Button::Start => bit(pad::START),
        Button::Back => bit(pad::BACK),
    }
}

/// Buttons repeated while held: the directions and the shoulders.
fn repeats(button: Button) -> bool {
    matches!(button, Button::Up | Button::Down | Button::Left | Button::Right | Button::Lb | Button::Rb | Button::Lt | Button::Rt)
}

#[derive(Default)]
pub struct Input {
    /// Seconds each held button has left before it repeats.
    timers: [Option<f32>; 14],
    stick: Option<Button>,
    started: bool,
}

impl Input {
    /// The presses since the last call, `dt` seconds ago. Buttons already
    /// held at the first call are ignored, so that the press which started
    /// the dashboard does nothing in it.
    pub fn update(&mut self, state: &PadState, dt: f32) -> Vec<Button> {
        let mut presses = Vec::new();
        self.stick = stick_direction(state, self.stick);
        for (i, &button) in BUTTONS.iter().enumerate() {
            if !held(state, self.stick, button) {
                self.timers[i] = None;
                continue;
            }
            match &mut self.timers[i] {
                None => {
                    self.timers[i] = Some(REPEAT_DELAY);
                    if self.started {
                        presses.push(button);
                    }
                }
                Some(left) if repeats(button) => {
                    *left -= dt;
                    if *left <= 0.0 {
                        *left += REPEAT_PERIOD;
                        *left = left.max(0.0);
                        presses.push(button);
                    }
                }
                Some(_) => {}
            }
        }
        self.started = true;
        presses
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_press_is_reported_once_and_directions_repeat() {
        let mut input = Input::default();
        input.update(&PadState::default(), 0.016);
        let down = PadState { buttons: pad::DOWN | pad::A, ..PadState::default() };
        assert_eq!(input.update(&down, 0.016), [Button::Down, Button::A]);
        assert!(input.update(&down, 0.1).is_empty());
        assert_eq!(input.update(&down, 0.3), [Button::Down]);
    }

    #[test]
    fn a_wobbling_or_diagonal_stick_is_one_press() {
        let mut input = Input::default();
        input.update(&PadState::default(), 0.016);
        let stick = |left_x, left_y| PadState { left_x, left_y, ..PadState::default() };
        assert_eq!(input.update(&stick(14000, -20000), 0.016), [Button::Down]);
        // Back under the press threshold, over it again, then leaning right.
        for (x, y) in [(0, -15000), (0, -17000), (21000, -19000)] {
            assert!(input.update(&stick(x, y), 0.016).is_empty());
        }
        assert_eq!(input.update(&stick(30000, -2000), 0.016), [Button::Right]);
    }
}
