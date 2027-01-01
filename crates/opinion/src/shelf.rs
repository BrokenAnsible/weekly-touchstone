//! Every screenshot there is, with what you think of it.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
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

/// Oldest first. Those whose file is gone are left out.
pub fn pictures(log: &EventLog) -> Result<Vec<Picture>, LogError> {
    let mut found = Vec::new();
    for event in log.of_type("screenshot.taken")? {
        let text = |key: &str| event.payload[key].as_str();
        let (Some(path), Ok(at)) = (text("path"), event.at.parse()) else {
            continue;
        };
        if !Path::new(path).is_file() {
            continue;
        }
        let tags = event.payload["tags"].as_array().into_iter().flatten();
        let recording = text("recording").map(String::from);
        found.push(Picture {
            path: path.into(),
            at,
            tags: tags.filter_map(|tag| Some(tag.as_str()?.into())).collect(),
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
    use serde_json::json;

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
        let found = pictures(&log).unwrap();
        std::fs::remove_file(&here).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].recording, Some(("r1".into(), 1500)));
        assert_eq!(found[0].opinion.stage, Stage::Draft);
        assert_eq!(found[0].name(), name);
    }
}
