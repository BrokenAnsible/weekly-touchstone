//! Every screenshot there is, with what you think of it.

use jiff::Timestamp;
use touchstone_library::{Screenshot, is_kind, screenshots, tag_screenshot};
use touchstone_log::{EventLog, LogError};

use crate::opinion::Opinion;

#[derive(Debug, Clone, PartialEq)]
pub struct Picture {
    pub shot: Screenshot,
    pub at: Timestamp,
    pub opinion: Opinion,
}

impl Picture {
    /// What it is called in the log.
    pub fn name(&self) -> String {
        self.shot.name.clone()
    }

    pub fn is_interview(&self) -> bool {
        self.shot.tags.iter().any(|tag| is_kind(tag))
    }

    /// The first tag that is not about what kind of article it is.
    pub fn about(&self) -> Option<&String> {
        self.shot.tags.iter().find(|tag| !is_kind(tag))
    }
}

/// Changes the tags of a screenshot. The same ones again are not an event.
pub fn retag(log: &EventLog, picture: &mut Picture, tags: Vec<String>) -> Result<(), LogError> {
    if picture.shot.tags != tags {
        tag_screenshot(log, &picture.shot.name, &tags)?;
        picture.shot.tags = tags;
    }
    Ok(())
}

/// Oldest first. Those whose file is gone are left out.
pub fn pictures(log: &EventLog) -> Result<Vec<Picture>, LogError> {
    let mut found = Vec::new();
    for shot in screenshots(log)? {
        if let Ok(at) = shot.at.parse()
            && shot.file.is_file()
        {
            let opinion = Opinion::load(log, &shot.name)?;
            found.push(Picture { shot, at, opinion });
        }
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
        let mut found = pictures(&log).unwrap();
        assert_eq!(found[0].shot.tags, ["Gem Hills"]);
        for tags in [vec![], vec!["Moon Kart".to_string()]] {
            retag(&log, &mut found[0], tags.clone()).unwrap();
            retag(&log, &mut found[0], tags).unwrap();
        }
        assert_eq!(log.of_type("screenshot.tagged").unwrap().len(), 2);
        let found = pictures(&log).unwrap();
        assert_eq!(found[0].shot.tags, ["Moon Kart"]);
        std::fs::remove_file(&here).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].shot.recording, Some(("r1".into(), 1500)));
        assert_eq!(found[0].opinion.stage, Stage::Draft);
        assert_eq!(found[0].name(), name);
    }
}
