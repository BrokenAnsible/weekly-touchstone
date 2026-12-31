//! Recording, clip marks and the event log, on a thread of their own.

use std::collections::HashMap;
use std::error::Error;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::tag_box::Target;
use jiff::ZonedDateTime;
use serde_json::{Value, json};
use touchstone_capture::{AudioChunk, Frame};
use touchstone_core::{Config, EncoderChoice};
use touchstone_cover::Showing;
use touchstone_library::{
    Activity, ClipMusic, Kind, Session, Span, default_log_path, log_screenshot, reuse_spelling,
};
use touchstone_log::EventLog;
use touchstone_media::{Encoder, video_duration_ms};
use touchstone_music::{Happened, Heard};
use touchstone_overlay::{Placement, Showing as OverlayShowing};
use touchstone_record::{Behind, Recording};

use crate::clips;
use crate::feed::Feed;
use crate::news::News;
use crate::selector::Selector;
use crate::sound::Sound;
use crate::voice::YOURS;

/// How often to check that a recording is still healthy.
const CHECK_EVERY: Duration = Duration::from_millis(500);

/// Times are taken when the key is pressed, so a busy disk cannot shift a mark.
pub enum Command {
    ToggleRecording(Instant),
    ToggleClip(Instant),
    /// Switch to the source with this number.
    Choose(u8),
    ScreenshotSaved(PathBuf, Instant),
    /// Set in the order the keys were pressed, so a clip started right after gets them.
    Tag(Target, Vec<String>),
    /// Something changed in the live music, at this moment.
    Music(Happened, Instant),
    /// The same for the Green Room.
    Playlist(Happened, Instant),
    /// The Green Room plays these songs, in this order, and skips those.
    PlaylistChanged(Vec<PathBuf>, Vec<PathBuf>),
    /// The Green Room shows this from now on, and its songs start after this many seconds.
    GreenRoom(PathBuf, u32),
    /// This commercial is shown from now on, after all the others.
    CommercialAdded(PathBuf),
    CommercialRemoved(PathBuf),
    /// This many seconds go by between two of them.
    CommercialsEvery(u64),
    /// One was put on the air at this moment.
    CommercialPlayed(PathBuf, Instant),
    /// The curtain went down or up at this moment.
    Curtain(bool, Instant),
    /// Something was covered or uncovered at this moment.
    Cover(Showing, Instant),
    /// An overlay was put on (`shown`) or left somewhere (`placed`) at this moment.
    Overlay(&'static str, OverlayShowing, Instant),
    OverlayHidden(Instant),
    /// The source with this name got another volume at this moment.
    Volume(String, u8, Instant),
    /// This character went into the dressing room or onto the screen.
    Character(String),
    /// This character got this mood at this moment.
    Mood(String, String, Instant),
    /// Whatever changed about a clip.
    Edit {
        recording: String,
        number: usize,
        span: Option<Span>,
        music: Option<ClipMusic>,
    },
    Toss {
        recording: String,
        number: usize,
        tossed: bool,
    },
}

/// What the window shows about the recording.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub kind: Kind,
    pub started: Instant,
    /// Clips finished so far.
    pub clips: usize,
    /// When the clip being marked began.
    pub clip_started: Option<Instant>,
}

/// The recording that the camera thread feeds, if there is one.
#[derive(Clone, Default)]
pub struct Tape(Arc<Mutex<Option<Rolling>>>);

struct Rolling {
    recording: Recording,
    sound_rate: Option<u32>,
}

impl Tape {
    /// Adds a frame if recording.
    pub fn push(&self, frame: &Arc<Frame>, captured: Instant) {
        if let Some(rolling) = &*self.0.lock().unwrap() {
            rolling.recording.push(frame.clone(), captured);
        }
    }

    /// How well the recorder keeps up. All zero if there is no recording.
    pub fn behind(&self) -> Behind {
        let rolling = self.0.lock().unwrap();
        rolling
            .as_ref()
            .map_or_else(Behind::default, |r| r.recording.behind())
    }

