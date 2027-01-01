//! An opinion is a draft until it is shipped. Shipped ones are ready for readers, and do not
//! change until that is undone.

use std::fmt;

use serde_json::{Value, json};
use touchstone_log::{Event, EventLog, LogError};

/// What you ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// The words are Markdown, here and below.
    AddOpinion(String),
    UpdateOpinion(String),
    DeleteOpinion,
    ShipOpinion,
    UndoShipOpinion,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Stage {
    /// Nothing was written, or it was deleted.
    #[default]
    None,
    Draft,
    Shipped,
}

/// What you think of one screenshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Opinion {
    pub stage: Stage,
    pub words: String,
    /// When it was last shipped, in UTC.
    pub shipped_at: Option<String>,
    version: i64,
}

/// Why something cannot be done now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    NothingYet,
    NoWords,
    AlreadyThere,
    IsShipped,
    NotShipped,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NothingYet => "You have not written anything about this one yet",
            Self::NoWords => "There are no words in it yet",
            Self::AlreadyThere => "This one has an opinion already",
            Self::IsShipped => "This one is shipped. Undo that first, then change it",
            Self::NotShipped => "This one is not shipped",
        })
    }
}

impl std::error::Error for Refused {}

impl Opinion {
    /// What happens if you ask for this, or why it cannot. `None` if it changes nothing.
    pub fn decide(&self, command: &Command) -> Result<Option<(&'static str, Value)>, Refused> {
        use Command::{AddOpinion, DeleteOpinion, ShipOpinion, UndoShipOpinion, UpdateOpinion};
        Ok(Some(match (self.stage, command) {
            (_, AddOpinion(words) | UpdateOpinion(words)) if words.trim().is_empty() => {
                return Err(Refused::NoWords);
            }
            (Stage::None, AddOpinion(words)) => ("opinion.added", json!({ "words": words })),
            (_, AddOpinion(_)) => return Err(Refused::AlreadyThere),

            (Stage::Draft, UpdateOpinion(words)) if *words == self.words => return Ok(None),
            (Stage::Draft, UpdateOpinion(words)) => ("opinion.updated", json!({ "words": words })),
            (Stage::Draft, DeleteOpinion) => ("opinion.deleted", json!({})),
            (Stage::Draft, ShipOpinion) => ("opinion.shipped", json!({})),

            (Stage::Shipped, UndoShipOpinion) => ("opinion.unshipped", json!({})),
            (Stage::Shipped, UpdateOpinion(_) | DeleteOpinion | ShipOpinion) => {
                return Err(Refused::IsShipped);
            }
            (Stage::Draft, UndoShipOpinion) => return Err(Refused::NotShipped),
            (Stage::None, _) => return Err(Refused::NothingYet),
        }))
    }

    fn apply(&mut self, event: &Event) {
        self.version = event.version;
        let words = || event.payload["words"].as_str().map(String::from);
        match event.kind.as_str() {
            "opinion.added" | "opinion.updated" => {
                self.stage = Stage::Draft;
                self.words = words().unwrap_or_default();
            }
            "opinion.deleted" => {
                self.stage = Stage::None;
                self.words.clear();
            }
            "opinion.shipped" => {
                self.stage = Stage::Shipped;
                self.shipped_at = Some(event.at.clone());
            }
            "opinion.unshipped" => {
                self.stage = Stage::Draft;
                self.shipped_at = None;
            }
            _ => {}
        }
    }

    pub fn load(log: &EventLog, screenshot: &str) -> Result<Self, LogError> {
        let mut opinion = Self::default();
        let events = log.stream(&stream_of(screenshot))?;
        events.iter().for_each(|event| opinion.apply(event));
        Ok(opinion)
    }
}

fn stream_of(screenshot: &str) -> String {
    format!("opinion:{screenshot}")
}

/// Does what you ask, and returns how the opinion is afterwards.
pub fn tell(
    log: &EventLog,
    screenshot: &str,
    command: &Command,
) -> Result<Opinion, Box<dyn std::error::Error>> {
    let opinion = Opinion::load(log, screenshot)?;
    let Some((kind, mut details)) = opinion.decide(command)? else {
        return Ok(opinion);
    };
    if kind == "opinion.added" {
        details["screenshot"] = screenshot.into();
    }
    log.append(&stream_of(screenshot), opinion.version, kind, &details)?;
    Ok(Opinion::load(log, screenshot)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use Command::*;

    const SHOT: &str = "/p/one.png";

    fn add(words: &str) -> Command {
        AddOpinion(words.into())
    }

    fn update(words: &str) -> Command {
        UpdateOpinion(words.into())
    }

    #[test]
    fn everything_that_can_happen() {
        let log = EventLog::in_memory().unwrap();
        let tell = |command: Command| tell(&log, SHOT, &command).unwrap();
        assert_eq!(tell(add("**Wow**")).stage, Stage::Draft);
        assert_eq!(tell(update("**Wow**!")).words, "**Wow**!");
        tell(update("**Wow**!"));
        let shipped = tell(ShipOpinion);
        assert_eq!(shipped.stage, Stage::Shipped);
        assert!(shipped.shipped_at.is_some());
        assert_eq!(tell(UndoShipOpinion).stage, Stage::Draft);
        let deleted = tell(DeleteOpinion);
        assert_eq!((deleted.stage, deleted.words.as_str()), (Stage::None, ""));
        assert_eq!(tell(add("Again")).stage, Stage::Draft);

        let events = log.stream(&stream_of(SHOT)).unwrap();
        let kinds: Vec<_> = events.iter().map(|event| event.kind.as_str()).collect();
        // Saving the same words again is not an event.
        let expected = [
            "opinion.added",
            "opinion.updated",
            "opinion.shipped",
            "opinion.unshipped",
            "opinion.deleted",
            "opinion.added",
        ];
        assert_eq!(kinds, expected);
        assert_eq!(events[0].payload["screenshot"], SHOT);
        assert_eq!(events[1].payload["words"], "**Wow**!");
    }

    #[test]
    fn everything_else_is_refused() {
        let at = |stage| Opinion {
            stage,
            words: "x".into(),
            ..Opinion::default()
        };
        use Refused::*;
        for (stage, command, why) in [
            (Stage::None, update("y"), NothingYet),
            (Stage::None, DeleteOpinion, NothingYet),
            (Stage::None, ShipOpinion, NothingYet),
            (Stage::None, UndoShipOpinion, NothingYet),
            (Stage::None, add(" \n"), NoWords),
            (Stage::Draft, add("y"), AlreadyThere),
            (Stage::Draft, update(""), NoWords),
            (Stage::Draft, UndoShipOpinion, NotShipped),
            (Stage::Shipped, add("y"), AlreadyThere),
            (Stage::Shipped, update("y"), IsShipped),
            (Stage::Shipped, DeleteOpinion, IsShipped),
            (Stage::Shipped, ShipOpinion, IsShipped),
        ] {
            assert_eq!(
                at(stage).decide(&command),
                Err(why),
                "{stage:?} {command:?}"
            );
        }
    }
}
