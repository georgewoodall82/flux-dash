//! Just enough of the console's file formats to name a game.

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
}

#[derive(Debug, PartialEq, Eq)]
pub struct PackageHeader {
    pub content_type: u32,
    pub title_id: u32,
    pub title: String,
    /// The embedded picture, PNG.
    pub thumbnail: Option<Vec<u8>>,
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
    Some(PackageHeader { content_type: be32(bytes, 0x344)?, title_id: be32(bytes, 0x360)?, title, thumbnail })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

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