    /// Adds sound if recording. A different input plugged in partway may run at another
    /// rate, which this recording cannot use.
    pub fn push_sound(&self, chunk: AudioChunk, rate: u32) {
        if let Some(rolling) = &*self.0.lock().unwrap()
            && rolling.sound_rate == Some(rate)
        {
            rolling.recording.push_sound(chunk);
        }
    }

    /// Adds your voice if recording, in 48 kHz stereo.
    pub fn push_voice(&self, chunk: AudioChunk) {
        if let Some(rolling) = &*self.0.lock().unwrap() {
            rolling.recording.push_voice(chunk);
        }
    }

    /// Your microphone was turned off.
    pub fn pause_voice(&self) {
        if let Some(rolling) = &*self.0.lock().unwrap() {
            rolling.recording.pause_voice();
        }
    }

    /// Adds music if recording.
    pub fn push_music(&self, heard: &Heard<'_>) {
        if let Some(rolling) = &*self.0.lock().unwrap() {
            let recording = &rolling.recording;
            recording.push_music(heard.at, heard.samples, heard.gain);
        }
    }

    fn is_broken(&self) -> bool {
        let rolling = self.0.lock().unwrap();
        rolling.as_ref().is_some_and(|r| r.recording.is_broken())
    }

    fn insert(&self, rolling: Rolling) {
        *self.0.lock().unwrap() = Some(rolling);
    }

    fn take(&self) -> Option<Rolling> {
        self.0.lock().unwrap().take()
    }
}

/// The window's handle on the recorder.
#[derive(Clone)]
pub struct Recorder {
    commands: Sender<Command>,
    progress: Arc<Mutex<Option<Progress>>>,
    sessions: Arc<Mutex<Vec<Session>>>,
    tags: Arc<Mutex<Vec<String>>>,
}

