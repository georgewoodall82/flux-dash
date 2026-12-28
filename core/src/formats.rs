//! Just enough of the console's file formats to name a game.

use std::io::{Read, Seek, SeekFrom};

/// Bytes of a file's start that [`xex_title_id`] and [`xbe_header`] need.
pub const HEADER_BYTES: usize = 0x1_0000;
/// Bytes of a content package's start that [`package_header`] needs.
pub const PACKAGE_BYTES: usize = 0x1_0000;

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn utf16(bytes: &[u8], at: usize, length: usize, big_endian: bool) -> String {
    let Some(field) = bytes.get(at..at + length) else {
        return String::new();
    };
    let units = field.chunks_exact(2).map(|pair| {
        let pair = [pair[0], pair[1]];
        if big_endian { u16::from_be_bytes(pair) } else { u16::from_le_bytes(pair) }
    });
    char::decode_utf16(units.take_while(|&u| u != 0))
        .map(|c| c.unwrap_or('?'))
        .collect::<String>()
        .trim()
        .to_string()
}

/// Which pressing of a game this is, which its updates are made for: from the
/// header of an executable or of a package.
pub fn media_id(bytes: &[u8]) -> Option<u32> {
    let id = match bytes.get(..4)? {
        b"XEX2" => be32(bytes, execution_info(bytes)?)?,
        b"CON " | b"LIVE" | b"PIRS" => be32(bytes, 0x354)?,
        _ => return None,
    };
    Some(id).filter(|&id| id != 0)
}

/// Where the execution info of a XEX2 header is.
fn execution_info(bytes: &[u8]) -> Option<usize> {
    const EXECUTION_INFO: u32 = 0x0004_0006;
    if bytes.get(..4)? != b"XEX2" {
        return None;
    }
    let count = be32(bytes, 0x14)?.min(64) as usize;
    let offset = (0..count).find_map(|i| {
        let entry = 0x18 + i * 8;
        (be32(bytes, entry)? == EXECUTION_INFO).then(|| be32(bytes, entry + 4))?
    })?;
    Some(offset as usize)
}

/// The title id in the execution info of a XEX2 header.
pub fn xex_title_id(bytes: &[u8]) -> Option<u32> {
    if bytes.get(..4)? != b"XEX2" {
        return None;
    }
    be32(bytes, execution_info(bytes)? + 0x0c)
}

#[derive(Debug, PartialEq, Eq)]
pub struct XbeHeader {
    pub title_id: u32,
    pub title: String,
}

/// The certificate of an original Xbox executable.
pub fn xbe_header(bytes: &[u8]) -> Option<XbeHeader> {
    if bytes.get(..4)? != b"XBEH" {
        return None;
    }
    let base = le32(bytes, 0x104)?;
    let certificate = le32(bytes, 0x118)?.checked_sub(base)? as usize;
    Some(XbeHeader { title_id: le32(bytes, certificate + 8)?, title: utf16(bytes, certificate + 0x0c, 0x50, false) })
}

/// What a package holds, from its content type.
pub mod content_type {
    /// A game the dashboard installed from its disc.
    pub const INSTALLED_GAME: u32 = 0x0000_4000;
    pub const XBOX_ORIGINAL: u32 = 0x0000_5000;
    pub const GAMES_ON_DEMAND: u32 = 0x0000_7000;
    pub const ARCADE: u32 = 0x000d_0000;
    pub const INDIE: u32 = 0x0200_0000;
    /// Downloadable content; and, under [`super::INDIE_TITLE`], how Xbox
    /// Live Indie Games are kept.
    pub const MARKETPLACE: u32 = 0x0000_0002;
}

/// The title that Indie games are content of.
pub const INDIE_TITLE: u32 = 0x584e_07d2;

/// The file name of the package at `path`, if it is where the console keeps
/// Indie games: `...\584E07D2\00000002\<name>`.
pub fn indie_package(path: &str) -> Option<&str> {
    let mut parts = path.rsplit(['\\', '/']);
    let (name, kind, title) = (parts.next()?, parts.next()?, parts.next()?);
    (!name.is_empty() && kind == "00000002" && title.eq_ignore_ascii_case("584E07D2")).then_some(name)
}

