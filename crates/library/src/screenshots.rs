//! Every picture you can write about: screenshots, and the pictures of clips that became articles.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use touchstone_log::{EventLog, Result};

use crate::{LiveTags, Look, Session, read_tags};

/// The tag that puts an article in front of the games.
pub const INTERVIEW: &str = "Interview";

/// Whether a tag says what kind of article it is, and not what it is about.
pub fn is_kind(tag: &str) -> bool {
    tag.eq_ignore_ascii_case(INTERVIEW)
}

#[derive(Debug, Clone, PartialEq)]
pub struct Screenshot {
    /// What the log calls it. It stays the same when the picture changes.
    pub name: String,
    pub file: PathBuf,
    /// As the log has it.
    pub at: String,
    pub tags: Vec<String>,
    /// The recording it is from, and how far into it.
    pub recording: Option<(String, i64)>,
    /// The clip of that recording it stands for.
    pub clip: Option<usize>,
    /// Where others can watch that clip.
    pub video: Option<String>,
    /// Taken without what you had covered.
    pub uncovered: bool,
}

/// Notes a saved screenshot, and where in which recording it was taken.
pub fn log_screenshot(
    log: &EventLog,
    path: &Path,
    during: Option<(&str, i64)>,
    tags: &[String],
    look: Look,
) -> Result<()> {
    let payload = json!({
        "path": path.to_string_lossy(),
        "recording": during.map(|(id, _)| id),
        "at_ms": during.map(|(_, at_ms)| at_ms),
        "tags": tags,
        "clean": look != Look::AsSeen,
        "uncovered": look == Look::Uncovered,
    });
    log.append(
        &stream(&path.to_string_lossy()),
        0,
        "screenshot.taken",
        &payload,
    )?;
    Ok(())
}

/// Notes the picture of a clip that became an article.
pub fn log_article(
    log: &EventLog,
    path: &Path,
    recording: &str,
    clip: usize,
    at_ms: i64,
) -> Result<()> {
    let payload = json!({
        "path": path.to_string_lossy(),
        "recording": recording,
        "clip": clip,
        "at_ms": at_ms,
    });
    log.append(
        &stream(&path.to_string_lossy()),
        0,
        "screenshot.taken",
        &payload,
    )?;
    Ok(())
}

/// Every screenshot, oldest first. Tags that you gave it yourself come before those of its clip or
/// of the live view.
pub fn screenshots(log: &EventLog) -> Result<Vec<Screenshot>> {
    let live = LiveTags::read(log)?;
    let changes = |kind: &str| -> Result<HashMap<String, Value>> {
        // The newest one wins.
        let events = log.of_type(kind)?.into_iter();
        Ok(events.map(|event| (event.stream, event.payload)).collect())
    };
    let tagged = changes("screenshot.tagged")?;
    let moved = changes("screenshot.frame_changed")?;
    let linked = changes("screenshot.video_linked")?;
    let mut all = Vec::new();
    for event in log.of_type("screenshot.taken")? {
        let text = |key: &str| event.payload[key].as_str();
        let Some(name) = text("path") else {
            continue;
        };
        let picture = moved.get(&event.stream).unwrap_or(&event.payload);
        let clip = event.payload["clip"].as_u64().map(|number| number as usize);
        let recording = text("recording").map(String::from);
        let tags = match (tagged.get(&event.stream), &recording, clip) {
            (Some(own), ..) => read_tags(own),
            (None, Some(recording), Some(number)) => {
                let session = Session::load(log, recording)?;
                let clip = session.as_ref().and_then(|session| session.clip(number));
                clip.map(|clip| clip.tags.clone()).unwrap_or_default()
            }
            _ => live.of(&event),
        };
        let video = linked.get(&event.stream);
        let video = video.and_then(|link| link["address"].as_str());
        all.push(Screenshot {
            name: name.into(),
            file: picture["path"].as_str().unwrap_or(name).into(),
            at: event.at.clone(),
            tags,
            recording: recording.zip(picture["at_ms"].as_i64()),
            clip,
            video: video.filter(|link| !link.is_empty()).map(String::from),
            uncovered: event.payload["uncovered"].as_bool() == Some(true),
        });
    }
    Ok(all)
}

/// The article that a clip already is.
pub fn article(log: &EventLog, recording: &str, clip: usize) -> Result<Option<Screenshot>> {
    let all = screenshots(log)?.into_iter();
    let mut same = all.filter(|shot| {
        let from = shot.recording.as_ref().map(|(id, _)| id.as_str());
        shot.clip == Some(clip) && from == Some(recording)
    });
    Ok(same.next())
}

impl Screenshot {
    /// Shows another moment of the clip.
    pub fn change_frame(&self, log: &EventLog, file: &Path, at_ms: i64) -> Result<()> {
        let details = json!({ "path": file.to_string_lossy(), "at_ms": at_ms });
        change(log, &self.name, "screenshot.frame_changed", &details)
    }
}

/// Gives a screenshot its own tags.
pub fn tag_screenshot(log: &EventLog, name: &str, tags: &[String]) -> Result<()> {
    change(log, name, "screenshot.tagged", &json!({ "tags": tags }))
}

/// Says where others can watch the clip. Empty takes that away.
pub fn link_video(log: &EventLog, name: &str, address: &str) -> Result<()> {
    let details = json!({ "address": address });
    change(log, name, "screenshot.video_linked", &details)
}

fn change(log: &EventLog, name: &str, kind: &str, details: &Value) -> Result<()> {
    let stream = stream(name);
    let version = log.stream(&stream)?.last().map_or(0, |event| event.version);
    log.append(&stream, version, kind, details)?;
    Ok(())
}

fn stream(name: &str) -> String {
    format!("screenshot:{name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, Span};

    #[test]
    fn an_article_follows_its_clip_until_you_choose() {
        let log = EventLog::in_memory().unwrap();
        let video = Path::new("/v/r.mkv");
        let tags = ["Just Chatting".to_string()];
        let mut session = Session::start(&log, "r", Kind::Recording, video, 60.0, &tags).unwrap();
        session.toggle_clip(&log, 1000, &tags).unwrap();
        session.toggle_clip(&log, 5000, &[]).unwrap();
        session.stop(&log, 9000).unwrap();
        assert_eq!(article(&log, "r", 1).unwrap(), None);

        log_article(&log, Path::new("a.png"), "r", 1, 1000).unwrap();
        let load = || article(&log, "r", 1).unwrap().unwrap();
        assert_eq!((load().tags, load().video), (tags.to_vec(), None));
        session.tag_clip(&log, 1, &["Robin".to_string()]).unwrap();
        assert_eq!(load().tags, ["Robin"]);
        tag_screenshot(&log, "a.png", &["Interview".to_string()]).unwrap();
        session.tag_clip(&log, 1, &tags).unwrap();
        assert_eq!(load().tags, ["Interview"]);

        session
            .trim(
                &log,
                1,
                Span {
                    start_ms: 500,
                    end_ms: 5000,
                },
            )
            .unwrap();
        load().change_frame(&log, Path::new("b.png"), 500).unwrap();
        link_video(&log, "a.png", "https://v.example/1").unwrap();
        let now = load();
        assert_eq!(
            (&now.name[..], &now.file),
            ("a.png", &PathBuf::from("b.png"))
        );
        assert_eq!(now.recording, Some(("r".into(), 500)));
        assert_eq!(now.video.as_deref(), Some("https://v.example/1"));
        link_video(&log, "a.png", "").unwrap();
        assert_eq!(load().video, None);
        assert_eq!(screenshots(&log).unwrap().len(), 1);
    }
}
