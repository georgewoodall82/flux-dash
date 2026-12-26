//! The avatar's idle animation: the console's own clips, put together into a
//! loop.
//!
//! A clip is what `XamAvatarLoadAnimation` fills: a structure that says how
//! many bits each joint's numbers take, and the frames packed one after
//! another. Each joint has a move, a turn and a scale, all relative to the
//! bind pose.

/// The size of the system's clip structure as far as it is read here.
pub const STRUCTURE_BYTES: usize = 22928;
/// Joints a clip has room for.
const JOINT_LIMIT: usize = 72;
/// Far more frames than a clip has.
const FRAME_LIMIT: u32 = 4096;
/// Where the frames start in a clip's data, after the largest description.
const FIRST_FRAME_BIT: usize = 31600;
/// Frames taken to move from the standing pose into a clip and back.
const BLEND_FRAMES: usize = 10;
/// Frames of the loop a second, the rate the clips are made at.
pub const FRAMES_PER_SECOND: f32 = 20.0;

/// How one joint is moved from where the bind pose has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Move {
    /// A quaternion: x, y, z, w.
    pub turn: [f32; 4],
    pub shift: [f32; 3],
    pub scale: [f32; 3],
}

pub type Pose = Vec<Move>;

/// One of the console's clips, by the parts of its id that differ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClipId {
    pub number: u16,
    /// 1 for the male body, 2 for the female, 3 for either.
    pub body: u16,
}

impl ClipId {
    /// The clip's asset id.
    pub fn guid(self) -> [u8; 16] {
        let mut id = [0, 0x40, 0, 0, 0, 0, 0, 0, 0xC1, 0xC8, 0xF1, 0x09, 0xA1, 0x9C, 0xB2, 0xE0];
        id[4..6].copy_from_slice(&self.number.to_be_bytes());
        id[6..8].copy_from_slice(&self.body.to_be_bytes());
        id
    }

    pub fn name(self) -> String {
        format!("{:04x}-{}", self.number, self.body)
    }
}

const fn clip(number: u16, body: u16) -> ClipId {
    ClipId { number, body }
}

/// The clips of the loop: standing, then the idle moves done between.
pub fn clips(female: bool) -> [ClipId; 3] {
    if female {
        // Looking around, and looking at the nails.
        [clip(3, 3), clip(0x0A, 2), clip(9, 2)]
    } else {
        // Looking around, and looking at a hand.
        [clip(3, 3), clip(0x13, 1), clip(0x26, 1)]
    }
}

/// The widths and grid of one vector of a joint.
#[derive(Clone, Copy)]
struct Channel {
    step: [f32; 3],
    origin: [f32; 3],
    bits: [u32; 3],
}

pub struct Clip {
    frames: u32,
    frame_bits: usize,
    joints: Vec<[Channel; 3]>,
    data: Vec<u8>,
}

impl Clip {
    /// Reads a clip from the system's structure and its data. `None` if they
    /// do not agree with each other.
    pub fn parse(structure: &[u8], data: &[u8]) -> Option<Self> {
        let word = |at: usize| Some(u32::from_be_bytes(structure.get(at..at + 4)?.try_into().ok()?));
        let float = |at: usize| word(at).map(f32::from_bits).filter(|v| v.is_finite());
        let frames = word(22884)?;
        let (count, frame_bits) = (word(4)? as usize, word(8)? as usize);
        if !(1..=FRAME_LIMIT).contains(&frames) || !(1..=JOINT_LIMIT).contains(&count) {
            return None;
        }
        let mut joints = Vec::with_capacity(count);
        let mut total = 0;
        for joint in 0..count {
            let mut channels = [Channel { step: [0.0; 3], origin: [0.0; 3], bits: [0; 3] }; 3];
            for (k, channel) in channels.iter_mut().enumerate() {
                let at = 12 + 156 * joint + 52 * k;
                for i in 0..3 {
                    channel.step[i] = float(at + 4 + 4 * i)?;
                    channel.origin[i] = float(at + 16 + 4 * i)?;
                    channel.bits[i] = word(at + 40 + 4 * i)?;
                    if channel.bits[i] > 24 {
                        return None;
                    }
                    total += channel.bits[i] as usize;
                }
            }
            joints.push(channels);
        }
        if total != frame_bits || (FIRST_FRAME_BIT + frames as usize * frame_bits).div_ceil(8) > data.len() {
            return None;
        }
        Some(Self { frames, frame_bits, joints, data: data.to_vec() })
    }

