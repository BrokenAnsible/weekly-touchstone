//! Which opinions are in which issue.

use std::collections::HashSet;
use std::fmt;

use jiff::Timestamp;
use touchstone_library::{Kind, Session, is_kind, screenshots};
use touchstone_log::{EventLog, LogError};
use touchstone_opinion::{Headline, Issues, Picture, Stage, pictures};
use touchstone_stats::streams;

#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub number: usize,
    /// When it was finished, or now.
    pub at: Timestamp,
    pub finished: bool,
    /// Interviews first, and then the game you captured most of.
    pub articles: Vec<Article>,
    /// How long you recorded or streamed for it.
    pub seconds: i64,
    pub clips: usize,
}

/// A page of its own.
#[derive(Debug, Clone, PartialEq)]
pub struct Article {
    pub is_interview: bool,
    /// The first tag that is not about the kind of article. It is usually a game.
    pub about: Option<String>,
    /// What you wrote to announce a game.
    pub headline: Option<Headline>,
    /// With what you think of them, in the order they were taken.
    pub pictures: Vec<Picture>,
}

impl Issue {
    pub fn opinions(&self) -> usize {
        self.articles
            .iter()
            .map(|article| article.pictures.len())
            .sum()
    }
}

/// Oldest first. The last one is still open, and is only there if it has something in it.
pub fn issues(log: &EventLog, now: Timestamp) -> Result<Vec<Issue>, LogError> {
    let known = Issues::read(log)?;
    let done = &known.finished;
    let mut shipped = pictures(log)?;
    shipped.retain(|picture| picture.opinion.stage == Stage::Shipped);
    let taken: HashSet<&String> = done.iter().flat_map(|issue| &issue.opinions).collect();
    let played = Played::read(log, now)?;

    let mut all = Vec::new();
    let mut from = Timestamp::MIN;
    for issue in done {
        let inside = shipped
            .iter()
            .filter(|picture| issue.opinions.contains(&picture.name()));
        all.push(played.issue(all.len() + 1, from, issue.at, true, inside));
        from = issue.at;
    }
    let rest = shipped
        .iter()
        .filter(|picture| !taken.contains(&picture.name()));
    let open = played.issue(all.len() + 1, from, now, false, rest);
    if !open.articles.is_empty() {
        all.push(open);
    }
    for issue in &mut all {
        for article in issue
            .articles
            .iter_mut()
            .filter(|article| !article.is_interview)
        {
            let game = article.about.as_deref().unwrap_or_default();
            article.headline = known.headline(issue.number, game).cloned();
        }
    }
    Ok(all)
}

/// What was recorded and streamed, and when.
struct Played {
    times: Vec<(Timestamp, Timestamp)>,
    clips: Vec<Timestamp>,
    /// The game of every screenshot and clip, in small letters.
    captured: Vec<(Timestamp, String)>,
}

impl Played {
    fn read(log: &EventLog, now: Timestamp) -> Result<Self, LogError> {
        let (mut times, mut clips, mut captured) = (Vec::new(), Vec::new(), Vec::new());
        let game = |tags: &[String]| {
            let about = tags.iter().find(|tag| !is_kind(tag));
            about.map(|game| game.to_lowercase())
        };
        let until = |at: Timestamp, seconds: i64| {
            Timestamp::from_second(at.as_second() + seconds.max(0)).unwrap_or(at)
        };
        for started in log.of_type("recording.started")? {
            let id = started.payload["id"].as_str().unwrap_or_default();
            let (Ok(at), Some(session)) = (started.at.parse(), Session::load(log, id)?) else {
                continue;
            };
            if session.kind == Kind::Recording {
                times.push((at, until(at, session.duration_ms / 1000)));
            }
            for clip in session.clips.iter().filter(|clip| !clip.tossed) {
                clips.push(at);
                captured.extend(game(&clip.tags).map(|game| (at, game)));
            }
        }
        // The picture of an article is from a clip, which was counted.
        for shot in screenshots(log)?.iter().filter(|shot| shot.clip.is_none()) {
            if let (Ok(at), Some(game)) = (shot.at.parse(), game(&shot.tags)) {
                captured.push((at, game));
            }
        }
        for stream in streams(log, now)? {
            if stream.connected {
                times.push((stream.at, until(stream.at, stream.seconds)));
            }
        }
        times.sort_unstable();
        Ok(Self {
            times,
            clips,
            captured,
        })
    }

    /// Recording while streaming counts once.
    fn seconds(&self, from: Timestamp, to: Timestamp) -> i64 {
        let (mut total, mut seen) = (0, i64::MIN);
        for (start, end) in &self.times {
            if *start > from && *start <= to {
                let start = start.as_second().max(seen);
                total += (end.as_second() - start).max(0);
                seen = seen.max(end.as_second());
            }
        }
        total
    }