/// The title id an Indie game has of its own, read from the `GameInfo.bin`
/// inside its package: the header gives all of them [`INDIE_TITLE`]. It is what
/// its box art is known by.
pub fn indie_title_id(package: &mut (impl Read + Seek)) -> Option<u32> {
    let mut header = [0; 0x381];
    package.seek(SeekFrom::Start(0)).ok()?;
    package.read_exact(&mut header).ok()?;
    let base = u64::from(be32(&header, 0x340)?).next_multiple_of(0x1000);
    // The package's blocks have a table of hashes before each 170. What is
    // wanted is at the start, before the second.
    let mut block = |number: u32| -> Option<[u8; 0x1000]> {
        let mut block = [0; 0x1000];
        (number < 170).then_some(())?;
        package.seek(SeekFrom::Start(base + (u64::from(number) + 1) * 0x1000)).ok()?;
        package.read_exact(&mut block).ok()?;
        Some(block)
    };
    // The list of files: how many blocks, and the first.
    let count = u32::from(u16::from_le_bytes([header[0x37c], header[0x37d]])).min(16);
    let first = u32::from_le_bytes([header[0x37e], header[0x37f], header[0x380], 0]);
    for number in first..first.saturating_add(count) {
        for entry in block(number)?.chunks_exact(64) {
            let name = entry.get(..usize::from(entry[40] & 0x3f))?;
            // In the root folder.
            if !name.eq_ignore_ascii_case(b"GameInfo.bin") || entry[50..52] != [0xff, 0xff] {
                continue;
            }
            let start = u32::from_le_bytes([entry[47], entry[48], entry[49], 0]);
            let size = be32(entry, 52)? as usize;
            let info = block(start)?;
            return common_title_id(&info[..size.min(info.len())]);
        }
    }
    None
}

/// The title id in a `GameInfo.bin`: the `COMM` part, of parts that are each a
/// name, a length and that many bytes.
fn common_title_id(mut info: &[u8]) -> Option<u32> {
    loop {
        let length = be32(info, 4)? as usize;
        if info.get(..4)? == b"COMM" {
            return be32(info, 8).filter(|&id| id != 0);
        }
        info = info.get(length.checked_add(8)?..)?;
    }
}

/// What the console's Indie game launcher, `Xna_TitleLauncher.xex`, is told:
/// the package's file name and the device it is on. `None` for a name too long
/// for it.
pub fn indie_launch_data(name: &str, device: u32) -> Option<[u8; 52]> {
    let mut data = [0; 52];
    data[..4].copy_from_slice(&0xcafe_babe_u32.to_be_bytes());
    // Its end is marked by a zero byte.
    (name.len() < 0x2c && name.is_ascii()).then(|| data[4..4 + name.len()].copy_from_slice(name.as_bytes()))?;
    data[48..].copy_from_slice(&device.to_be_bytes());
    Some(data)
}

#[derive(Debug, PartialEq, Eq)]
pub struct PackageHeader {
    pub content_type: u32,
    pub title_id: u32,
    pub title: String,
    /// The embedded picture, PNG.
    pub thumbnail: Option<Vec<u8>>,
    /// Which disc of how many it was made from: zeros where it does not say.
    pub disc: u8,
    pub discs: u8,
}

/// The header of a `CON`, `LIVE` or `PIRS` package.
/// The name of the game a package belongs to, which is not always what the
/// package calls itself.
pub fn package_title(bytes: &[u8]) -> Option<String> {
    Some(utf16(bytes, 0x1691, 0x80, true)).filter(|title| !title.is_empty())
}

