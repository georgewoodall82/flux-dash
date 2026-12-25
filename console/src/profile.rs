//! The signed-in profile's name, score and picture.

use flux_core::platform::Profile;
use xbox360::sys::xam::{self, UserData, UserIndex};
use xbox360::xam::user;

/// Profile settings: the gamerscore, and which gamer picture is chosen.
const GAMERSCORE: u32 = 0x1004_0006;
const PICTURE_KEY: u32 = 0x4064_000F;
/// The tile type of a gamer picture named by its key setting.
const TILE_BY_KEY: u32 = 0xC;
/// The title the dashboard reads tiles as.
const DASHBOARD_TITLE: u32 = 0xFFFE_07D1;
/// Bytes of one setting in the result of a read, and where its value is.
const SETTING: usize = 40;
const SETTING_ID: usize = 16;
const SETTING_DATA: usize = 24;
/// Far more than a 64 by 64 PNG.
const PICTURE_LIMIT: usize = 64 << 10;

pub fn read(slot: UserIndex) -> Option<Profile> {
    let tag = user::gamertag(slot).ok()?;
    let mut profile = Profile { name: String::from_utf16_lossy(tag.units()), ..Profile::default() };
    settings(slot, &mut profile);
    Some(profile)
}

/// Fills in what the profile's settings tell. They are left out when they
/// cannot be read.
fn settings(slot: UserIndex, profile: &mut Profile) -> Option<()> {
    let ids = [GAMERSCORE, PICTURE_KEY];
    let count = ids.len() as u32;
    let mut size = 0u32;
    // SAFETY: without a buffer only `size` is written.
    let _ = unsafe {
        xam::XamUserReadProfileSettings(0, slot, 0, core::ptr::null(), count, ids.as_ptr(), &mut size, core::ptr::null_mut(), core::ptr::null_mut())
    };
    if size == 0 || size > 1 << 16 {
        return None;
    }
    // Eight-byte units, for the alignment of what XAM writes.
    let mut buffer = vec![0u64; (size as usize).div_ceil(8)];
    // SAFETY: the buffer holds `size` bytes and all pointers outlive the
    // synchronous call.
    unsafe {
        xam::XamUserReadProfileSettings(0, slot, 0, core::ptr::null(), count, ids.as_ptr(), &mut size, buffer.as_mut_ptr().cast(), core::ptr::null_mut())
    }
    .result()
    .ok()?;

    let base = buffer.as_ptr().cast::<u8>();
    // SAFETY: the buffer holds `buffer.len() * 8` initialised bytes.
    let bytes = unsafe { core::slice::from_raw_parts(base, buffer.len() * 8) };
    let word = |at: usize| bytes.get(at..at + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    // The result is a count and the address of that many settings.
    let found = word(0)?.min(count) as usize;
    let first = (word(4)? as usize).checked_sub(base as usize)?;
    for setting in (0..found).map(|n| first + n * SETTING) {
        if setting + SETTING > bytes.len() {
            break;
        }
        match word(setting + SETTING_ID)? {
            GAMERSCORE => profile.gamerscore = word(setting + SETTING_DATA + 8)?,
            PICTURE_KEY => {
                // SAFETY: the value lies inside the buffer (checked above)
                // at a multiple of eight bytes.
                let key = unsafe { &*base.add(setting + SETTING_DATA).cast::<UserData>() };
                if key.data_type == UserData::UNICODE {
                    profile.picture = picture(slot, key);
                }
            }
            _ => {}
        }
    }
    Some(())
}

fn picture(slot: UserIndex, key: &UserData) -> Option<Vec<u8>> {
    let mut png = vec![0u8; PICTURE_LIMIT];
    let mut size = PICTURE_LIMIT as u32;
    // SAFETY: `png` holds `size` bytes, and the key and its string live in
    // the caller's buffer through the synchronous call.
    unsafe {
        xam::XamReadTileEx(TILE_BY_KEY, DASHBOARD_TITLE, 0, slot, 0, key, png.as_mut_ptr(), &mut size, core::ptr::null_mut())
    }
    .result()
    .ok()?;
    png.truncate(size as usize);
    png.starts_with(b"\x89PNG").then_some(png)
}
