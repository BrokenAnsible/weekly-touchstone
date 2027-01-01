//! Every screenshot there is, with what you think of it.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde_json::json;
use touchstone_library::screenshots;
use touchstone_log::{EventLog, LogError};

use crate::opinion::Opinion;

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub path: PathBuf,
    pub at: Timestamp,
    pub tags: Vec<String>,
    /// The recording it is from, and how far into it.
    pub recording: Option<(String, i64)>,
    /// Taken without what you had covered.
    pub uncovered: bool,
    pub opinion: Opinion,
}

impl Picture {
    /// What it is called in the log.
    pub fn name(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }
}

/// Changes the tags of a screenshot. The same ones again are not an event.
pub fn retag(log: &EventLog, picture: &mut Picture, tags: Vec<String>) -> Result<(), LogError> {
    if picture.tags == tags {
        return Ok(());
    }
    let stream = format!("screenshot:{}", picture.name());
    let version = log.stream(&stream)?.last().map_or(0, |event| event.version);
    log.append(
        &stream,
        version,
        "screenshot.tagged",
        &json!({ "tags": tags }),
    )?;
    picture.tags = tags;
    Ok(())
}

/// Oldest first. Those whose file is gone are left out.
pub fn pictures(log: &EventLog) -> Result<Vec<Picture>, LogError> {
    let mut found = Vec::new();
    for (event, tags) in screenshots(log)? {
        let text = |key: &str| event.payload[key].as_str();
        let (Some(path), Ok(at)) = (text("path"), event.at.parse()) else {
            continue;
        };
        if !Path::new(path).is_file() {
            continue;
        }
        let recording = text("recording").map(String::from);
        found.push(Picture {
            path: path.into(),
            at,
            tags,
            recording: recording.zip(event.payload["at_ms"].as_i64()),
            uncovered: event.payload["uncovered"].as_bool() == Some(true),
            opinion: Opinion::load(log, path)?,
        });
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Command, Stage, tell};

    #[test]
    fn pictures_come_with_their_opinion() {
        let here =
            std::env::temp_dir().join(format!("touchstone-shelf-{}.png", std::process::id()));
        std::fs::write(&here, "x").unwrap();
        let log = EventLog::in_memory().unwrap();
        let name = here.to_string_lossy();
        for path in [&*name, "/nowhere/gone.png"] {
            let details = json!({
                "path": path, "tags": ["Gem Hills"], "recording": "r1", "at_ms": 1500,
            });
            let stream = format!("screenshot:{path}");
            log.append(&stream, 0, "screenshot.taken", &details)
                .unwrap();
        }
        tell(&log, &name, &Command::AddOpinion("Nice".into())).unwrap();
        let mut found = pictures(&log).unwrap();
        assert_eq!(found[0].tags, ["Gem Hills"]);
        for tags in [vec![], vec!["Moon Kart".to_string()]] {
            retag(&log, &mut found[0], tags.clone()).unwrap();
            retag(&log, &mut found[0], tags).unwrap();
        }
        assert_eq!(log.of_type("screenshot.tagged").unwrap().len(), 2);
        let found = pictures(&log).unwrap();
        assert_eq!(found[0].tags, ["Moon Kart"]);
        std::fs::remove_file(&here).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].recording, Some(("r1".into(), 1500)));
        assert_eq!(found[0].opinion.stage, Stage::Draft);
        assert_eq!(found[0].name(), name);
    }
}