    pub fn frames(&self) -> usize {
        self.frames as usize
    }

    /// `count` bits from bit `at`, the lowest first.
    fn bits(&self, at: usize, count: u32) -> u32 {
        let mut word = [0u8; 8];
        let from = self.data.get(at / 8..).unwrap_or_default();
        let length = from.len().min(8);
        word[..length].copy_from_slice(&from[..length]);
        ((u64::from_le_bytes(word) >> (at % 8)) & ((1u64 << count) - 1)) as u32
    }

    /// Frame `number`, counted round the clip.
    pub fn pose(&self, number: usize) -> Pose {
        let mut at = FIRST_FRAME_BIT + number % self.frames() * self.frame_bits;
        self.joints
            .iter()
            .map(|channels| {
                let [shift, turn, scale] = channels.map(|channel| {
                    let q = channel.bits.map(|bits| {
                        let value = self.bits(at, bits);
                        at += bits as usize;
                        value
                    });
                    point(&channel, q)
                });
                Move { turn: quaternion(turn), shift, scale }
            })
            .collect()
    }
}

/// The point of the grid with these numbers. The grid packs spheres as
/// closely as they go: every other row is set over and raised.
fn point(channel: &Channel, q: [u32; 3]) -> [f32; 3] {
    let Channel { step, origin, .. } = channel;
    let mut p: [f32; 3] = std::array::from_fn(|i| q[i] as f32 * step[i] + origin[i]);
    if q[1] & 1 != 0 {
        p[2] += step[2] / 3.0;
    }
    if (q[1] ^ q[2]) & 1 != 0 {
        p[0] += step[0] / 2.0;
    }
    p
}

/// The quaternion of a turn stored as its axis, as long as half the angle.
fn quaternion(v: [f32; 3]) -> [f32; 4] {
    let half = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let (sin, cos) = half.sin_cos();
    let k = if half > 1e-6 { sin / half } else { 1.0 };
    [v[0] * k, v[1] * k, v[2] * k, cos]
}

/// The pose `t` of the way from `a` to `b`.
fn blend(a: &Pose, b: &Pose, t: f32) -> Pose {
    let mix = |x: f32, y: f32| x + (y - x) * t;
    a.iter()
        .zip(b)
        .map(|(a, b)| {
            // The nearer of the two ways round.
            let dot: f32 = a.turn.iter().zip(b.turn).map(|(x, y)| x * y).sum();
            let sign = if dot < 0.0 { -1.0 } else { 1.0 };
            let turn: [f32; 4] = std::array::from_fn(|i| mix(a.turn[i], b.turn[i] * sign));
            let length = turn.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
            Move {
                turn: turn.map(|c| c / length),
                shift: std::array::from_fn(|i| mix(a.shift[i], b.shift[i])),
                scale: std::array::from_fn(|i| mix(a.scale[i], b.scale[i])),
            }
        })
        .collect()
}

/// The pieces of the loop, one for each clip. Every piece starts and ends in
/// the first clip's first pose, so any can follow any.
pub fn pieces(clips: &[Clip]) -> Vec<Vec<Pose>> {
    let Some(first) = clips.first() else { return Vec::new() };
    let rest = first.pose(0);
    clips
        .iter()
        .map(|clip| {
            let last = clip.frames() - 1;
            (0..clip.frames())
                .map(|i| {
                    let into = (i.min(last - i) as f32 / BLEND_FRAMES as f32).min(1.0);
                    if into < 1.0 { blend(&rest, &clip.pose(i), into * into * (3.0 - 2.0 * into)) } else { clip.pose(i) }
                })
                .collect()
        })
        .collect()
}