pub fn package_header(bytes: &[u8]) -> Option<PackageHeader> {
    let magic = bytes.get(..4)?;
    if magic != b"CON " && magic != b"LIVE" && magic != b"PIRS" {
        return None;
    }
    let mut title = utf16(bytes, 0x411, 0x80, true);
    if title.is_empty() {
        title = utf16(bytes, 0x1691, 0x80, true);
    }
    let thumbnail = be32(bytes, 0x1712)
        .filter(|&size| size > 0 && size <= 0x4000)
        .and_then(|size| bytes.get(0x171a..0x171a + size as usize))
        .map(<[u8]>::to_vec);
    let [disc, discs] = bytes.get(0x366..0x368)?.try_into().ok()?;
    Some(PackageHeader { content_type: be32(bytes, 0x344)?, title_id: be32(bytes, 0x360)?, title, thumbnail, disc, discs })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An Indie game's package as far as is read of it: the header, one block
    /// listing the files and one holding `GameInfo.bin`.
    pub(crate) fn indie(title: &str, id: u32) -> Vec<u8> {
        let mut bytes = package(title, content_type::MARKETPLACE, INDIE_TITLE);
        bytes.resize(0xe000, 0);
        bytes[0x340..0x344].copy_from_slice(&0xad0e_u32.to_be_bytes());
        bytes[0x37c] = 1;
        let mut info = b"EXEC\0\0\0\x03abcCOMM\0\0\0\x04".to_vec();
        info.extend(id.to_be_bytes());
        let entry = &mut bytes[0xc000..0xc040];
        entry[..12].copy_from_slice(b"GameInfo.bin");
        entry[40] = 0x40 | 12;
        entry[47] = 1;
        entry[50..52].copy_from_slice(&[0xff, 0xff]);
        entry[52..56].copy_from_slice(&(info.len() as u32).to_be_bytes());
        bytes[0xd000..0xd000 + info.len()].copy_from_slice(&info);
        bytes
    }

    #[test]
    fn reads_the_id_an_indie_game_has_of_its_own() {
        let id = |bytes: Vec<u8>| indie_title_id(&mut std::io::Cursor::new(bytes));
        assert_eq!(id(indie("Climb", 0x5855_0ea6)), Some(0x5855_0ea6));
        // Cut short, or with nothing in it.
        assert_eq!(id(indie("Climb", 0x5855_0ea6)[..0xc800].to_vec()), None);
        assert_eq!(id(package("Climb", content_type::MARKETPLACE, INDIE_TITLE)), None);
    }

    #[test]
    fn knows_an_indie_game_and_how_to_ask_for_it() {
        let path = r"\Device\Harddisk0\Partition1\Content\0000000000000000\584E07D2\00000002\601E4C";
        assert_eq!(indie_package(path), Some("601E4C"));
        assert_eq!(indie_package("/d/Content/0000000000000000/584e07d2/00000002/AB"), Some("AB"));
        // Other games' downloadable content is not one.
        assert_eq!(indie_package(r"d\Content\0000000000000000\545408B8\00000002\AB"), None);
        let data = indie_launch_data("601E4C", 1).unwrap();
        assert_eq!(&data[..11], b"\xca\xfe\xba\xbe601E4C\0");
        assert_eq!(&data[48..], [0, 0, 0, 1]);
        assert!(indie_launch_data(&"A".repeat(43), 1).is_some());
        assert!(indie_launch_data(&"A".repeat(44), 1).is_none());
    }

    pub(crate) fn xex(title_id: u32) -> Vec<u8> {
        let mut bytes = vec![0; 0x60];
        bytes[..4].copy_from_slice(b"XEX2");
        bytes[0x14..0x18].copy_from_slice(&1u32.to_be_bytes());
        bytes[0x18..0x1c].copy_from_slice(&0x0004_0006u32.to_be_bytes());
        bytes[0x1c..0x20].copy_from_slice(&0x40u32.to_be_bytes());
        bytes[0x4c..0x50].copy_from_slice(&title_id.to_be_bytes());
        bytes
    }

    pub(crate) fn xbe(title: &str, title_id: u32) -> Vec<u8> {
        let mut bytes = vec![0; 0x300];
        bytes[..4].copy_from_slice(b"XBEH");
        bytes[0x104..0x108].copy_from_slice(&0x10000u32.to_le_bytes());
        bytes[0x118..0x11c].copy_from_slice(&0x10180u32.to_le_bytes());
        bytes[0x188..0x18c].copy_from_slice(&title_id.to_le_bytes());
        for (i, unit) in title.encode_utf16().enumerate() {
            bytes[0x18c + i * 2..0x18e + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
        bytes
    }

    pub(crate) fn package(title: &str, content_type: u32, title_id: u32) -> Vec<u8> {
        let mut bytes = vec![0; 0x1800];
        bytes[..4].copy_from_slice(b"LIVE");
        bytes[0x344..0x348].copy_from_slice(&content_type.to_be_bytes());
        bytes[0x360..0x364].copy_from_slice(&title_id.to_be_bytes());
        for (i, unit) in title.encode_utf16().enumerate() {
            bytes[0x411 + i * 2..0x413 + i * 2].copy_from_slice(&unit.to_be_bytes());
        }
        bytes
    }

    #[test]
    fn reads_the_title_of_each_format() {
        assert_eq!(xex_title_id(&xex(0x4d53_07e6)), Some(0x4d53_07e6));
        assert_eq!(xbe_header(&xbe("Jet Set", 7)), Some(XbeHeader { title_id: 7, title: "Jet Set".into() }));
        let header = package_header(&package("Castle", content_type::ARCADE, 9)).unwrap();
        assert_eq!((header.title.as_str(), header.title_id, header.content_type), ("Castle", 9, content_type::ARCADE));
    }

    #[test]
    fn damaged_headers_are_refused() {
        for bytes in [&b""[..], b"XEX2", b"XBEH", b"LIVE", &[0xff; 64]] {
            assert_eq!(xex_title_id(bytes), None);
            assert!(xbe_header(bytes).is_none());
            assert!(package_header(bytes).is_none());
        }
        let mut truncated = xex(1);
        truncated.truncate(0x30);
        assert_eq!(xex_title_id(&truncated), None);
    }
}
