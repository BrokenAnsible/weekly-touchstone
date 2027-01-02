//! What the log says about the issues of the magazine: which are finished, and the headlines you
//! wrote for the games in them.

use std::collections::HashMap;

use jiff::Timestamp;
use serde_json::{Value, json};
use touchstone_log::{EventLog, LogError};

const STREAM: &str = "zine";

pub struct Finished {
    pub at: Timestamp,
    /// The names of the pictures in it.
    pub opinions: Vec<String>,
}

/// How a game is announced.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Headline {
    pub title: String,
    /// A line that makes people want to read it.
    pub promo: String,
}

#[derive(Default)]
pub struct Issues {
    /// Oldest first.
    pub finished: Vec<Finished>,
    /// By the number of the issue, and the game in small letters.
    headlines: HashMap<(usize, String), Headline>,
}

impl Issues {
    pub fn read(log: &EventLog) -> Result<Self, LogError> {
        let mut issues = Self::default();
        for event in log.stream(STREAM)? {
            let text = |key: &str| event.payload[key].as_str().unwrap_or_default().to_string();
            match event.kind.as_str() {
                "zine.issue_finished" => {
                    let names = event.payload["opinions"].as_array().into_iter().flatten();
                    issues.finished.push(Finished {
                        at: event.at.parse().unwrap_or(Timestamp::UNIX_EPOCH),
                        opinions: names
                            .filter_map(|name| Some(name.as_str()?.into()))
                            .collect(),
                    });
                }
                "zine.issue_reopened" => {
                    issues.finished.pop();
                }
                "zine.headline_written" => {
                    let number = event.payload["issue"].as_u64().unwrap_or_default() as usize;
                    let headline = Headline {
                        title: text("title"),
                        promo: text("promo"),
                    };
                    let place = (number, text("game").to_lowercase());
                    issues.headlines.insert(place, headline);
                }
                _ => {}
            }
        }
        Ok(issues)
    }

    /// The number of the issue a picture is in, or will be.
    pub fn issue_of(&self, picture: &str) -> usize {
        let inside = |issue: &Finished| issue.opinions.iter().any(|name| name == picture);
        let place = self.finished.iter().position(inside);
        place.unwrap_or(self.finished.len()) + 1
    }

    /// The one you wrote. An empty title is none.
    pub fn headline(&self, issue: usize, game: &str) -> Option<&Headline> {
        let headline = self.headlines.get(&(issue, game.to_lowercase()))?;
        (!headline.title.is_empty()).then_some(headline)
    }

    pub fn finish(log: &EventLog, number: usize, pictures: &[String]) -> Result<(), LogError> {
        let details = json!({ "number": number, "opinions": pictures });
        append(log, "zine.issue_finished", &details)
    }

    pub fn reopen(log: &EventLog, number: usize) -> Result<(), LogError> {
        append(log, "zine.issue_reopened", &json!({ "number": number }))
    }

    pub fn write_headline(
        log: &EventLog,
        issue: usize,
        game: &str,
        headline: &Headline,
    ) -> Result<(), LogError> {
        let details = json!({
            "issue": issue,
            "game": game,
            "title": headline.title,
            "promo": headline.promo,
        });
        append(log, "zine.headline_written", &details)
    }
}

fn append(log: &EventLog, kind: &str, details: &Value) -> Result<(), LogError> {
    let version = log.stream(STREAM)?.last().map_or(0, |event| event.version);
    log.append(STREAM, version, kind, details)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_issue_has_its_own_headlines() {
        let log = EventLog::in_memory().unwrap();
        let write = |issue, title: &str| {
            let headline = Headline {
                title: title.into(),
                promo: "Read it".into(),
            };
            Issues::write_headline(&log, issue, "Gem Hills", &headline).unwrap();
        };
        write(1, "First");
        Issues::finish(&log, 1, &["a.png".into()]).unwrap();
        write(2, "Second");
        let issues = Issues::read(&log).unwrap();
        assert_eq!((issues.issue_of("a.png"), issues.issue_of("b.png")), (1, 2));
        let title = |issue| {
            issues
                .headline(issue, "gem hills")
                .map(|h| h.title.as_str())
        };
        assert_eq!(
            (title(1), title(2), title(3)),
            (Some("First"), Some("Second"), None)
        );
        write(1, "");
        assert_eq!(Issues::read(&log).unwrap().headline(1, "Gem Hills"), None);
    }
}
