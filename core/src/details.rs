//! What a game is about, for the list view: a picture from it and a few lines,
//! fetched from Microsoft's store servers along with the covers and kept in
//! the `Details` folder beside the dashboard.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::drive;
use crate::http;
use crate::launchbox;

const PICTURE_LIMIT: usize = 2 << 20;
/// A wide picture from elsewhere may be larger.
const SPARE_LIMIT: usize = 4 << 20;
const CATALOG_LIMIT: usize = 1 << 20;
/// The longest description kept, in characters.
const ABOUT_LIMIT: usize = 620;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Info {
    pub developer: String,
    pub publisher: String,
    pub genre: String,
    /// The day it came out, as `2010-07-06`.
    pub released: String,
    /// Stars out of five in hundredths, and how many people gave them.
    pub rating: u16,
    pub ratings: u32,
    pub about: String,
    /// The picture's file, if the store had one.
    pub picture: Option<PathBuf>,
}

impl Info {
    /// Takes from LaunchBox what is not known.
    pub fn fill(&mut self, theirs: &launchbox::Game) {
        let genre = theirs.genres.split(',').next().unwrap_or_default();
        for (field, other) in [(&mut self.developer, theirs.developer), (&mut self.publisher, theirs.publisher), (&mut self.genre, genre), (&mut self.released, theirs.released), (&mut self.about, theirs.about)] {
            if field.is_empty() {
                *field = other.to_string();
            }
        }
        if self.rating == 0 {
            (self.rating, self.ratings) = (theirs.rating, theirs.ratings);
        }
    }

    /// One `key=value` to a line, with the store's name for the title.
    fn serialize(&self, name: &str) -> String {
        format!(
            "name={name}\ndeveloper={}\npublisher={}\ngenre={}\nreleased={}\nrating={}\nratings={}\nabout={}\n",
            self.developer, self.publisher, self.genre, self.released, self.rating, self.ratings, self.about
        )
    }

    fn parse(text: &str) -> Self {
        let mut info = Self::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            match key {
                "developer" => info.developer = value.into(),
                "publisher" => info.publisher = value.into(),
                "genre" => info.genre = value.into(),
                "released" => info.released = value.into(),
                "rating" => info.rating = value.parse().unwrap_or(0),
                "ratings" => info.ratings = value.parse().unwrap_or(0),
                "about" => info.about = value.into(),
                _ => {}
            }
        }
        info
    }
}

#[derive(Default)]
pub struct Details {
    dir: PathBuf,
    /// What has been read for each title id asked about.
    known: HashMap<u32, Info>,
}

/// The text of the first `<name>` element, its entities resolved.
fn element(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!("<{name}>"))? + name.len() + 2;
    let end = start + xml[start..].find(&format!("</{name}>"))?;
    let text = xml[start..end].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#13;", "").replace("&#xD;", "").replace("&amp;", "&");
    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn file(dir: &Path, title_id: u32, kind: &str) -> PathBuf {
    dir.join(format!("{title_id:08X}.{kind}"))
}

/// The genres among a title's categories.
fn genre(xml: &str) -> String {
    let mut found: Vec<String> = Vec::new();
    for block in xml.split("<category>").skip(1) {
        let block = block.split("</category>").next().unwrap_or_default();
        if element(block, "parentCategoryId").is_none() {
            continue;
        }
        if let Some(name) = element(block, "categoryName")
            && !name.contains("Xbox")
            && !name.contains("Games")
            && !found.contains(&name)
        {
            found.push(name);
        }
    }
    found.truncate(2);
    found.join(", ")
}

fn facts(xml: &str) -> Info {
    let text = |name: &str| element(xml, name).unwrap_or_default();
    let about = description(element(xml, "reducedDescription"), element(xml, "fullDescription"));
    let stars: f32 = text("userRating").parse().unwrap_or(0.0);
    Info {
        developer: text("developerName"),
        publisher: text("publisherName"),
        genre: genre(xml),
        released: text("globalOriginalReleaseDate").chars().take(10).collect(),
        rating: (stars.clamp(0.0, 5.0) * 100.0).round() as u16,
        ratings: text("numberOfRatings").parse().unwrap_or(0),
        about: shortened(&about),
        picture: None,
    }
}

