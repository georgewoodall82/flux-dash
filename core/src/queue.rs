//! The downloads asked for, as they are kept beside the dashboard, so that
//! those not finished are carried on with the next time it starts.
//!
//! A line holds all that is needed of one: it can be started before the
//! Archive's list or ConsoleMods' has been read.

use std::path::PathBuf;
use std::sync::Arc;

use crate::archive::{Install, Kind, Title};
use crate::homebrew::Package;
use crate::store::{Standing, Wanted};

/// The file, in the dashboard's folder.
pub const FILE: &str = "download-queue.txt";

/// Where a kind stands here is what the file says, so new ones go at the end.
const KINDS: [Kind; 13] = [Kind::Arcade, Kind::Indie, Kind::Disc, Kind::Image, Kind::App, Kind::AddOn, Kind::Update, Kind::Other, Kind::Homebrew, Kind::Emulator, Kind::Dashboard, Kind::Live, Kind::Extra];

/// A download that is to be made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waiting {
    pub title: Title,
    /// The drive it is for, and the drive's name.
    pub root: PathBuf,
    pub drive: String,
    /// A disc image goes to a folder, not a package.
    pub extract: bool,
    pub install: Option<Install>,
}

impl Waiting {
    /// It, as one of all the downloads.
    pub fn wanted(&self, standing: Standing) -> Wanted<'_> {
        Wanted { title: &self.title, root: &self.root, install: self.install.as_ref(), standing }
    }

    fn line(&self) -> String {
        let title = &self.title;
        let flag = |on: bool| if on { "1" } else { "0" }.to_string();
        let install = self.install.clone().unwrap_or_default();
        let mut fields = vec![
            self.drive.clone(),
            self.root.to_string_lossy().into_owned(),
            flag(self.extract),
            install.name,
            install.disk.unwrap_or(0).to_string(),
            install.what.to_string(),
            flag(install.adds),
            KINDS.iter().position(|&kind| kind == title.kind).unwrap_or(0).to_string(),
            title.item.to_string(),
            title.size.to_string(),
            title.game.map(|id| format!("{id:08X}")).unwrap_or_default(),
            title.name.to_string(),
            title.file.to_string(),
        ];
        if let Some(package) = &title.brew {
            fields.extend([package.key.clone(), package.category.clone(), package.version.clone(), package.author.clone(), flag(package.usb)]);
            fields.extend(package.parts.iter().flat_map(|(url, folder)| [url.clone(), folder.to_string_lossy().into_owned()]));
        }
        fields.iter().map(|field| field.replace(['\t', '\r', '\n'], " ")).collect::<Vec<_>>().join("\t")
    }

    fn read(line: &str) -> Option<Waiting> {
        let mut fields = line.split('\t');
        let mut next = || fields.next();
        let (drive, root, extract) = (next()?, next()?, next()? == "1");
        let (name, disk, what, adds) = (next()?, next()?.parse::<u8>().ok()?, next()?, next()? == "1");
        let install = (!name.is_empty()).then(|| Install { name: name.to_string(), disk: (disk > 0).then_some(disk), what: if what == "Multiplayer" { "Multiplayer" } else { "" }, adds });
        let kind = *KINDS.get(next()?.parse::<usize>().ok()?)?;
        let (item, size, game, title, file) = (next()?, next()?.parse().ok()?, u32::from_str_radix(next()?, 16).ok(), next()?, next()?);
        let brew = match next() {
            None => None,
            Some(key) => {
                let (category, version, author, usb) = (next()?, next()?, next()?, next()? == "1");
                let mut parts = Vec::new();
                while let Some(url) = next() {
                    parts.push((url.to_string(), PathBuf::from(next()?)));
                }
                Some(Arc::new(Package { key: key.to_string(), category: category.to_string(), version: version.to_string(), author: author.to_string(), about: String::new(), parts, usb }))
            }
        };
        let title = Title { file: file.to_string().into(), name: title.to_string().into(), kind, item: item.to_string().into(), size, game, brew };
        Some(Waiting { title, root: PathBuf::from(root), drive: drive.to_string(), extract, install })
    }
}

/// The file's text for `downloads`, in the order they are to be made.
pub fn write<'a>(downloads: impl Iterator<Item = &'a Waiting>) -> String {
    downloads.map(|waiting| waiting.line() + "\n").collect()
}

/// Those the text holds. A line that cannot be read is passed over.
pub fn read(text: &str) -> Vec<Waiting> {
    text.lines().filter_map(Waiting::read).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_written_is_read_back() {
        let disc = Waiting {
            title: Title { file: "A Game (USA) (Disc 2).zip".into(), name: "A Game (USA, Disc 2)".into(), kind: Kind::Image, item: "a_part1".into(), size: 7 << 30, game: None, brew: None },
            root: PathBuf::from("usb0:\\"),
            drive: "USB 1".to_string(),
            extract: true,
            install: Some(Install { name: "A Game".to_string(), disk: Some(2), what: "Multiplayer", adds: false }),
        };
        let package = Package { key: "apps/x".into(), category: "Apps".into(), version: "1.0".into(), author: "Me\tand you".into(), about: String::new(), parts: vec![("https://x/a.7z".into(), "Apps/X".into())], usb: true };
        let homebrew = Waiting {
            title: Title { file: "homebrew:apps/x".into(), name: "X".into(), kind: Kind::App, item: "".into(), size: 0, game: Some(0x4d53_07e6), brew: Some(Arc::new(package)) },
            root: PathBuf::from("hdd:\\"),
            drive: "Hard drive".to_string(),
            extract: false,
            install: None,
        };
        let held = read(&(write([&disc, &homebrew].into_iter()) + "a line cut sho"));
        assert_eq!(held.len(), 2);
        assert_eq!(held[0], disc);
        assert_eq!(held[1].title.brew.as_ref().unwrap().author, "Me and you");
        assert_eq!(held[1].title.game, Some(0x4d53_07e6));
        assert_eq!(held[1].title.brew.as_ref().unwrap().parts, homebrew.title.brew.as_ref().unwrap().parts);
    }
}
