//! Which opinions are in which issue.

use std::collections::HashSet;
use std::fmt;

use jiff::Timestamp;
use serde_json::json;
use touchstone_library::{Kind, Session};
use touchstone_log::{Event, EventLog, LogError};
use touchstone_opinion::{Picture, Stage, pictures};
use touchstone_stats::streams;

const STREAM: &str = "zine";

#[derive(Debug, Clone, PartialEq)]
pub struct Issue {
    pub number: usize,
    /// When it was finished, or now.
    pub at: Timestamp,
    pub finished: bool,
    /// The one with the most opinions first.
    pub games: Vec<Game>,
    /// How long you recorded or streamed for it.
    pub seconds: i64,
    pub clips: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    /// The first tag. Without one, there is no name.
    pub name: Option<String>,
    /// With what you think of them, in the order they were taken.
    pub pictures: Vec<Picture>,
}

impl Issue {
    pub fn opinions(&self) -> usize {
        self.games.iter().map(|game| game.pictures.len()).sum()
    }
}

struct Finished {
    at: Timestamp,
    opinions: Vec<String>,
}

fn finished(events: &[Event]) -> Vec<Finished> {
    let mut issues = Vec::new();
    for event in events {
        match event.kind.as_str() {
            "zine.issue_finished" => {
                let names = event.payload["opinions"].as_array().into_iter().flatten();
                issues.push(Finished {
                    at: event.at.parse().unwrap_or(Timestamp::UNIX_EPOCH),
                    opinions: names
                        .filter_map(|name| Some(name.as_str()?.into()))
                        .collect(),
                });
            }
            "zine.issue_reopened" => {
                issues.pop();
            }
            _ => {}
        }
    }
    issues
}

/// Oldest first. The last one is still open, and is only there if it has something in it.
pub fn issues(log: &EventLog, now: Timestamp) -> Result<Vec<Issue>, LogError> {
    let done = finished(&log.stream(STREAM)?);
    let mut shipped = pictures(log)?;
    shipped.retain(|picture| picture.opinion.stage == Stage::Shipped);
    let taken: HashSet<&String> = done.iter().flat_map(|issue| &issue.opinions).collect();
    let played = Played::read(log, now)?;

    let mut all = Vec::new();
    let mut from = Timestamp::MIN;
    for issue in &done {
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
    if !open.games.is_empty() {
        all.push(open);
    }
    Ok(all)
}

/// What was recorded and streamed, and when.
struct Played {
    times: Vec<(Timestamp, Timestamp)>,
    clips: Vec<Timestamp>,
}

impl Played {
    fn read(log: &EventLog, now: Timestamp) -> Result<Self, LogError> {
        let (mut times, mut clips) = (Vec::new(), Vec::new());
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
            let kept = session.clips.iter().filter(|clip| !clip.tossed);
            clips.extend(kept.map(|_| at));
        }
        for stream in streams(log, now)? {
            if stream.connected {
                times.push((stream.at, until(stream.at, stream.seconds)));
            }
        }
        times.sort_unstable();
        Ok(Self { times, clips })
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
        let mut games: Vec<Game> = Vec::new();
        for picture in pictures {
            let name = picture.tags.first().cloned();
            let same = |game: &&mut Game| {
                let lower = |name: &Option<String>| name.as_ref().map(|name| name.to_lowercase());
                lower(&game.name) == lower(&name)
            };
            match games.iter_mut().find(same) {
                Some(game) => game.pictures.push(picture.clone()),
                None => games.push(Game {
                    name,
                    pictures: vec![picture.clone()],
                }),
            }
        }
        // Pictures without a tag are never the big story.
        games.sort_by_key(|game| (game.name.is_none(), usize::MAX - game.pictures.len()));
        let clips = self.clips.iter().filter(|at| **at > from && **at <= to);
        Issue {
            number,
            at: to,
            finished,
            games,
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
    let pictures = open.games.iter().flat_map(|game| &game.pictures);
    let names: Vec<String> = pictures.map(Picture::name).collect();
    let details = json!({ "number": open.number, "opinions": names });
    append(log, "zine.issue_finished", &details)?;
    Ok(open.number)
}

/// Opens the last finished issue again. What was shipped since then joins it. Returns its number.
pub fn reopen(log: &EventLog) -> Result<usize, Box<dyn std::error::Error>> {
    let number = finished(&log.stream(STREAM)?).len();
    if number == 0 {
        return Err(Refused::NothingFinished.into());
    }
    append(log, "zine.issue_reopened", &json!({ "number": number }))?;
    Ok(number)
}

fn append(log: &EventLog, kind: &str, details: &serde_json::Value) -> Result<(), LogError> {
    let version = log.stream(STREAM)?.last().map_or(0, |event| event.version);
    log.append(STREAM, version, kind, details)?;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::Path;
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
            let games = issue.games.iter();
            games.map(|g| (g.name.clone(), g.pictures.len())).collect()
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
        };
        assert_eq!(played.seconds(at(-1), at(300)), 200);
        assert_eq!(played.seconds(at(300), at(900)), 100);
    }
}
