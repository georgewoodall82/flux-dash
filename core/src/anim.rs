//! Values that glide to their targets.

/// A value that approaches its target exponentially.
#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    pub value: f32,
    pub target: f32,
    pub rate: f32,
}

impl Smooth {
    pub fn new(value: f32, rate: f32) -> Self {
        Self { value, target: value, rate }
    }

    /// Jumps to `value`.
    pub fn set(&mut self, value: f32) {
        self.value = value;
        self.target = value;
    }

    /// Advances `dt` seconds. True while the value is still moving, the last
    /// step included.
    pub fn step(&mut self, dt: f32) -> bool {
        if self.value == self.target {
            return false;
        }
        let blend = 1.0 - (-self.rate * dt).exp();
        self.value += (self.target - self.value) * blend;
        if (self.target - self.value).abs() < 0.002 {
            self.value = self.target;
        }
        true
    }
}
