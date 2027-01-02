//! What has been captured: recordings, the clips in them, and their tags.
//!
//! Everything here is rebuilt from the event log. Changing a clip adds an event, so
//! every earlier version can still be made again.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use touchstone_log::{Event, EventLog, Result, jobs};

mod live_tags;
mod music;
mod screenshots;
mod tags;

pub use live_tags::LiveTags;
pub use music::{ClipMusic, SessionMusic, Stretch};
pub use screenshots::{
    INTERVIEW, Screenshot, article, is_kind, link_video, log_article, log_screenshot, screenshots,
    tag_screenshot,
};
pub use tags::{parse_tags, reuse_spelling};

pub const CLIP_JOB: &str = "clip.export";

pub fn default_log_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("weekly-touchstone").join("events.db"))
}

/// A stretch of a recording, in milliseconds from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Span {
    pub start_ms: i64,
    pub end_ms: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// 1 for the first clip in the recording. Never changes.
    pub number: usize,
    /// Where it was marked while recording.
    pub original: Span,
    /// Where it is now.
    pub span: Span,
    pub tossed: bool,
    pub tags: Vec<String>,
    pub music: ClipMusic,
    /// The event that last changed its picture, or 0 if none has.
    pub revision: i64,
}

/// How something was captured.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// A full recording, with any number of clips marked in it.
    Recording,
    /// One clip taken on its own, with nothing around it to extend into.
    Single,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Session {
    pub id: String,
    pub kind: Kind,
    /// The file being recorded to. A single clip's is only temporary.
    pub video: PathBuf,
    pub fps: f64,
    pub duration_ms: i64,
    /// Music that played while recording.
    pub music: SessionMusic,
    /// Whether the game and the music were kept on tracks of their own.
    pub separate: bool,
    /// Every tag that was on at some point while recording.
    pub tags: Vec<String>,
    pub clips: Vec<Clip>,
    /// Start of the clip being marked right now.
    pub open_clip: Option<i64>,
    /// The tags that were on when it started.
    open_tags: Vec<String>,
    pub finished: bool,
    version: i64,
}

fn stream(id: &str) -> String {
    format!("recording:{id}")
}

impl Session {
    pub fn start(
        log: &EventLog,
        id: &str,
        kind: Kind,
        video: &Path,
        fps: f64,
        tags: &[String],
    ) -> Result<Self> {
        let payload = json!({
            "id": id,
            "video": video.to_string_lossy(),
            "fps": fps,
            "single": kind == Kind::Single,
            "tags": tags,
            "separate_tracks": true,
        });
        let version = log.append(&stream(id), 0, "recording.started", &payload)?;
        let mut session = Self::blank(&payload);
        session.version = version;
        Ok(session)
    }

    fn blank(started: &Value) -> Self {
        // Recordings from before single clips and frame rates were logged lack both.
        let single = started["single"].as_bool().unwrap_or(false);
        Self {
            id: started["id"].as_str().unwrap_or_default().into(),
            kind: if single {
                Kind::Single
            } else {
                Kind::Recording
            },
            video: started["video"].as_str().unwrap_or_default().into(),
            fps: started["fps"].as_f64().unwrap_or(30.0),
            duration_ms: 0,
            tags: read_tags(started),
            music: SessionMusic::default(),
            separate: started["separate_tracks"].as_bool().unwrap_or(false),
            clips: Vec::new(),
            open_clip: None,
            open_tags: Vec::new(),
            finished: false,
            version: 0,
        }
    }