impl Recorder {
    pub fn new() -> (Self, Receiver<Command>) {
        let (commands, receiver) = mpsc::channel();
        let recorder = Self {
            commands,
            progress: Arc::default(),
            sessions: Arc::default(),
            tags: Arc::default(),
        };
        (recorder, receiver)
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn progress(&self) -> Option<Progress> {
        *self.progress.lock().unwrap()
    }

    /// The tags given to whatever is captured now.
    pub fn tags(&self) -> Vec<String> {
        self.tags.lock().unwrap().clone()
    }

    /// Everything captured so far, oldest first.
    pub fn sessions(&self) -> Vec<Session> {
        self.sessions.lock().unwrap().clone()
    }

    pub fn start(
        &self,
        config: Config,
        commands: Receiver<Command>,
        selector: Selector,
        feed: Feed,
        sound: Sound,
        news: News,
    ) {
        let (progress, sessions) = (self.progress.clone(), self.sessions.clone());
        let tags = self.tags.clone();
        thread::spawn(move || {
            let worker = Worker::new(config, selector, feed, sound, news.clone(), progress, tags);
            let mut worker = match worker {
                Ok(worker) => worker,
                Err(error) => return news.say(format!("Recording is off: {error}")),
            };
            worker.publish(&sessions);
            loop {
                let outcome = match commands.recv_timeout(CHECK_EVERY) {
                    Ok(command) => {
                        let outcome = worker.handle(command);
                        worker.publish(&sessions);
                        outcome
                    }
                    Err(RecvTimeoutError::Timeout) => worker.check(),
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                if let Err(error) = outcome {
                    worker.news.say(format!("Something went wrong: {error}"));
                }
                worker.news.wake();
            }
        });
    }
}

/// The music that is on right now.
struct LiveMusic {
    song: PathBuf,
    volume: u8,
    since: Instant,
}

struct Worker {
    config: Config,
    selector: Selector,
    log: EventLog,
    encoder: Encoder,
    feed: Feed,
    sound: Sound,
    news: News,
    progress: Arc<Mutex<Option<Progress>>>,
    tags: Arc<Mutex<Vec<String>>>,
    session: Option<Session>,
    music: Option<LiveMusic>,
    /// Heard instead of the other music while the curtain is down, and since when.
    playlist: Option<(LiveMusic, Instant)>,
    activity: Activity,
    clip_exports: Sender<()>,
    /// Held for as long as the app runs, so two windows cannot share the log.
    _lock: File,
}

type Outcome = Result<(), Box<dyn Error>>;

impl Worker {
    fn new(
        config: Config,
        selector: Selector,
        feed: Feed,
        sound: Sound,
        news: News,
        progress: Arc<Mutex<Option<Progress>>>,
        tags: Arc<Mutex<Vec<String>>>,
    ) -> Result<Self, Box<dyn Error>> {
        let log_path = default_log_path().ok_or("could not find your data folder")?;
        let folder = log_path.parent().ok_or("could not find your data folder")?;
        fs::create_dir_all(folder)?;
        let lock = File::create(folder.join("studio.lock"))?;
        lock.try_lock()
            .map_err(|_| "Weekly Touchstone is already open in another window")?;

        let log = EventLog::open(&log_path)?;
        let encoder = choose_encoder(config.recording.encoder)?;
        recover(&log, &news)?;
        feed.overlay.remember(overlay_places(&log)?);
        sound.volumes.remember(source_volumes(&log)?);
        if let Some(changed) = log.of_type("playlist.changed")?.pop() {
            let paths = |key: &str| -> Vec<PathBuf> {
                let songs = changed.payload[key].as_array().into_iter().flatten();
                songs
                    .filter_map(|song| song.as_str().map(PathBuf::from))
                    .collect()
            };
            feed.playlist.set(paths("songs"), paths("skipped"));
        }
        // The newest one says what the room shows, and all of them how each video starts.
        for changed in log.of_type("green_room.changed")? {
            let Some(video) = changed.payload["video"].as_str().map(PathBuf::from) else {
                continue;
            };
            let seconds = changed.payload["songs_after"].as_u64().unwrap_or(0);
            feed.playlist.set_start(&video, seconds as u32);
            if video.is_file() {
                feed.curtain.set_video(Some(video));
            }
        }
        feed.curtain.set_commercials(commercials(&log)?);
        if let Some(changed) = log.of_type("commercials.every")?.pop()
            && let Some(seconds) = changed.payload["seconds"].as_u64()
        {
            feed.curtain
                .set_commercials_every(Duration::from_secs(seconds));
        }
        let details = json!({ "version": env!("CARGO_PKG_VERSION") });
        let activity = Activity::open(&log, &new_id(), &details)?;
        let clip_exports = clips::start(log_path, encoder.clone(), news.clone());
        Ok(Self {
            config,
            selector,
            log,
            encoder,
            feed,
            sound,
            news,
            progress,
            tags,
            session: None,
            music: None,
            playlist: None,
            activity,
            clip_exports,
            _lock: lock,
        })
    }

    fn handle(&mut self, command: Command) -> Outcome {
        match command {
            Command::ToggleRecording(at) => match self.session.as_ref().map(|s| s.kind) {
                None => self.start(Kind::Recording, at),
                Some(Kind::Recording) => self.stop(at),
                // Finish the clip, then start recording from the same moment.
                Some(Kind::Single) => {
                    self.stop(at)?;
                    self.start(Kind::Recording, at)
                }
            },
            Command::ToggleClip(at) => match self.session.as_ref().map(|s| s.kind) {
                None => self.start(Kind::Single, at),
                Some(Kind::Recording) => self.mark_clip(at),
                Some(Kind::Single) => self.stop(at),
            },
            Command::Tag(target, tags) => self.tag(target, tags),
            Command::Music(happened, at) => self.note_music(happened, at),
            Command::Playlist(happened, at) => self.note_playlist(happened, at),
            Command::PlaylistChanged(songs, skipped) => {
                let details = json!({ "songs": songs, "skipped": skipped });
                self.activity
                    .note(&self.log, "playlist.changed", &details)?;
                Ok(())
            }
            Command::GreenRoom(video, songs_after) => {
                let details = json!({ "video": video, "songs_after": songs_after });
                self.activity
                    .note(&self.log, "green_room.changed", &details)?;
                Ok(())
            }
            Command::CommercialAdded(video) => {
                let details = json!({ "video": video });
                self.activity
                    .note(&self.log, "commercial.added", &details)?;
                Ok(())
            }
            Command::CommercialRemoved(video) => {
                let details = json!({ "video": video });
                self.activity
                    .note(&self.log, "commercial.removed", &details)?;
                Ok(())
            }
            Command::CommercialsEvery(seconds) => {
                let details = json!({ "seconds": seconds });
                self.activity
                    .note(&self.log, "commercials.every", &details)?;
                Ok(())
            }
            Command::CommercialPlayed(video, at) => {
                self.note("commercial.played", json!({ "video": video }), at)
            }
            Command::Curtain(down, at) => {
                let kind = match down {
                    true => "curtain.lowered",
                    false => "curtain.raised",
                };
                self.note(kind, json!({}), at)
            }
            Command::Cover(showing, at) => {
                let details = cover_details(&showing);
                self.note("blur.changed", details, at)
            }
            Command::Overlay(what, showing, at) => {
                self.note(&format!("overlay.{what}"), overlay_details(&showing), at)
            }
            Command::OverlayHidden(at) => self.note("overlay.hidden", json!({}), at),
            Command::Character(name) => {
                let details = json!({ "character": name });
                self.activity
                    .note(&self.log, "character.chosen", &details)?;
                Ok(())
            }
            Command::Mood(character, mood, at) => {
                self.note("mood.chosen", mood_details(&character, &mood), at)
            }
            Command::Volume(source, volume, at) => {
                self.note("source.volume", volume_details(&source, volume), at)
            }
            Command::Edit {
                recording,
                number,
                span,
                music,
            } => {
                let mut session = self.find(&recording)?;
                if let Some(span) = span {
                    session.trim(&self.log, number, span)?;
                }
                if let Some(music) = music {
                    session.set_clip_music(&self.log, number, &music)?;
                }
                self.export(&session)?;
                Ok(())
            }
            Command::Toss {
                recording,
                number,
                tossed,
            } => self.toss(&recording, number, tossed),
            Command::Choose(number) => self.choose(number),
            Command::ScreenshotSaved(path, at) => {
                let during = self.session.as_ref().zip(self.progress());
                let during = during.map(|(s, p)| (s.id.as_str(), millis(p.started, at)));
                Ok(log_screenshot(
                    &self.log,
                    &path,
                    during,
                    &self.current_tags(),
                )?)
            }
        }
    }

    /// Never while capturing. Commands are handled in the order the keys were pressed,
    /// so a switch cannot slip in just after recording starts.
    fn choose(&mut self, number: u8) -> Outcome {
        if self.session.is_some() {
            self.news.say("Stop recording first, then switch sources");
            return Ok(());
        }
        match self.selector.find(number) {
            None => self.news.say(format!("There is no source {number}")),
            Some(place) if place == self.selector.current() => {}
            Some(place) => {
                let source = &self.selector.all()[place];
                if !source.is_dressing_room() && source.video_device().is_err() {
                    self.news.say(format!("{} is not connected", source.name));
                    return Ok(());
                }
                let details = json!({ "number": source.number, "name": source.name });
                self.activity.note(&self.log, "source.chosen", &details)?;
                self.selector.select(place);
                self.feed.clear();
                self.sound.clear();
            }
        }
        Ok(())
    }

    /// Writes down a change in the live music. If something is being recorded, it is part
    /// of that recording's story too.
    fn note_music(&mut self, happened: Happened, at: Instant) -> Outcome {
        let (kind, details) = match happened {
            Happened::Started { song, volume } => {
                self.music = Some(LiveMusic {
                    song,
                    volume,
                    since: at,
                });
                ("music.started", self.music_details(at))
            }
            Happened::Volume(volume) => {
                if let Some(music) = &mut self.music {
                    music.volume = volume;
                }
                ("music.volume", json!({ "volume": volume }))
            }
            Happened::Mode(mode) => ("music.mode", json!({ "mode": mode.name() })),
            Happened::Stopped => {
                self.music = None;
                ("music.stopped", json!({}))
            }
            Happened::Failed(problem) => {
                self.news.say(problem);
                return Ok(());
            }
        };
        self.note(kind, details, at)
    }

    /// The Green Room's songs take the place of the other music for a while. For a
    /// recording that is all the same music.
    fn note_playlist(&mut self, happened: Happened, at: Instant) -> Outcome {
        let (kind, details) = match happened {
            Happened::Started { song, volume } => {
                let began = self.playlist.as_ref().map_or(at, |(_, began)| *began);
                let playing = LiveMusic {
                    song,
                    volume,
                    since: at,
                };
                self.playlist = Some((playing, began));
                ("music.started", self.music_details(at))
            }
            Happened::Volume(volume) => {
                if let Some((playing, _)) = &mut self.playlist {
                    playing.volume = volume;
                }
                ("music.volume", json!({ "volume": volume }))
            }
            Happened::Stopped => {
                let away = self.playlist.take();
                let away = away.map(|(_, began)| at.saturating_duration_since(began));
                match (&mut self.music, away) {
                    (Some(music), Some(away)) => {
                        // It waited where it was.
                        music.since += away;
                        ("music.started", self.music_details(at))
                    }
                    _ => ("music.stopped", json!({})),
                }
            }
            Happened::Mode(_) => return Ok(()),
            Happened::Failed(problem) => {
                self.news.say(problem);
                return Ok(());
            }
        };
        self.note(kind, details, at)
    }

    /// Writes something down for this run of the app, and for the recording if there is
    /// one, along with where in it that was.
    fn note(&mut self, kind: &str, mut details: Value, at: Instant) -> Outcome {
        self.activity.note(&self.log, kind, &details)?;
        let started = self.progress().map(|progress| progress.started);
        if let Some((session, started)) = self.session.as_mut().zip(started) {
            details["at_ms"] = millis(started, at).into();
            session.note(&self.log, kind, details)?;
        }
        Ok(())
    }

    fn music_details(&self, at: Instant) -> Value {
        let music = self.playlist.as_ref().map(|(playing, _)| playing);
        match music.or(self.music.as_ref()) {
            Some(music) => json!({
                "song": music.song.to_string_lossy(),
                "volume": music.volume,
                "song_at_ms": millis(music.since, at),
            }),
            None => json!({}),
        }
    }

    /// Ends the recording if the camera or FFmpeg has stopped, keeping what was saved.
    fn check(&mut self) -> Outcome {
        if self.session.is_none() {
            return Ok(());
        }
        let camera_lost = self.feed.latest_frame(self.selector.current()).is_none();
        if camera_lost || self.feed.tape.is_broken() {
            self.stop(Instant::now())?;
        }
        Ok(())
    }

    fn start(&mut self, kind: Kind, at: Instant) -> Outcome {
        let Some((frame, fps)) = self
            .feed
            .latest_frame(self.selector.current())
            .zip(self.feed.fps())
        else {
            self.news.say("Cannot record: the camera is not running");
            return Ok(());
        };
        let id = new_id();
        let folder = self
            .config
            .folders
            .recordings()
            .ok_or("could not find your Videos folder")?;
        let video = match kind {
            Kind::Recording => folder.join(&id).join("recording.mkv"),
            Kind::Single => Session::single_video(&folder.join("clips"), &id),
        };
        fs::create_dir_all(video.parent().unwrap_or(&folder))?;

        let sound_rate = self.sound.input().map(|input| input.rate);
        let recording = Recording::start(&video, at, &frame, fps, sound_rate, &self.encoder)?;
        recording.push(frame, at);
        self.session = Some(Session::start(
            &self.log,
            &id,
            kind,
            &video,
            fps,
            &self.current_tags(),
        )?);
        if self.feed.curtain.is_down()
            && let Some(session) = &mut self.session
        {
            session.note(&self.log, "curtain.lowered", json!({ "at_ms": 0 }))?;
        }
        if self.music.is_some() || self.playlist.is_some() {
            let mut details = self.music_details(at);
            details["at_ms"] = 0.into();
            if let Some(session) = &mut self.session {
                session.note(&self.log, "music.started", details)?;
            }
        }
        let showing = self.feed.cover.showing();
        if !showing.parts.is_empty()
            && let Some(session) = &mut self.session
        {
            let mut details = cover_details(&showing);
            details["at_ms"] = 0.into();
            session.note(&self.log, "blur.changed", details)?;
        }
        if let Some(showing) = self.feed.overlay.showing()
            && let Some(session) = &mut self.session
        {
            let mut details = overlay_details(&showing);
            details["at_ms"] = 0.into();
            session.note(&self.log, "overlay.shown", details)?;
            if let Some(actor) = self.feed.cast.actor().filter(|_| showing.is_moving) {
                let mood = actor.moods().nth(actor.mood()).unwrap_or_default();
                let mut details = mood_details(actor.name(), mood);
                details["at_ms"] = 0.into();
                session.note(&self.log, "mood.chosen", details)?;
                let volume = self.sound.volumes.of(YOURS);
                let mut details = volume_details(YOURS, volume);
                details["at_ms"] = 0.into();
                session.note(&self.log, "source.volume", details)?;
            }
        }
        if let Some(source) = self.selector.source()
            && let Some(session) = &mut self.session
        {
            let volume = self.sound.volumes.of(&source.name);
            let mut details = volume_details(&source.name, volume);
            details["at_ms"] = 0.into();
            session.note(&self.log, "source.volume", details)?;
        }
        self.feed.tape.insert(Rolling {
            recording,
            sound_rate,
        });
        self.set_progress(Some(Progress {
            kind,
            started: at,
            clips: 0,
            clip_started: None,
        }));
        let what = match kind {
            Kind::Recording => "Recording",
            Kind::Single => "Clipping",
        };
        self.news
            .say(format!("{what} with {}", self.encoder.name()));
        Ok(())
    }

    fn mark_clip(&mut self, at: Instant) -> Outcome {
        let tags = self.current_tags();
        let Some((session, mut progress)) =
            self.session.as_mut().zip(*self.progress.lock().unwrap())
        else {
            return Ok(());
        };
        let (number, open) = session.toggle_clip(&self.log, millis(progress.started, at), &tags)?;
        progress.clips = session.clips.len();
        progress.clip_started = open.then_some(at);
        self.set_progress(Some(progress));
        self.news.say(match open {
            true => format!("Clip {number} started"),
            false => format!("Clip {number} marked"),
        });
        Ok(())
    }

    fn stop(&mut self, at: Instant) -> Outcome {
        let (Some(mut session), Some(rolling)) = (self.session.take(), self.feed.tape.take())
        else {
            return Ok(());
        };
        self.set_progress(None);
        let elapsed = at.saturating_duration_since(rolling.recording.started());
        let lost = rolling.recording.behind().lost;
        if lost > 0 {
            // Finishing the file can take a while, and this should be known even if it fails.
            session.note(&self.log, "recording.fell_behind", json!({ "lost": lost }))?;
        }
        let finished = rolling.recording.stop(at);
        match &finished {
            Ok(()) => session.stop(&self.log, elapsed.as_millis() as i64)?,
            // Keep whatever made it to disk.
            Err(_) => session.recover(&self.log, video_duration_ms(&session.video).unwrap_or(0))?,
        }
        let clips = self.export(&session)?;
        finished?;
        if session.kind == Kind::Single {
            return Ok(());
        }
        self.news.say(match clips {
            _ if lost > 0 => format!("Recording saved, but {lost} pictures are missing"),
            0 => format!("Saved {}", session.video.display()),
            1 => "Recording saved, exporting 1 clip".into(),
            n => format!("Recording saved, exporting {n} clips"),
        });
        Ok(())
    }

    fn tag(&mut self, target: Target, tags: Vec<String>) -> Outcome {
        let all = Session::all(&self.log)?;
        // Newest first, so the latest way of writing a tag is the one that sticks.
        let known = all.iter().rev().flat_map(|session| {
            let clips = session.clips.iter().flat_map(|clip| &clip.tags);
            session.tags.iter().chain(clips)
        });
        let tags = reuse_spelling(tags, known);
        match target {
            Target::Live => {
                if let Some(session) = &mut self.session {
                    session.add_tags(&self.log, &tags)?;
                }
                let details = json!({ "tags": tags });
                self.activity.note(&self.log, "tags.set", &details)?;
                *self.tags.lock().unwrap() = tags;
            }
            Target::Clip { recording, number } => {
                self.find(&recording)?.tag_clip(&self.log, number, &tags)?;
            }
            Target::Recording(recording) => self.find(&recording)?.tag_all(&self.log, &tags)?,
        }
        Ok(())
    }

    fn current_tags(&self) -> Vec<String> {
        self.tags.lock().unwrap().clone()
    }

    /// Tosses a clip or brings it back. The file goes, but the log can remake it. A clip
    /// taken on its own has no recording to remake it from, so its file is kept aside.
    fn toss(&mut self, recording: &str, number: usize, tossed: bool) -> Outcome {
        let mut session = self.find(recording)?;
        session.set_tossed(&self.log, number, tossed)?;
        let (file, aside) = (session.clip_file(number), session.tossed_file());
        match (session.kind, tossed) {
            (Kind::Recording, true) => ignore_missing(fs::remove_file(&file))?,
            (Kind::Single, true) => {
                fs::create_dir_all(aside.parent().unwrap_or(&aside))?;
                ignore_missing(fs::rename(&file, &aside))?;
            }
            (Kind::Recording, false) => {}
            (Kind::Single, false) => ignore_missing(fs::rename(&aside, &file))?,
        }
        if tossed {
            self.news.say("Tossed. X brings it back");
        } else {
            self.export(&session)?;
        }
        Ok(())
    }

    fn find(&self, id: &str) -> Result<Session, Box<dyn Error>> {
        Ok(Session::load(&self.log, id)?.ok_or("that recording is not in the log")?)
    }

    /// Queues whatever needs exporting, and returns how many clips there are.
    fn export(&self, session: &Session) -> Result<usize, Box<dyn Error>> {
        let clips = session.queue_clips(&self.log)?;
        let _ = self.clip_exports.send(());
        Ok(clips)
    }

    /// Lets the window see the newest list of recordings.
    fn publish(&self, sessions: &Mutex<Vec<Session>>) {
        match Session::all(&self.log) {
            Ok(all) => *sessions.lock().unwrap() = all,
            Err(error) => self.news.say(error.to_string()),
        }
    }

    fn progress(&self) -> Option<Progress> {
        *self.progress.lock().unwrap()
    }

    fn set_progress(&self, progress: Option<Progress>) {
        *self.progress.lock().unwrap() = progress;
    }
}

fn overlay_details(showing: &OverlayShowing) -> Value {
    json!({ "picture": showing.name, "place": showing.placement })
}

/// Where each overlay was last left. One that cannot be read just starts over.
fn overlay_places(log: &EventLog) -> Result<HashMap<String, Placement>, Box<dyn Error>> {
    let events = log.of_type("overlay.placed")?;
    let places = events.into_iter().filter_map(|mut event| {
        let name = event.payload["picture"].as_str()?.to_string();
        let place = serde_json::from_value(event.payload["place"].take()).ok()?;
        Some((name, place))
    });
    Ok(places.collect())
}

fn mood_details(character: &str, mood: &str) -> Value {
    json!({ "character": character, "mood": mood })
}

fn volume_details(source: &str, volume: u8) -> Value {
    json!({ "source": source, "volume": volume })
}

/// The commercials that were added and not taken out again, oldest first.
fn commercials(log: &EventLog) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let mut changes = log.of_type("commercial.added")?;
    changes.extend(log.of_type("commercial.removed")?);
    changes.sort_by_key(|change| change.seq);
    let mut videos: Vec<PathBuf> = Vec::new();
    for change in changes {
        let Some(video) = change.payload["video"].as_str().map(PathBuf::from) else {
            continue;
        };
        videos.retain(|other| *other != video);
        if change.kind == "commercial.added" {
            videos.push(video);
        }
    }
    Ok(videos)
}

/// The volume each source was last given.
fn source_volumes(log: &EventLog) -> Result<HashMap<String, u8>, Box<dyn Error>> {
    let events = log.of_type("source.volume")?;
    let volumes = events.into_iter().filter_map(|event| {
        let source = event.payload["source"].as_str()?.to_string();
        Some((source, event.payload["volume"].as_u64()?.try_into().ok()?))
    });
    Ok(volumes.collect())
}

fn cover_details(showing: &Showing) -> Value {
    let parts: Vec<_> = showing.parts.iter().map(|part| part.name()).collect();
    json!({ "parts": parts, "words": showing.words })
}

/// The local time, which also keeps folders in order.
fn new_id() -> String {
    ZonedDateTime::now()
        .strftime("%Y-%m-%d_%H-%M-%S-%3f")
        .to_string()
}

fn ignore_missing(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

fn choose_encoder(choice: EncoderChoice) -> Result<Encoder, Box<dyn Error>> {
    let wanted = |encoder: &Encoder| match choice {
        EncoderChoice::Auto => true,
        EncoderChoice::Nvenc => matches!(encoder, Encoder::Nvenc),
        EncoderChoice::Vaapi => matches!(encoder, Encoder::Vaapi(_)),
        EncoderChoice::X264 => matches!(encoder, Encoder::X264),
    };
    let choices = Encoder::all().into_iter().filter(wanted).collect();
    Encoder::first_working(choices).map_err(|error| match choice {
        EncoderChoice::Auto => error.into(),
        _ => format!("the encoder in your config does not work: {error}").into(),
    })
}

/// Finishes recordings that a crash or a closed window cut short, and makes sure every
/// clip has its export queued.
fn recover(log: &EventLog, news: &News) -> Outcome {
    for mut session in Session::all(log)? {
        if !session.finished {
            let length = video_duration_ms(Path::new(&session.video)).unwrap_or(0);
            session.recover(log, length)?;
            news.say(format!("Recovered recording {}", session.id));
        }
        session.queue_clips(log)?;
    }
    Ok(())
}

fn millis(from: Instant, to: Instant) -> i64 {
    to.saturating_duration_since(from).as_millis() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commercials_go_from_the_oldest_to_the_newest() {
        let path = std::env::temp_dir().join(format!("commercials-{}.db", std::process::id()));
        let log = EventLog::open(&path).unwrap();
        assert!(commercials(&log).unwrap().is_empty());
        let mut activity = Activity::open(&log, &new_id(), &json!({})).unwrap();
        for (kind, video) in [
            ("added", "b.mp4"),
            ("added", "a.mp4"),
            ("added", "c.mp4"),
            ("removed", "a.mp4"),
            ("removed", "b.mp4"),
            ("added", "b.mp4"),
        ] {
            let details = json!({ "video": video });
            let kind = format!("commercial.{kind}");
            activity.note(&log, &kind, &details).unwrap();
        }
        let expected = ["c.mp4", "b.mp4"].map(PathBuf::from);
        assert_eq!(commercials(&log).unwrap(), expected);
        fs::remove_file(&path).unwrap();
    }
}