    fn issue<'a>(
        &self,
        number: usize,
        from: Timestamp,
        to: Timestamp,
        finished: bool,
        pictures: impl Iterator<Item = &'a Picture>,
    ) -> Issue {
        let mut articles: Vec<Article> = Vec::new();
        // The clip of an interview always has a page to itself. Other pictures of it join that.
        let has_own_page =
            |picture: &Picture| picture.is_interview() && picture.shot.clip.is_some();
        let (own, other): (Vec<_>, Vec<_>) = pictures.partition(|picture| has_own_page(picture));
        for picture in own.into_iter().chain(other) {
            let (is_interview, about) = (picture.is_interview(), picture.about().cloned());
            let same = |article: &&mut Article| {
                let lower = |name: &Option<String>| name.as_ref().map(|name| name.to_lowercase());
                article.is_interview == is_interview
                    && lower(&article.about) == lower(&about)
                    && !has_own_page(picture)
            };
            match articles.iter_mut().find(same) {
                Some(article) => article.pictures.push(picture.clone()),
                None => articles.push(Article {
                    is_interview,
                    about,
                    headline: None,
                    pictures: vec![picture.clone()],
                }),
            }
        }
        // Pictures without a tag are never the big story.
        articles.sort_by_cached_key(|article| match &article.about {
            _ if article.is_interview => (0, 0, 0),
            None => (2, 0, 0),
            Some(game) => {
                let game = game.to_lowercase();
                let inside = |at: &Timestamp| *at > from && *at <= to;
                let all = self.captured.iter();
                let captured = all
                    .filter(|(at, other)| inside(at) && *other == game)
                    .count();
                (
                    1,
                    usize::MAX - captured,
                    usize::MAX - article.pictures.len(),
                )
            }
        });
        let clips = self.clips.iter().filter(|at| **at > from && **at <= to);
        Issue {
            number,
            at: to,
            finished,
            articles,
            seconds: self.seconds(from, to),
            clips: clips.count(),
        }
    }
}

/// Why something cannot be done now.
#[derive(Debug, PartialEq, Eq)]
pub enum Refused {
    NothingShipped,
    NothingFinished,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::NothingShipped => "nothing was shipped for the next issue yet",
            Self::NothingFinished => "there is no finished issue",
        })
    }
}

impl std::error::Error for Refused {}

/// Closes the open issue, so that what you ship from now on goes into the next. Returns its number.
pub fn finish(log: &EventLog, now: Timestamp) -> Result<usize, Box<dyn std::error::Error>> {
    let open = issues(log, now)?.pop().filter(|issue| !issue.finished);
    let open = open.ok_or(Refused::NothingShipped)?;
    let pictures = open.articles.iter().flat_map(|article| &article.pictures);
    let names: Vec<String> = pictures.map(Picture::name).collect();
    Issues::finish(log, open.number, &names)?;
    Ok(open.number)
}

