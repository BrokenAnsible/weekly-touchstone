//! The magazine, and the finished copy of it in a folder.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::{fs, io};

use jiff::Timestamp;
use jiff::tz::TimeZone;
use maud::Html;
use touchstone_core::Zine;
use touchstone_log::EventLog;

use crate::cover::{self, Art};
use crate::issue::{self, Issue};
use crate::page::{self, Place, issue_file, picture_file};
use crate::{art, text};

/// The files we wrote last time, one on each line.
const LIST: &str = ".touchstone-files";

/// Where your own pictures go.
pub fn art_folder(folder: &Path) -> PathBuf {
    folder.join("art")
}

/// Where the finished copy comes out.
pub fn site_folder(folder: &Path) -> PathBuf {
    folder.join("site")
}

/// Files that are always the same.
pub const FIXED: [(&str, &[u8]); 6] = [
    ("style.css", include_bytes!("assets/style.css")),
    ("zine.js", include_bytes!("assets/zine.js")),
    (
        "fonts/pacifico.woff2",
        include_bytes!("assets/pacifico.woff2"),
    ),
    (
        "fonts/righteous.woff2",
        include_bytes!("assets/righteous.woff2"),
    ),
    ("fonts/mplus.woff2", include_bytes!("assets/mplus.woff2")),
    (
        "fonts/LICENSE.txt",
        include_bytes!("assets/FONTS-LICENSE.txt"),
    ),
];

/// The magazine as the log has it at this moment.
pub struct Magazine<'a> {
    zine: &'a Zine,
    art: PathBuf,
    issues: Vec<Issue>,
}

pub struct Page<'a> {
    pub title: String,
    pub language: &'a str,
    /// The way from here to the top folder.
    pub up: &'a str,
    pub content: Html,
}

impl<'a> Magazine<'a> {
    pub fn read(zine: &'a Zine, folder: &Path, log: &Path) -> Result<Self, Box<dyn Error>> {
        let art = art_folder(folder);
        fs::create_dir_all(&art).map_err(|error| format!("{}: {error}", art.display()))?;
        let mut issues = match log.exists() {
            true => issue::issues(&EventLog::open(log)?, Timestamp::now())?,
            false => Vec::new(),
        };
        // One that lost all its opinions has no pages, but keeps its number.
        issues.retain(|issue| !issue.games.is_empty());
        Ok(Self { zine, art, issues })
    }

    /// Every issue in every language, and where its page is.
    fn places(&self) -> impl Iterator<Item = (String, &Issue, &str)> {
        self.issues.iter().flat_map(|issue| {
            let languages = self.zine.languages.iter();
            languages.map(move |code| (issue_file(issue.number, code), issue, code.as_str()))
        })
    }

    /// Every picture, and where it is on this computer.
    pub fn pictures(&self) -> BTreeMap<String, PathBuf> {
        let mut all = BTreeMap::new();
        for issue in &self.issues {
            for picture in issue.games.iter().flat_map(|game| &game.pictures) {
                all.insert(picture_file(&picture.path), picture.path.clone());
            }
            let covers = self.zine.languages.iter();
            let covers = covers.filter_map(|code| art::cover(&self.art, issue.number, code));
            for path in covers.chain(art::avatar(&self.art, issue.number)) {
                all.insert(art_file(&path), path);
            }
        }
        all
    }

    /// The first page of the website is the newest issue.
    pub fn page(&self, address: &str) -> Option<Page<'_>> {
        let (issue, language, up) = if address == "index.html" {
            (self.issues.last(), self.zine.languages[0].as_str(), "")
        } else {
            let mut places = self.places();
            let (_, issue, language) = places.find(|(name, ..)| name == address)?;
            (Some(issue), language, "../../")
        };
        let Some(issue) = issue else {
            return Some(Page {
                title: "Nothing shipped yet".into(),
                language: "en",
                up,
                content: page::nothing_yet(),
            });
        };
        let art = if let Some(path) = art::cover(&self.art, issue.number, language) {
            Art::Finished(art_file(&path))
        } else if let Some(path) = art::avatar(&self.art, issue.number) {
            Art::Avatar(art_file(&path))
        } else {
            Art::Screenshot
        };
        let place = Place {
            zine: self.zine,
            issues: &self.issues,
            issue,
            language,
            up,
            day: issue.at.to_zoned_datetime(TimeZone::system()).date(),
        };
        let name = self.zine.say(&self.zine.name, language).unwrap_or_default();
        Some(Page {
            title: format!("{name}, {}", text::issue(issue.number, language)),
            language,
            up,
            content: page::issue(&place, &cover::cover(&place, &art)),
        })
    }
}