/// The store's reduced description is cut off mid-sentence. The full one is
/// not, but may open with things such as the languages the game speaks: it is
/// taken from where the reduced one starts.
fn description(reduced: Option<String>, full: Option<String>) -> String {
    let reduced = reduced.unwrap_or_default();
    let Some(full) = full else { return reduced };
    let opening: String = reduced.chars().take(40).collect();
    let from = if opening.is_empty() { 0 } else { full.find(&opening).unwrap_or(0) };
    // What the store says about selling it is no description of it.
    const SELLING: [&str; 6] = ["The Games on Demand version supports", "This game supports", "This content supports", "There are no refunds", "For more information, see", "Online features require"];
    let kept: Vec<&str> = full[from..].split_inclusive(". ").filter(|sentence| !SELLING.iter().any(|start| sentence.starts_with(start))).collect();
    let kept = kept.concat();
    // A list of features set out after it reads badly run into one line.
    let end = [" Features -", " Features:", " FEATURES"].iter().filter_map(|head| kept.find(head)).min().unwrap_or(kept.len());
    kept[..end].trim().to_string()
}

/// `about`, or as much of it as ends a sentence within the limit.
fn shortened(about: &str) -> String {
    let Some((end, _)) = about.char_indices().nth(ABOUT_LIMIT) else {
        return about.to_string();
    };
    let kept = &about[..end];
    match kept.rfind(['.', '!', '?']).filter(|&at| at > kept.len() / 2) {
        Some(at) => kept[..=at].to_string(),
        None => format!("{}…", kept.rsplit_once(' ').map_or(kept, |(words, _)| words)),
    }
}

/// The text of the file at `path`, which may still be on its way to the drive.
fn text(path: &Path) -> std::io::Result<String> {
    drive::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// What has been saved for `title_id`, if it has been fetched. What an earlier
/// version saved, only a maker and a description, still shows.
fn saved(dir: &Path, title_id: u32) -> Option<Info> {
    let mut info = match text(&file(dir, title_id, "info")) {
        Ok(text) => Info::parse(&text),
        Err(_) => {
            let text = fs::read_to_string(file(dir, title_id, "txt")).ok()?;
            let (developer, about) = text.split_once('\n').unwrap_or((&text, ""));
            Info { developer: developer.to_string(), about: about.to_string(), ..Info::default() }
        }
    };
    info.picture = picture(dir, title_id);
    Some(info)
}

/// The picture saved for `title_id`, if there is one.
pub fn picture(dir: &Path, title_id: u32) -> Option<PathBuf> {
    Some(file(dir, title_id, "jpg")).filter(|path| drive::exists(path))
}

/// The store's name for `title_id`, if it has been fetched.
pub fn title(dir: &Path, title_id: u32) -> Option<String> {
    let text = text(&file(dir, title_id, "info")).ok()?;
    text.lines().find_map(|line| line.strip_prefix("name=")).filter(|name| !name.is_empty()).map(str::to_string)
}

/// Whether `title_id` is still to be asked about.
pub fn wanted(dir: &Path, title_id: u32) -> bool {
    !drive::exists(&file(dir, title_id, "info"))
}

/// Fetches and saves what the store has for `title_id`, and gives it back
/// with the store's name for the title. When the store could not be asked, nothing is settled
/// and it is asked again another time.
pub fn fetch(store: &Sources, dir: &Path, title_id: u32, spare: Option<&str>) -> Result<(Info, String), String> {
    let product = format!("66acd000-77fe-1000-9115-d802{title_id:08x}");
    let address = format!("{}/marketplacecatalog/v1/product/en-US/{product}?bodytypes=1.3&detailview=detaillevel5&pagenum=1&pagesize=1&stores=1&tiers=2.3&offerfilter=1&producttypes=1.5.18.19.20.21.22.23.30.34.37.46.47.61", store.catalog);
    let answer = http::get(&address, CATALOG_LIMIT).map_err(|error| format!("the catalogue: {error}"))?;
    if answer.status >= 500 {
        return Err(format!("the catalogue gave status {}", answer.status));
    }
    let xml = String::from_utf8_lossy(&answer.body);
    let mut info = facts(&xml);
    let name = element(&xml, "fullTitle").unwrap_or_default();
    let picture = http::get(&format!("{}/content/images/{product}/1033/screenlg1.jpg", store.store), PICTURE_LIMIT).map_err(|error| format!("the store: {error}"))?;
    if picture.status >= 500 {
        return Err(format!("the store gave status {}", picture.status));
    }
    let jpeg = |answer: &http::Response| answer.status == 200 && answer.body.starts_with(&[0xff, 0xd8, 0xff]);
    // Where the store has no picture, `spare` is where another is. Without it
    // the rest still stands.
    let picture = if jpeg(&picture) { Some(picture) } else { spare.and_then(|url| http::get(url, SPARE_LIMIT).ok()).filter(jpeg) };
    let pictured = picture.is_some();
    if let Some(picture) = picture {
        let (to, part) = (file(dir, title_id, "jpg"), file(dir, title_id, "part"));
        drive::file(to.clone(), picture.body, move |bytes| drive::replace(&to, &part, bytes));
    }
    info.picture = pictured.then(|| file(dir, title_id, "jpg"));
    // Written last: its presence says the rest is settled.
    let (to, part) = (file(dir, title_id, "info"), file(dir, title_id, "part"));
    drive::file(to.clone(), info.serialize(&name).into_bytes(), move |bytes| drive::replace(&to, &part, bytes));
    Ok((info, name))
}

impl Details {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, known: HashMap::new() }
    }

    /// What is known of a game.
    pub fn get(&mut self, title_id: u32) -> Info {
        let dir = &self.dir;
        self.known.entry(title_id).or_insert_with(|| saved(dir, title_id).unwrap_or_default()).clone()
    }

    /// Takes what has just been saved for `title_id`, without reading it.
    pub fn put(&mut self, title_id: u32, info: Info) {
        self.known.insert(title_id, info);
    }
}