/// Opens the last finished issue again. What was shipped since then joins it. Returns its number.
pub fn reopen(log: &EventLog) -> Result<usize, Box<dyn std::error::Error>> {
    let number = Issues::read(log)?.finished.len();
    if number == 0 {
        return Err(Refused::NothingFinished.into());
    }
    Issues::reopen(log, number)?;
    Ok(number)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;
    use touchstone_library::{log_article, tag_screenshot};
    use touchstone_opinion::{Command, tell};

    /// Takes a screenshot, and writes about it.
    pub fn shot(log: &EventLog, folder: &Path, name: &str, tags: &[&str], words: &str) -> String {
        let path = folder.join(name);
        std::fs::write(&path, name).unwrap();
        let path = path.to_string_lossy().into_owned();
        let details = json!({ "path": path, "tags": tags });
        let stream = format!("screenshot:{path}");
        log.append(&stream, 0, "screenshot.taken", &details)
            .unwrap();
        tell(log, &path, &Command::AddOpinion(words.into())).unwrap();
        path
    }

    pub fn ship(log: &EventLog, path: &str) {
        tell(log, path, &Command::ShipOpinion).unwrap();
    }

    pub fn empty(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("touchstone-zine-{name}"));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    #[test]
    fn what_you_ship_goes_into_the_open_issue() {
        let folder = empty("issues");
        let log = EventLog::in_memory().unwrap();
        let now = Timestamp::now;
        let refused = |result: Result<usize, Box<dyn std::error::Error>>| {
            *result.unwrap_err().downcast::<Refused>().unwrap()
        };
        let shot = |name, tags: &[&str]| shot(&log, &folder, name, tags, "Nice");

        let moon = shot("a.png", &["Moon Kart", "Boss Run"]);
        assert!(issues(&log, now()).unwrap().is_empty());
        assert_eq!(refused(finish(&log, now())), Refused::NothingShipped);
        assert_eq!(refused(reopen(&log)), Refused::NothingFinished);

        ship(&log, &moon);
        ship(&log, &shot("b.png", &["Gem Hills"]));
        ship(&log, &shot("c.png", &["gem hills"]));
        let all = issues(&log, now()).unwrap();
        let names = |issue: &Issue| -> Vec<(Option<String>, usize)> {
            let articles = issue.articles.iter();
            articles
                .map(|a| (a.about.clone(), a.pictures.len()))
                .collect()
        };
        let first = [(Some("Gem Hills".into()), 2), (Some("Moon Kart".into()), 1)];
        assert_eq!((all.len(), all[0].finished), (1, false));
        assert_eq!(names(&all[0]), first);

        assert_eq!(finish(&log, now()).unwrap(), 1);
        assert_eq!(refused(finish(&log, now())), Refused::NothingShipped);
        ship(&log, &shot("d.png", &[]));
        // Fixing something in an old issue keeps it there.
        tell(&log, &moon, &Command::UndoShipOpinion).unwrap();
        assert_eq!(issues(&log, now()).unwrap()[0].opinions(), 2);
        ship(&log, &moon);
        let all = issues(&log, now()).unwrap();
        assert_eq!(names(&all[0]), first);
        assert_eq!(names(&all[1]), [(None, 1)]);
        assert_eq!((all[0].finished, all[1].finished), (true, false));

        assert_eq!(reopen(&log).unwrap(), 1);
        let all = issues(&log, now()).unwrap();
        assert_eq!((all.len(), all[0].opinions()), (1, 4));
    }

    #[test]
    fn interviews_come_first() {
        let folder = empty("interviews");
        let log = EventLog::in_memory().unwrap();
        let add = |name, tags: &[&str]| {
            let path = shot(&log, &folder, name, tags, "Nice");
            ship(&log, &path);
            path
        };
        for name in ["a.png", "b.png"] {
            add(name, &["Gem Hills"]);
        }
        add("c.png", &["interview", "Robin"]);
        for (name, clip) in [("one.png", 1), ("two.png", 2)] {
            let path = folder.join(name);
            std::fs::write(&path, name).unwrap();
            log_article(&log, &path, "r", clip, 0).unwrap();
            let name = path.to_string_lossy();
            let tags = ["Interview".to_string(), "Robin".to_string()];
            tag_screenshot(&log, &name, &tags).unwrap();
            tell(&log, &name, &Command::AddOpinion("Hi".into())).unwrap();
            ship(&log, &name);
        }
        let issue = issues(&log, Timestamp::now()).unwrap().remove(0);
        let all = issue.articles.iter().map(|article| {
            let about = article.about.as_deref().unwrap_or_default();
            (article.is_interview, about, article.pictures.len())
        });
        // Each clip has a page, and the screenshot is with the first of them.
        let expected = [
            (true, "Robin", 2),
            (true, "Robin", 1),
            (false, "Gem Hills", 2),
        ];
        assert_eq!(all.collect::<Vec<_>>(), expected);
    }

    #[test]
    fn the_game_you_played_most_leads_with_your_headline() {
        let folder = empty("headline");
        let log = EventLog::in_memory().unwrap();
        for name in ["a.png", "b.png"] {
            ship(&log, &shot(&log, &folder, name, &["Gem Hills"], "Nice"));
        }
        // Only one opinion, but three screenshots.
        ship(&log, &shot(&log, &folder, "c.png", &["Moon Kart"], "Fast"));
        for name in ["d.png", "e.png"] {
            shot(&log, &folder, name, &["moon kart"], "Later");
        }
        let headline = Headline {
            title: "To the moon".into(),
            promo: "And back".into(),
        };
        Issues::write_headline(&log, 1, "Moon Kart", &headline).unwrap();
        let issue = issues(&log, Timestamp::now()).unwrap().remove(0);
        let first = &issue.articles[0];
        assert_eq!(first.about.as_deref(), Some("Moon Kart"));
        assert_eq!(first.headline.as_ref(), Some(&headline));
        assert_eq!(issue.articles[1].headline, None);
    }

    #[test]
    fn time_is_counted_once() {
        let at = |second| Timestamp::from_second(second).unwrap();
        let played = Played {
            times: vec![
                (at(0), at(100)),
                (at(50), at(80)),
                (at(90), at(200)),
                (at(500), at(600)),
            ],
            clips: vec![],
            captured: vec![],
        };
        assert_eq!(played.seconds(at(-1), at(300)), 200);
        assert_eq!(played.seconds(at(300), at(900)), 100);
    }
}