fn art_file(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("art/{name}")
}

/// Writes the finished copy. What is no longer part of it goes away, such as an opinion that is
/// not shipped any more. Files that did not come from here stay. Returns the files it has.
pub fn build(zine: &Zine, folder: &Path, log: &Path) -> Result<BTreeSet<String>, Box<dyn Error>> {
    let magazine = Magazine::read(zine, folder, log)?;
    if magazine.issues.is_empty() {
        return Err(issue::Refused::NothingShipped.into());
    }
    let mut site = Site {
        folder: site_folder(folder),
        files: BTreeSet::new(),
    };
    for (name, body) in FIXED {
        site.write(name, body)?;
    }
    for (name, path) in magazine.pictures() {
        // Yours may change, but screenshots never do.
        match name.starts_with("art/") {
            true => site.write(&name, &fs::read(&path)?)?,
            false => site.copy(&path, &name)?,
        }
    }
    let issues = magazine.places().map(|(name, ..)| name);
    for name in std::iter::once("index.html".to_string()).chain(issues) {
        if let Some(page) = magazine.page(&name) {
            let html = page::whole(&page.title, page.language, page.up, None, &page.content);
            site.write(&name, html.into_string().as_bytes())?;
        }
    }
    site.tidy()?;
    Ok(site.files)
}

struct Site {
    folder: PathBuf,
    files: BTreeSet<String>,
}

impl Site {
    fn place(&mut self, name: &str) -> io::Result<PathBuf> {
        self.files.insert(name.into());
        let path = self.folder.join(name);
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        Ok(path)
    }