/// Plays the pieces of the loop: standing, a move, standing, the next move,
/// and so on.
#[derive(Default)]
pub struct Player {
    piece: usize,
    /// Frames into the piece, with the part of one towards the next.
    at: f32,
    /// Pieces played to the end.
    turns: usize,
}

impl Player {
    /// Moves on by `dt` seconds. The pose then, between the clips' frames;
    /// `None` without any pieces.
    pub fn advance(&mut self, pieces: &[Vec<Pose>], dt: f32) -> Option<Pose> {
        let mut frames = pieces.get(self.piece)?;
        self.at += dt * FRAMES_PER_SECOND;
        // A piece ends in the pose the next one starts in.
        let length = (frames.len().saturating_sub(1)).max(1) as f32;
        if self.at >= length {
            self.at = (self.at - length).min(1.0);
            self.turns += 1;
            let moves = pieces.len() - 1;
            self.piece = if self.turns % 2 == 0 || moves == 0 { 0 } else { 1 + self.turns / 2 % moves };
            frames = pieces.get(self.piece)?;
        }
        let from = (self.at as usize).min(frames.len().saturating_sub(1));
        let to = (from + 1).min(frames.len().saturating_sub(1));
        Some(blend(frames.get(from)?, frames.get(to)?, self.at.fract()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A clip of one joint whose move has a bit along each side.
    fn small() -> (Vec<u8>, Vec<u8>) {
        let mut structure = vec![0; STRUCTURE_BYTES];
        let mut put = |at: usize, value: u32| structure[at..at + 4].copy_from_slice(&value.to_be_bytes());
        put(22884, 2);
        put(4, 1);
        put(8, 3);
        for i in 0..3 {
            put(12 + 4 + 4 * i, 6.0f32.to_bits());
            put(12 + 40 + 4 * i, 1);
        }
        let mut data = vec![0; FIRST_FRAME_BIT / 8 + 1];
        // The second frame: x = 0, y = 1, z = 0.
        data[FIRST_FRAME_BIT / 8] = 0b010_000;
        (structure, data)
    }

    #[test]
    fn a_clip_is_read_from_its_bits() {
        let (structure, data) = small();
        let clip = Clip::parse(&structure, &data).unwrap();
        assert_eq!(clip.pose(0)[0].shift, [0.0, 0.0, 0.0]);
        assert_eq!(clip.pose(1)[0].shift, [3.0, 6.0, 2.0]);
        assert_eq!(clip.pose(1)[0].turn, [0.0, 0.0, 0.0, 1.0]);
        assert!(Clip::parse(&structure, &data[..100]).is_none());
        assert!(Clip::parse(&structure[..100], &data).is_none());
    }

    #[test]
    fn pieces_start_and_end_in_the_same_pose() {
        let (structure, data) = small();
        let clips = [Clip::parse(&structure, &data).unwrap()];
        let built = pieces(&clips);
        assert_eq!(built[0].first(), built[0].last());
    }

    #[test]
    fn moves_are_played_between_standing() {
        let piece = |length| vec![Pose::new(); length];
        let pieces = [piece(3), piece(4), piece(5)];
        let mut player = Player::default();
        assert!(player.advance(&[], 1.0).is_none());
        let mut played = vec![player.piece];
        for _ in 0..20 {
            assert!(player.advance(&pieces, 1.0 / FRAMES_PER_SECOND).is_some());
            if played.last() != Some(&player.piece) {
                played.push(player.piece);
            }
        }
        assert_eq!(played[..5], [0, 1, 0, 2, 0]);
    }
}