    /// Starts a clip with these tags, or stops the one being marked. Returns its number and
    /// whether it is now open.
    pub fn toggle_clip(
        &mut self,
        log: &EventLog,
        at_ms: i64,
        tags: &[String],
    ) -> Result<(usize, bool)> {
        match self.open_clip {
            None => self.record(log, "clip.started", json!({ "at_ms": at_ms, "tags": tags }))?,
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

    /// Moves a clip's start and end. Going back to the original is a trim like any other.
    pub fn trim(&mut self, log: &EventLog, number: usize, span: Span) -> Result<()> {
        self.record(
            log,
            "clip.trimmed",
            json!({ "clip": number, "start_ms": span.start_ms, "end_ms": span.end_ms }),
        )
    }

    /// Notes something that happened while recording, such as music starting.
    pub fn note(&mut self, log: &EventLog, kind: &str, payload: Value) -> Result<()> {
        self.record(log, kind, payload)
    }

    /// Changes, adds or takes away a clip's music.
    pub fn set_clip_music(
        &mut self,
        log: &EventLog,
        number: usize,
        music: &ClipMusic,
    ) -> Result<()> {
        let payload = json!({ "clip": number, "music": music.to_json() });
        self.record(log, "clip.music", payload)
    }

    pub fn set_tossed(&mut self, log: &EventLog, number: usize, tossed: bool) -> Result<()> {
        let kind = if tossed {
            "clip.tossed"
        } else {
            "clip.restored"
        };
        self.record(log, kind, json!({ "clip": number }))
    }

    /// Notes tags turned on partway through.
    pub fn add_tags(&mut self, log: &EventLog, tags: &[String]) -> Result<()> {
        self.record(log, "recording.tags_added", json!({ "tags": tags }))
    }

    /// Replaces the tags of one clip.
    pub fn tag_clip(&mut self, log: &EventLog, number: usize, tags: &[String]) -> Result<()> {
        self.record(log, "clip.tagged", json!({ "clip": number, "tags": tags }))
    }

    /// Replaces the tags of the recording and of every clip in it.
    pub fn tag_all(&mut self, log: &EventLog, tags: &[String]) -> Result<()> {
        self.record(log, "recording.tagged", json!({ "tags": tags }))
    }

    pub fn clip(&self, number: usize) -> Option<&Clip> {
        self.clips.iter().find(|clip| clip.number == number)
    }

    /// The finished clip's file.
    pub fn clip_file(&self, number: usize) -> PathBuf {
        let folder = self.folder();
        match self.kind {
            Kind::Recording => folder.join(format!("clip-{number:02}.mp4")),
            Kind::Single => folder.join(format!("{}.mp4", self.id)),
        }
    }

    /// The video a clip is cut from, which has the picture at its best.
    pub fn source(&self, number: usize) -> PathBuf {
        // An older single clip only has its finished file, or the one from before its
        // music changed.
        let finished = match self.clip(number).is_some_and(|clip| clip.tossed) {
            true => self.tossed_file(),
            false => self.clip_file(number),
        };
        match self.kind {
            Kind::Recording => self.video.clone(),
            Kind::Single => [self.video.clone(), self.untouched_file()]
                .into_iter()
                .find(|file| file.exists())
                .unwrap_or(finished),
        }
    }

    /// Where a tossed single clip waits, since nothing else could remake it.
    pub fn tossed_file(&self) -> PathBuf {
        self.folder()
            .join("tossed")
            .join(format!("{}.mp4", self.id))
    }

    fn folder(&self) -> &Path {
        let folder = self.video.parent().unwrap_or(Path::new(""));
        match (self.kind, self.separate) {
            // These recordings are kept, one folder further in.
            (Kind::Single, true) => folder.parent().unwrap_or(folder),
            _ => folder,
        }
    }

    /// Where a single clip's recording goes, inside the folder for such clips.
    pub fn single_video(clips: &Path, id: &str) -> PathBuf {
        clips.join("masters").join(format!("{id}.mkv"))
    }

    /// Older single clips have no recording. Once their music changes, the clip as it was
    /// waits here.
    pub fn untouched_file(&self) -> PathBuf {
        self.folder()
            .join("masters")
            .join(format!("{}.mp4", self.id))
    }

    /// Queues an export for every clip whose newest version does not have one yet.
    pub fn queue_clips(&self, log: &EventLog) -> Result<usize> {
        let wanted = self.clips.iter().filter(|clip| !clip.tossed);
        let mut count = 0;
        for clip in wanted {
            let mut id = format!("job:clip:{}:{}", self.id, clip.number);
            if clip.revision > 0 {
                id += &format!(":v{}", clip.revision);
            }
            jobs::request(
                log,
                &id,
                CLIP_JOB,
                &json!({
                    "recording": self.id,
                    "revision": clip.revision,
                    "number": clip.number,
                    "source": self.video.to_string_lossy(),
                    "output": self.clip_file(clip.number).to_string_lossy(),
                    "start_ms": clip.span.start_ms,
                    "end_ms": clip.span.end_ms,
                    "single": self.kind == Kind::Single,
                    "separate_tracks": self.separate,
                    "untouched": self.untouched_file().to_string_lossy(),
                    "music": clip.music.to_json(),
                }),
            )?;
            count += 1;
        }
        Ok(count)
    }

    /// Every recording in the log, oldest first.
    pub fn all(log: &EventLog) -> Result<Vec<Self>> {
        let live = LiveTags::read(log)?;
        log.of_type("recording.started")?
            .iter()
            .map(|started| Ok(Self::replay(log.stream(&started.stream)?, &live)))
            .collect()
    }

    pub fn load(log: &EventLog, id: &str) -> Result<Option<Self>> {
        let events = log.stream(&stream(id))?;
        if events.is_empty() {
            return Ok(None);
        }
        Ok(Some(Self::replay(events, &LiveTags::read(log)?)))
    }

    fn replay(mut events: Vec<Event>, live: &LiveTags) -> Self {
        for event in &mut events {
            // What you choose for a clip or recording comes after this, and replaces it.
            if matches!(event.kind.as_str(), "recording.started" | "clip.started") {
                event.payload["tags"] = json!(live.of(event));
            }
        }
        let mut session = Self::blank(&events[0].payload);
        for event in &events {
            session.version = event.version;
            session.apply(&event.kind, &event.payload);
        }
        session
    }

    fn record(&mut self, log: &EventLog, kind: &str, payload: Value) -> Result<()> {
        self.version = log.append(&stream(&self.id), self.version, kind, &payload)?;
        self.apply(kind, &payload);
        Ok(())
    }

    fn apply(&mut self, kind: &str, payload: &Value) {
        let version = self.version;
        let number = |key: &str| payload[key].as_i64().unwrap_or(0);
        match kind {
            "clip.started" => {
                self.open_clip = Some(number("at_ms"));
                self.open_tags = read_tags(payload);
            }
            "clip.stopped" => self.close_clip(number("at_ms")),
            "recording.stopped" | "recording.recovered" => self.finish(number("duration_ms")),
            "clip.trimmed" | "clip.tossed" | "clip.restored" | "clip.music" => {
                let wanted = number("clip") as usize;
                let Some(clip) = self.clips.iter_mut().find(|clip| clip.number == wanted) else {
                    return;
                };
                clip.revision = version;
                match kind {
                    "clip.trimmed" => {
                        clip.span = Span {
                            start_ms: number("start_ms"),
                            end_ms: number("end_ms"),
                        };
                    }
                    "clip.music" => clip.music = ClipMusic::from_json(&payload["music"]),
                    _ => clip.tossed = kind == "clip.tossed",
                }
            }
            "music.started" | "music.volume" | "music.stopped" => self.music.apply(kind, payload),
            "recording.tags_added" => {
                for tag in read_tags(payload) {
                    if !self.tags.contains(&tag) {
                        self.tags.push(tag);
                    }
                }
            }
            "clip.tagged" => {
                let wanted = number("clip") as usize;
                if let Some(clip) = self.clips.iter_mut().find(|clip| clip.number == wanted) {
                    clip.tags = read_tags(payload);
                }
            }
            "recording.tagged" => {
                self.tags = read_tags(payload);
                for clip in &mut self.clips {
                    clip.tags.clone_from(&self.tags);
                }
            }
            _ => {}
        }
    }

    fn finish(&mut self, duration_ms: i64) {
        if self.kind == Kind::Single {
            self.open_clip = Some(0);
            self.open_tags.clone_from(&self.tags);
        }
        self.close_clip(duration_ms);
        self.duration_ms = duration_ms;
        self.finished = true;
        // A crash can lose the last moments of video, so keep clips inside it.
        for clip in &mut self.clips {
            clip.original.end_ms = clip.original.end_ms.min(duration_ms);
            clip.span = clip.original;
        }
        self.clips
            .retain(|clip| clip.span.start_ms < clip.span.end_ms);
    }

    fn close_clip(&mut self, end_ms: i64) {
        if let Some(start_ms) = self.open_clip.take() {
            let span = Span { start_ms, end_ms };
            self.clips.push(Clip {
                number: self.clips.len() + 1,
                original: span,
                span,
                tossed: false,
                tags: std::mem::take(&mut self.open_tags),
                music: ClipMusic::Captured,
                revision: 0,
            });
        }
    }
}

/// Things captured before there were tags have none.
fn read_tags(payload: &Value) -> Vec<String> {
    let tags = payload["tags"].as_array().into_iter().flatten();
    tags.filter_map(|tag| tag.as_str().map(String::from))
        .collect()
}

/// Whether an export job is for the newest version of its clip. An older one could
/// otherwise finish late and overwrite a newer one.
pub fn is_newest(log: &EventLog, job: &Value) -> Result<bool> {
    // Jobs from before clips could be changed do not say.
    let Some(id) = job["recording"].as_str() else {
        return Ok(true);
    };
    let session = Session::load(log, id)?;
    let clip = session.as_ref().and_then(|session| {
        let number = job["number"].as_u64()?;
        session.clip(number as usize)
    });
    Ok(clip.is_some_and(|clip| !clip.tossed && Some(clip.revision) == job["revision"].as_i64()))
}

/// What happens in the app outside of any recording: opening it, switching sources,
/// changing tags and music. One stream for each time it is opened.
pub struct Activity {
    stream: String,
    version: i64,
}

impl Activity {
    pub fn open(log: &EventLog, id: &str, details: &Value) -> Result<Self> {
        let mut activity = Self {
            stream: format!("studio:{id}"),
            version: 0,
        };
        activity.note(log, "studio.opened", details)?;
        Ok(activity)
    }

    pub fn note(&mut self, log: &EventLog, kind: &str, details: &Value) -> Result<()> {
        self.version = log.append(&self.stream, self.version, kind, details)?;
        Ok(())
    }
}

/// What is on a screenshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// Just what the window showed.
    AsSeen,
    /// Only the game, without anything on top.
    Clean,
    /// The same, while something was covered that you can see in it.
    Uncovered,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(start_ms: i64, end_ms: i64) -> Span {
        Span { start_ms, end_ms }
    }

    fn spans(session: &Session) -> Vec<Span> {
        session.clips.iter().map(|clip| clip.span).collect()
    }

    fn start(log: &EventLog, kind: Kind) -> Session {
        Session::start(log, "s", kind, Path::new("/v/s/recording.mkv"), 30.0, &[]).unwrap()
    }

    /// A finished 8 second recording with one clip from 1 to 3 seconds.
    fn with_one_clip(log: &EventLog) -> Session {
        let mut session = start(log, Kind::Recording);
        session.toggle_clip(log, 1000, &[]).unwrap();
        session.toggle_clip(log, 3000, &[]).unwrap();
        session.stop(log, 8000).unwrap();
        session
    }

    fn jobs(log: &EventLog) -> Vec<Value> {
        let events = log.of_type("job.requested").unwrap();
        events
            .into_iter()
            .map(|e| e.payload["payload"].clone())
            .collect()
    }

    #[test]
    fn many_clips_in_one_recording() {
        let log = EventLog::in_memory().unwrap();
        let mut session = start(&log, Kind::Recording);
        assert_eq!(session.toggle_clip(&log, 1000, &[]).unwrap(), (1, true));
        assert_eq!(session.toggle_clip(&log, 3000, &[]).unwrap(), (1, false));
        assert_eq!(session.toggle_clip(&log, 5000, &[]).unwrap(), (2, true));
        session.stop(&log, 8000).unwrap();

        // The second clip was still open, so it ends with the recording.
        assert_eq!(spans(&session), [span(1000, 3000), span(5000, 8000)]);
        // Replaying the log gives the same answer.
        assert_eq!(Session::all(&log).unwrap(), [session]);
    }

    #[test]
    fn a_single_clip_is_the_whole_file() {
        let log = EventLog::in_memory().unwrap();
        let mut session = start(&log, Kind::Single);
        session.stop(&log, 2500).unwrap();
        assert_eq!(spans(&session), [span(0, 2500)]);
        assert_eq!(session.clip_file(1), Path::new("/v/s.mp4"));
        assert_eq!(Session::all(&log).unwrap(), [session]);
    }

    #[test]
    fn queueing_twice_makes_each_job_once() {
        let log = EventLog::in_memory().unwrap();
        let session = with_one_clip(&log);
        session.queue_clips(&log).unwrap();
        session.queue_clips(&log).unwrap();
        let jobs = jobs(&log);
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0]["output"], "/v/s/clip-01.mp4");
    }

    #[test]
    fn a_trim_overwrites_the_file_but_keeps_the_original_marks() {
        let log = EventLog::in_memory().unwrap();
        let mut session = with_one_clip(&log);
        session.queue_clips(&log).unwrap();
        session.trim(&log, 1, span(200, 4000)).unwrap();
        session.queue_clips(&log).unwrap();

        let made = jobs(&log);
        assert_eq!(made.len(), 2);
        assert_eq!(made[1]["output"], made[0]["output"]);
        assert_eq!(
            (&made[1]["start_ms"], &made[1]["end_ms"]),
            (&json!(200), &json!(4000))
        );
        assert!(!is_newest(&log, &made[0]).unwrap());
        assert!(is_newest(&log, &made[1]).unwrap());

        let clip = Session::load(&log, "s").unwrap().unwrap().clips.remove(0);
        assert_eq!(
            (clip.original, clip.span),
            (span(1000, 3000), span(200, 4000))
        );
    }

    #[test]
    fn a_tossed_clip_can_come_back() {
        let log = EventLog::in_memory().unwrap();
        let mut session = with_one_clip(&log);
        session.queue_clips(&log).unwrap();
        session.set_tossed(&log, 1, true).unwrap();
        assert!(!is_newest(&log, &jobs(&log)[0]).unwrap());
        assert_eq!(session.queue_clips(&log).unwrap(), 0);

        session.set_tossed(&log, 1, false).unwrap();
        assert_eq!(session.queue_clips(&log).unwrap(), 1);
        assert!(is_newest(&log, &jobs(&log)[1]).unwrap());
    }

    #[test]
    fn recovery_drops_marks_past_the_end_of_the_video() {
        let log = EventLog::in_memory().unwrap();
        let mut session = start(&log, Kind::Recording);
        for at in [1000, 4000, 6000, 7000] {
            session.toggle_clip(&log, at, &[]).unwrap();
        }
        let mut found = Session::all(&log).unwrap().remove(0);
        assert!(!found.finished);
        found.recover(&log, 3500).unwrap();
        assert_eq!(spans(&found), [span(1000, 3500)]);
    }

    fn tags(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn clips_keep_the_tags_that_were_on_when_they_started() {
        let log = EventLog::in_memory().unwrap();
        let (elden, boss) = (tags(&["Elden Ring"]), tags(&["Elden Ring", "Boss Run"]));
        let video = Path::new("r.mkv");
        let mut session = Session::start(&log, "s", Kind::Recording, video, 30.0, &elden).unwrap();
        session.toggle_clip(&log, 1000, &elden).unwrap();
        session.add_tags(&log, &boss).unwrap();
        session.toggle_clip(&log, 2000, &boss).unwrap();
        session.toggle_clip(&log, 3000, &boss).unwrap();
        session.stop(&log, 4000).unwrap();
        assert_eq!(session.tags, boss);
        assert_eq!(
            (&session.clips[0].tags, &session.clips[1].tags),
            (&elden, &boss)
        );

        // One clip can be corrected, or everything at once. Neither needs a new file.
        let hades = tags(&["Hades"]);
        session.queue_clips(&log).unwrap();
        session.tag_clip(&log, 1, &hades).unwrap();
        assert_eq!(
            (&session.clips[0].tags, &session.clips[1].tags),
            (&hades, &boss)
        );
        session.tag_all(&log, &hades).unwrap();
        assert_eq!((&session.tags, &session.clips[1].tags), (&hades, &hades));
        session.queue_clips(&log).unwrap();
        assert_eq!(jobs(&log).len(), 2);
        assert_eq!(Session::all(&log).unwrap(), [session]);
    }

    #[test]
    fn a_single_clip_has_its_own_tags() {
        let log = EventLog::in_memory().unwrap();
        let hades = tags(&["Hades"]);
        let mut session =
            Session::start(&log, "s", Kind::Single, Path::new("c.mkv"), 30.0, &hades).unwrap();
        session.stop(&log, 1000).unwrap();
        assert_eq!(session.clips[0].tags, hades);
    }

    #[test]
    fn a_clip_keeps_or_changes_its_music() {
        let log = EventLog::in_memory().unwrap();
        let mut session = start(&log, Kind::Recording);
        let theme = json!({ "at_ms": 500, "song": "/m/theme.mp3", "volume": 25 });
        session.note(&log, "music.started", theme).unwrap();
        session.toggle_clip(&log, 1000, &[]).unwrap();
        session.toggle_clip(&log, 3000, &[]).unwrap();
        session
            .note(&log, "music.stopped", json!({ "at_ms": 4000 }))
            .unwrap();
        session.toggle_clip(&log, 5000, &[]).unwrap();
        session.stop(&log, 8000).unwrap();
        let heard = |session: &Session, n: usize| {
            let clip = session.clip(n).unwrap();
            clip.music.heard(&session.music, clip.span)
        };
        assert_eq!(heard(&session, 1), Some(("/m/theme.mp3".into(), 25)));
        assert_eq!(heard(&session, 2), None);
        session.queue_clips(&log).unwrap();

        let boss = ClipMusic::Song {
            song: "/m/boss.mp3".into(),
            volume: 75,
        };
        session.set_clip_music(&log, 1, &ClipMusic::None).unwrap();
        assert_eq!(heard(&session, 1), None);
        session.set_clip_music(&log, 2, &boss).unwrap();
        assert_eq!(heard(&session, 2), Some(("/m/boss.mp3".into(), 75)));
        // Each change means a new file, and the first ones are out of date.
        session.queue_clips(&log).unwrap();
        let jobs = jobs(&log);
        assert_eq!(jobs.len(), 4);
        assert!(!is_newest(&log, &jobs[0]).unwrap() && is_newest(&log, &jobs[3]).unwrap());
        assert_eq!(Session::all(&log).unwrap(), [session]);
    }

    #[test]
    fn activity_is_logged_in_order() {
        let log = EventLog::in_memory().unwrap();
        let mut activity = Activity::open(&log, "x", &json!({})).unwrap();
        activity
            .note(&log, "source.chosen", &json!({ "number": 2 }))
            .unwrap();
        let kinds: Vec<_> = log.stream("studio:x").unwrap();
        assert_eq!(kinds[1].kind, "source.chosen");
    }

    #[test]
    fn older_recordings_still_load() {
        let log = EventLog::in_memory().unwrap();
        let old = json!({ "id": "old", "video": "/v/old/recording.mkv" });
        log.append("recording:old", 0, "recording.started", &old)
            .unwrap();
        let session = Session::load(&log, "old").unwrap().unwrap();
        assert_eq!((session.kind, session.fps), (Kind::Recording, 30.0));
        assert!(!session.separate);
        let old = json!({ "id": "c", "video": "/v/clips/c.recording.mkv", "single": true });
        log.append("recording:c", 0, "recording.started", &old)
            .unwrap();
        let single = Session::load(&log, "c").unwrap().unwrap();
        assert_eq!(single.clip_file(1), Path::new("/v/clips/c.mp4"));
        assert_eq!(single.untouched_file(), Path::new("/v/clips/masters/c.mp4"));
        assert!(is_newest(&log, &json!({ "number": 1 })).unwrap());
    }
}