/// Where the sources are, apart so that tests can stand in for them.
pub struct Sources {
    pub catalog: String,
    pub store: String,
}

impl Default for Sources {
    fn default() -> Self {
        Self { catalog: "http://marketplace-xb.xboxlive.com".into(), store: "http://download.xbox.com".into() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elements_are_read_and_saved_ones_come_back() {
        let xml = "<a><developerName>Cats &amp; Dogs</developerName><reducedDescription>One\n  two &quot;three&quot;</reducedDescription></a>";
        assert_eq!(element(xml, "developerName").as_deref(), Some("Cats & Dogs"));
        assert_eq!(element(xml, "reducedDescription").as_deref(), Some("One two \"three\""));
        assert_eq!(element(xml, "fullDescription"), None);
        let dir = std::env::temp_dir().join(format!("flux-details-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(saved(&dir, 7), None);
        // What the version before this one saved.
        fs::write(file(&dir, 7, "txt"), "Maker\nAbout it").unwrap();
        assert_eq!(saved(&dir, 7), Some(Info { developer: "Maker".into(), about: "About it".into(), ..Info::default() }));
        assert!(wanted(&dir, 7));
        let xml = "<m><userRating>4.50</userRating><numberOfRatings>12</numberOfRatings><globalOriginalReleaseDate>2010-07-06T00:00:00</globalOriginalReleaseDate><category><categoryId>3000</categoryId><categoryName>Game Genres</categoryName></category><category><categoryId>3011</categoryId><categoryName>Shooter</categoryName><parentCategoryId>3027</parentCategoryId></category></m>";
        let info = facts(xml);
        assert_eq!((info.rating, info.ratings, info.released.as_str(), info.genre.as_str()), (450, 12, "2010-07-06", "Shooter"));
        fs::write(file(&dir, 7, "info"), info.serialize("A Name")).unwrap();
        assert_eq!(saved(&dir, 7), Some(info));
        assert_eq!(title(&dir, 7).as_deref(), Some("A Name"));
        let both = description(Some("The story begins here, and then it st".into()), Some("Speaks French. The story begins here, and then it stops.".into()));
        assert_eq!(both, "The story begins here, and then it stops.");
        assert_eq!(description(None, Some("This game supports English. A tale. There are no refunds for this item. For more information, see a page.".into())), "A tale.");
        assert_eq!(description(None, Some("A tale. Features - swords.".into())), "A tale.");
        let long = format!("{} And then more", "A sentence. ".repeat(80));
        assert!(shortened(&long).ends_with("sentence.") && shortened(&long).len() <= ABOUT_LIMIT);
        assert!(!wanted(&dir, 7));
        let _ = fs::remove_dir_all(dir);
    }
}
