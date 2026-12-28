//! What a recording is: when it ran and which clips were marked in it.
//!
//! Everything here is rebuilt from the event log.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use touchstone_log::{Event, EventLog, Result, jobs};

pub const CLIP_JOB: &str = "clip.export";

pub fn default_log_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("weekly-touchstone").join("events.db"))
}

/// Where recordings go until the config file can change it.
pub fn default_video_dir() -> Option<PathBuf> {
    dirs::video_dir()
        .or_else(|| dirs::home_dir().map(|home| home.join("Videos")))
        .map(|videos| videos.join("weekly-touchstone"))
}

/// A marked stretch of a recording, in milliseconds from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Clip {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    pub video: PathBuf,
    pub clips: Vec<Clip>,
    /// Start of the clip being marked right now.
    pub open_clip: Option<i64>,
    pub finished: bool,
    version: i64,
}

fn stream(id: &str) -> String {
    format!("recording:{id}")
}

impl Session {
    pub fn start(log: &EventLog, id: &str, video: &Path) -> Result<Self> {
        let payload = json!({ "id": id, "video": video.to_string_lossy() });
        let version = log.append(&stream(id), 0, "recording.started", &payload)?;
        Ok(Self {
            id: id.into(),
            video: video.into(),
            clips: Vec::new(),
            open_clip: None,
            finished: false,
            version,
        })
    }

    /// Starts a clip, or stops the one being marked. Returns its number and
    /// whether it is now open.
    pub fn toggle_clip(&mut self, log: &EventLog, at_ms: i64) -> Result<(usize, bool)> {
        match self.open_clip {
            None => self.record(log, "clip.started", json!({ "at_ms": at_ms }))?,
            Some(_) => self.record(log, "clip.stopped", json!({ "at_ms": at_ms }))?,
        }
        match self.open_clip {
            Some(_) => Ok((self.clips.len() + 1, true)),
            None => Ok((self.clips.len(), false)),
        }
    }

    /// Ends the recording. A clip still being marked ends with it.
    pub fn stop(&mut self, log: &EventLog, duration_ms: i64) -> Result<()> {
        self.record(
            log,
            "recording.stopped",
            json!({ "duration_ms": duration_ms }),
        )
    }

    /// Ends a recording that was cut off by a crash.
    pub fn recover(&mut self, log: &EventLog, duration_ms: i64) -> Result<()> {
        self.record(
            log,
            "recording.recovered",
            json!({ "duration_ms": duration_ms }),
        )
    }

    /// Queues an export for every clip. Safe to repeat.
    pub fn queue_clips(&self, log: &EventLog) -> Result<usize> {
        let folder = self.video.parent().unwrap_or(Path::new(""));
        for (index, clip) in self.clips.iter().enumerate() {
            let number = index + 1;
            let output = folder.join(format!("clip-{number:02}.mp4"));
            jobs::request(
                log,
                &format!("job:clip:{}:{number}", self.id),
                CLIP_JOB,
                &json!({
                    "number": number,
                    "source": self.video.to_string_lossy(),
                    "output": output.to_string_lossy(),
                    "start_ms": clip.start_ms,
                    "end_ms": clip.end_ms,
                }),
            )?;
        }
        Ok(self.clips.len())
    }

    /// Every recording in the log, oldest first.
    pub fn all(log: &EventLog) -> Result<Vec<Self>> {
        log.of_type("recording.started")?
            .iter()
            .map(|started| Ok(Self::replay(&log.stream(&started.stream)?)))
            .collect()
    }

    fn replay(events: &[Event]) -> Self {
        let first = &events[0].payload;
        let mut session = Self {
            id: first["id"].as_str().unwrap_or_default().into(),
            video: first["video"].as_str().unwrap_or_default().into(),
            clips: Vec::new(),
            open_clip: None,
            finished: false,
            version: 0,
        };
        for event in events {
            session.apply(&event.kind, &event.payload);
            session.version = event.version;
        }
        session
    }

    fn record(&mut self, log: &EventLog, kind: &str, payload: Value) -> Result<()> {
        self.version = log.append(&stream(&self.id), self.version, kind, &payload)?;
        self.apply(kind, &payload);
        Ok(())
    }

    fn apply(&mut self, kind: &str, payload: &Value) {
        let time = |key: &str| payload[key].as_i64().unwrap_or(0);
        match kind {
            "clip.started" => self.open_clip = Some(time("at_ms")),
            "clip.stopped" => self.close_clip(time("at_ms")),
            "recording.stopped" | "recording.recovered" => {
                let duration = time("duration_ms");
                self.close_clip(duration);
                self.finished = true;
                // A crash can lose the last moments of video, so keep clips inside it.
                for clip in &mut self.clips {
                    clip.end_ms = clip.end_ms.min(duration);
                }
                self.clips.retain(|clip| clip.start_ms < clip.end_ms);
            }
            _ => {}
        }
    }

    fn close_clip(&mut self, end_ms: i64) {
        if let Some(start_ms) = self.open_clip.take() {
            self.clips.push(Clip { start_ms, end_ms });
        }
    }
}

/// Notes a saved screenshot, and where in which recording it was taken.
pub fn log_screenshot(log: &EventLog, path: &Path, during: Option<(&str, i64)>) -> Result<()> {
    let path = path.to_string_lossy();
    let payload = json!({
        "path": path,
        "recording": during.map(|(id, _)| id),
        "at_ms": during.map(|(_, at_ms)| at_ms),
    });
    log.append(
        &format!("screenshot:{path}"),
        0,
        "screenshot.taken",
        &payload,
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(start_ms: i64, end_ms: i64) -> Clip {
        Clip { start_ms, end_ms }
    }

    #[test]
    fn many_clips_in_one_recording() {
        let log = EventLog::in_memory().unwrap();
        let mut session = Session::start(&log, "s", Path::new("/v/s/recording.mkv")).unwrap();
        assert_eq!(session.toggle_clip(&log, 1000).unwrap(), (1, true));
        assert_eq!(session.toggle_clip(&log, 3000).unwrap(), (1, false));
        assert_eq!(session.toggle_clip(&log, 5000).unwrap(), (2, true));
        session.stop(&log, 8000).unwrap();

        // The second clip was still open, so it ends with the recording.
        assert_eq!(session.clips, [clip(1000, 3000), clip(5000, 8000)]);
        // Replaying the log gives the same answer.
        assert_eq!(Session::all(&log).unwrap(), [session]);
    }

    #[test]
    fn queueing_twice_makes_each_job_once() {
        let log = EventLog::in_memory().unwrap();
        let mut session = Session::start(&log, "s", Path::new("/v/s/recording.mkv")).unwrap();
        session.toggle_clip(&log, 0).unwrap();
        session.stop(&log, 500).unwrap();
        session.queue_clips(&log).unwrap();
        session.queue_clips(&log).unwrap();
        let jobs = log.of_type("job.requested").unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].payload["payload"]["output"], "/v/s/clip-01.mp4");
    }

    #[test]
    fn recovery_drops_marks_past_the_end_of_the_video() {
        let log = EventLog::in_memory().unwrap();
        let mut session = Session::start(&log, "s", Path::new("r.mkv")).unwrap();
        for at in [1000, 4000, 6000, 7000] {
            session.toggle_clip(&log, at).unwrap();
        }
        let mut found = Session::all(&log).unwrap().remove(0);
        assert!(!found.finished);
        found.recover(&log, 3500).unwrap();
        assert_eq!(found.clips, [clip(1000, 3500)]);
    }
}