    fn write(&mut self, name: &str, body: &[u8]) -> Result<(), String> {
        let path = self
            .place(name)
            .map_err(|error| format!("{name}: {error}"))?;
        // Leaves alone what is the same, so that uploading it later has less to do.
        if fs::read(&path).is_ok_and(|old| old == body) {
            return Ok(());
        }
        fs::write(&path, body).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Screenshots never change, so one that is there already is the right one.
    fn copy(&mut self, from: &Path, name: &str) -> Result<(), String> {
        let size = |path: &Path| fs::metadata(path).map(|file| file.len());
        let path = self
            .place(name)
            .map_err(|error| format!("{name}: {error}"))?;
        if size(from).is_ok_and(|wanted| size(&path).is_ok_and(|size| size == wanted)) {
            return Ok(());
        }
        let copied = fs::copy(from, &path);
        copied
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", from.display()))
    }

    /// Removes what we wrote before and did not write now.
    fn tidy(&self) -> io::Result<()> {
        let list = self.folder.join(LIST);
        let old = fs::read_to_string(&list).unwrap_or_default();
        for name in old.lines().filter(|name| !self.files.contains(*name)) {
            // The list is ours, but somebody may have changed it.
            let parts: Vec<&str> = name.split('/').collect();
            let is_inside = parts
                .iter()
                .all(|part| !matches!(*part, "" | "." | "..") && !part.contains(['\\', ':']));
            if is_inside {
                // It may be gone already.
                let _ = fs::remove_file(self.folder.join(name));
            }
        }
        let names: Vec<&str> = self.files.iter().map(String::as_str).collect();
        fs::write(&list, names.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::tests::{empty, ship, shot};
    use touchstone_opinion::{Command, tell};

    #[test]
    fn the_folder_has_what_is_shipped_and_nothing_else() {
        let here = empty("site");
        let (path, zine_folder) = (here.join("log.db"), here.join("zine"));
        let zine = Zine {
            languages: vec!["en".into(), "ja".into()],
            ..Zine::default()
        };
        let build = || build(&zine, &zine_folder, &path).unwrap();
        let read = |name: &str| fs::read_to_string(zine_folder.join("site").join(name));

        let nothing = super::build(&zine, &zine_folder, &path).unwrap_err();
        assert!(nothing.to_string().contains("nothing was shipped") && !path.exists());

        let log = EventLog::open(&path).unwrap();
        let one = shot(
            &log,
            &here,
            "one.png",
            &["Gem Hills"],
            "The **best** boss. Really.",
        );
        let two = shot(&log, &here, "two.png", &["Moon <Kart>"], "Too slow");
        shot(&log, &here, "three.png", &["Gem Hills"], "My secret draft");
        ship(&log, &one);
        ship(&log, &two);
        fs::create_dir_all(zine_folder.join("site")).unwrap();
        fs::write(zine_folder.join("site/CNAME"), "mine").unwrap();
        let files = build();
        for name in ["index.html", "1/en/index.html", "1/ja/index.html"] {
            assert!(files.contains(name), "{name}");
        }
        assert_eq!(
            files
                .iter()
                .filter(|name| name.starts_with("pictures/"))
                .count(),
            2
        );
        let all: String = files
            .iter()
            .filter(|name| name.ends_with(".html"))
            .map(|name| read(name).unwrap())
            .collect();
        assert!(all.contains("The best boss") && all.contains("<strong>best</strong>"));
        assert!(all.contains("Moon &lt;Kart&gt;") && all.contains("創刊号"));
        // The finished copy does not ask for changes.
        assert!(!all.contains("hx-get") && !files.contains("htmx.js"));
        // Neither what is not ready, nor where it is on your computer.
        assert!(
            !all.contains("secret") && !all.contains("one.png") && !all.contains("touchstone-zine")
        );

        tell(&log, &two, &Command::UndoShipOpinion).unwrap();
        let picture = zine_folder.join("site").join(picture_file(Path::new(&two)));
        assert!(picture.exists());
        build();
        assert!(!picture.exists() && !read("index.html").unwrap().contains("Kart"));
        assert_eq!(read("CNAME").unwrap(), "mine");
    }

    #[test]
    fn art_is_found_by_its_name() {
        let here = empty("art");
        let (path, folder) = (here.join("log.db"), here.join("zine"));
        let log = EventLog::open(&path).unwrap();
        ship(&log, &shot(&log, &here, "one.png", &["Gem Hills"], "Nice"));
        let cover = |name: &str| {
            if !name.is_empty() {
                fs::write(folder.join("art").join(name), name).unwrap();
            }
            build(&Zine::default(), &folder, &path).unwrap();
            fs::read_to_string(folder.join("site/1/en/index.html")).unwrap()
        };
        assert!(cover("").contains("class=\"shot\""));
        assert!(cover("avatar.svg").contains("../../art/avatar.svg"));
        assert!(cover("avatar-2.png").contains("../../art/avatar.svg"));
        assert!(cover("avatar-1.png").contains("../../art/avatar-1.png"));
        assert!(cover("cover-1-ja.png").contains("avatar-1.png"));
        let finished = cover("cover-1-en.png");
        assert!(finished.contains("cover-1-en.png") && !finished.contains("avatar"));
    }

    #[test]
    fn a_changed_list_cannot_remove_other_files() {
        let here = empty("list");
        let keep = here.join("keep.txt");
        fs::write(&keep, "x").unwrap();
        let folder = here.join("site");
        fs::create_dir_all(&folder).unwrap();
        let absolute = keep.to_string_lossy();
        fs::write(folder.join(LIST), format!("../keep.txt\n{absolute}\n")).unwrap();
        let files = BTreeSet::new();
        Site { folder, files }.tidy().unwrap();
        assert!(keep.exists());
    }
}
