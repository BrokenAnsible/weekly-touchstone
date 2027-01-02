//! Recording, clip marks and the event log, on a thread of their own.

use std::collections::HashMap;
use std::collections::VecDeque;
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
    Activity, ClipMusic, Kind, Session, Span, article, default_log_path, log_article,
    log_screenshot, reuse_spelling,
};
use touchstone_live::{
    AudienceAddress, Broadcast, Phase, Quality, Relay, Service, Traffic, Viewers, Watcher,
};
use touchstone_log::EventLog;
use touchstone_media::{Encoder, video_duration_ms};
use touchstone_music::{Happened, Heard};
use touchstone_overlay::{Placement, Showing as OverlayShowing};
use touchstone_record::{Behind, Output, Recording};
use touchstone_secrets::Secret;

use crate::clips;
use crate::feed::Feed;
use crate::news::News;
use crate::selector::Selector;
use crate::sound::Sound;
use crate::voice::YOURS;

/// How often to check that a recording is still healthy.
/// How far back the numbers of a stream go.
const LOOK_BACK: Duration = Duration::from_secs(5);
/// How often a stream is written down while it is on. If the app is cut off, this much at
/// most is missing from the history.
const REPORT_EVERY: Duration = Duration::from_secs(60);
/// A connection this slow within that time is worth a word.
const ENOUGH_TO_SEE: Duration = Duration::from_millis(500);
const CHECK_EVERY: Duration = Duration::from_millis(500);

/// Times are taken when the key is pressed, so a busy disk cannot shift a mark.
pub enum Command {
    ToggleRecording(Instant),
    ToggleClip(Instant),
    /// Switch to the source with this number.
    Choose(u8),
    ScreenshotSaved(PathBuf, touchstone_library::Look, Instant),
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
    /// Stream to this service. The key comes from the password store.
    /// With where to ask who is watching, if that was set up.
    GoLive(Service, Secret, Option<AudienceAddress>, Instant),
    EndLive(Instant),
    /// You went on (`true`) or off the air at this moment.
    Mic(bool, Instant),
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
    /// Makes a picture of a clip, to write about. Without a moment it is the first one.
    Article {
        recording: String,
        number: usize,
        at_ms: Option<i64>,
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

/// What the window shows about a stream.
#[derive(Debug, Clone, PartialEq)]
pub struct LiveProgress {
    pub service: String,
    pub started: Instant,
    pub phase: Phase,
    /// What went out lately, in thousands of bits per second.
    pub kbps: u32,
    pub trouble: Option<Trouble>,
    pub viewers: Viewers,
}

/// Why viewers may see a stream stand still.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Trouble {
    /// The connection takes less than there is to send.
    Connection,
    /// The device sent no pictures for a moment.
    Device,
}

/// Whatever the camera thread feeds: a recording, a stream, or both.
#[derive(Clone, Default)]
pub struct Tape(Arc<Mutex<Rolls>>);

#[derive(Default)]
struct Rolls {
    recording: Option<Rolling>,
    live: Option<Rolling>,
}

struct Rolling {
    recording: Recording,
    sound_rate: Option<u32>,
}

impl Tape {
    fn each(&self, act: impl Fn(&Rolling)) {
        let rolls = self.0.lock().unwrap();
        rolls.recording.iter().chain(&rolls.live).for_each(act);
    }

    pub fn push(&self, frame: &Arc<Frame>, captured: Instant) {
        self.each(|r| r.recording.push(frame.clone(), captured));
    }

    /// How well the recorder keeps up. All zero if there is no recording.
    pub fn behind(&self) -> Behind {
        let rolls = self.0.lock().unwrap();
        rolls
            .recording
            .as_ref()
            .map_or_else(Behind::default, |r| r.recording.behind())
    }

    /// A different input plugged in partway may run at another rate, which cannot be used.
    pub fn push_sound(&self, chunk: AudioChunk, rate: u32) {
        self.each(|r| {
            if r.sound_rate == Some(rate) {
                r.recording.push_sound(chunk.clone());
            }
        });
    }

    /// Adds your voice, in 48 kHz stereo.
    pub fn push_voice(&self, chunk: AudioChunk) {
        self.each(|r| r.recording.push_voice(chunk.clone()));
    }

    /// Your microphone was turned off.
    pub fn pause_voice(&self) {
        self.each(|r| r.recording.pause_voice());
    }

    pub fn push_music(&self, heard: &Heard<'_>) {
        self.each(|r| r.recording.push_music(heard.at, heard.samples, heard.gain));
    }

    fn is_broken(&self) -> bool {
        let rolls = self.0.lock().unwrap();
        let broken = |r: &Rolling| r.recording.is_broken();
        rolls.recording.as_ref().is_some_and(broken)
    }

    fn insert(&self, rolling: Rolling) {
        self.0.lock().unwrap().recording = Some(rolling);
    }

    fn take(&self) -> Option<Rolling> {
        self.0.lock().unwrap().recording.take()
    }

    fn is_live_broken(&self) -> bool {
        let rolls = self.0.lock().unwrap();
        let broken = |r: &Rolling| r.recording.is_broken();
        rolls.live.as_ref().is_some_and(broken)
    }

    /// How many pictures had to stand in for ones that a device did not send.
    fn live_filled(&self) -> usize {
        let rolls = self.0.lock().unwrap();
        let live = rolls.live.as_ref();
        live.map_or(0, |r| r.recording.behind().filled)
    }

    fn insert_live(&self, rolling: Rolling) {
        self.0.lock().unwrap().live = Some(rolling);
    }

    fn take_live(&self) -> Option<Rolling> {
        self.0.lock().unwrap().live.take()
    }
}

/// The picture of a clip that is ready to be written about.
pub struct ArticleReady {
    pub name: String,
    pub is_new: bool,
}

/// The window's handle on the recorder.
#[derive(Clone)]
pub struct Recorder {
    commands: Sender<Command>,
    progress: Arc<Mutex<Option<Progress>>>,
    live: Arc<Mutex<Option<LiveProgress>>>,
    sessions: Arc<Mutex<Vec<Session>>>,
    tags: Arc<Mutex<Vec<String>>>,
    article: Arc<Mutex<Option<ArticleReady>>>,
}

impl Recorder {
    pub fn new() -> (Self, Receiver<Command>) {
        let (commands, receiver) = mpsc::channel();
        let recorder = Self {
            commands,
            progress: Arc::default(),
            live: Arc::default(),
            sessions: Arc::default(),
            tags: Arc::default(),
            article: Arc::default(),
        };
        (recorder, receiver)
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn progress(&self) -> Option<Progress> {
        *self.progress.lock().unwrap()
    }

    /// The stream, if there is one.
    pub fn live(&self) -> Option<LiveProgress> {
        self.live.lock().unwrap().clone()
    }

    /// Ends the stream when the app closes, and waits a moment for it to be written down.
    pub fn finish_live(&self) {
        if self.live().is_none() {
            return;
        }
        self.send(Command::EndLive(Instant::now()));
        let started = Instant::now();
        while self.live().is_some() && started.elapsed() < Duration::from_secs(2) {
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Sources cannot change in the middle of a recording or a stream.
    pub fn is_busy(&self) -> bool {
        self.progress().is_some() || self.live().is_some()
    }

    /// The tags given to whatever is captured now.
    pub fn tags(&self) -> Vec<String> {
        self.tags.lock().unwrap().clone()
    }

    /// Set once, when the picture of an article is ready.
    pub fn take_article(&self) -> Option<ArticleReady> {
        self.article.lock().unwrap().take()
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
        let (tags, live) = (self.tags.clone(), self.live.clone());
        let article = self.article.clone();
        thread::spawn(move || {
            let worker = Worker::new(config, selector, feed, sound, news.clone(), progress, tags);
            let mut worker = match worker {
                Ok(worker) => Worker {
                    live_shown: live,
                    article,
                    ..worker
                },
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

/// A stream that is on.
struct Show {
    service: String,
    started: Instant,
    phase: Phase,
    relay: Relay,
    /// The last few looks at it, oldest first.
    looks: VecDeque<Look>,
    /// When the service first took it.
    connected: Option<Instant>,
    /// When it was last written down, and how much had been sent by then.
    reported: (Instant, u64),
    watcher: Option<Watcher>,
}

/// What there was so far at one moment.
#[derive(Clone, Copy)]
struct Look {
    at: Instant,
    traffic: Traffic,
    filled: usize,
}

impl Show {
    /// How it went in the last minute, if that has passed.
    fn report(&mut self, now: Instant) -> Option<Value> {
        let (since, before) = self.reported;
        let gone = now.saturating_duration_since(since);
        if gone < REPORT_EVERY {
            return None;
        }
        let bytes = self.relay.traffic().bytes;
        self.reported = (now, bytes);
        Some(json!({
            "service": self.service,
            "seconds": now.saturating_duration_since(self.started).as_secs(),
            "bytes": bytes,
            "kbps": average_kbps(bytes - before, gone),
            "watching": self.viewers().audience().watching,
            "likes": self.viewers().audience().likes,
            "followers": self.viewers().audience().followers,
        }))
    }

    fn viewers(&self) -> Viewers {
        let watcher = self.watcher.as_ref();
        watcher.map(Watcher::viewers).unwrap_or_default()
    }

    fn kbps(&self) -> u32 {
        let (Some(first), Some(last)) = (self.looks.front(), self.looks.back()) else {
            return 0;
        };
        let bytes = last.traffic.bytes - first.traffic.bytes;
        average_kbps(bytes, last.at.duration_since(first.at))
    }

    fn trouble(&self) -> Option<Trouble> {
        let (first, last) = self.looks.front().zip(self.looks.back())?;
        if last.traffic.slow - first.traffic.slow > ENOUGH_TO_SEE {
            return Some(Trouble::Connection);
        }
        (last.filled > first.filled).then_some(Trouble::Device)
    }
}

/// Thousands of bits per second. Over less than a second it would say little.
fn average_kbps(bytes: u64, time: Duration) -> u32 {
    let seconds = time.as_secs_f64();
    match seconds > 0.9 {
        true => (bytes as f64 * 8.0 / 1000.0 / seconds) as u32,
        false => 0,
    }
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
    live: Option<Show>,
    live_shown: Arc<Mutex<Option<LiveProgress>>>,
    article: Arc<Mutex<Option<ArticleReady>>>,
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
            live: None,
            live_shown: Arc::default(),
            article: Arc::default(),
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
            Command::GoLive(service, key, viewers, at) => self.go_live(&service, &key, viewers, at),
            Command::EndLive(at) => self.end_live(None, at),
            Command::Mic(on, at) => {
                let source = self.selector.source().map(|source| source.name);
                let kind = if on { "mic.on" } else { "mic.off" };
                self.note(kind, json!({ "source": source }), at)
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
                    let before = session.clip(number).map(|clip| clip.span.start_ms);
                    session.trim(&self.log, number, span)?;
                    // The first picture of an article stays the first. Another one was chosen.
                    if let Some(shot) = article(&self.log, &recording, number)?
                        && shot.recording.as_ref().map(|(_, at_ms)| *at_ms) == before
                    {
                        let file = self.save_frame(&session, number, span.start_ms)?;
                        shot.change_frame(&self.log, &file, span.start_ms)?;
                    }
                }
                if let Some(music) = music {
                    session.set_clip_music(&self.log, number, &music)?;
                }
                self.export(&session)?;
                Ok(())
            }
            Command::Article {
                recording,
                number,
                at_ms,
            } => self.open_article(&recording, number, at_ms),
            Command::Toss {
                recording,
                number,
                tossed,
            } => self.toss(&recording, number, tossed),
            Command::Choose(number) => self.choose(number),
            Command::ScreenshotSaved(path, look, at) => {
                let during = self.session.as_ref().zip(self.progress());
                let during = during.map(|(s, p)| (s.id.as_str(), millis(p.started, at)));
                Ok(log_screenshot(
                    &self.log,
                    &path,
                    during,
                    &self.current_tags(),
                    look,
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
        if self.live.is_some() {
            self.news.say("End the stream first, then switch sources");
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
        if self.session.is_none() && self.live.is_none() {
            return Ok(());
        }
        let camera_lost = self.feed.latest_frame(self.selector.current()).is_none();
        if self.session.is_some() && (camera_lost || self.feed.tape.is_broken()) {
            self.stop(Instant::now())?;
        }
        self.check_live(camera_lost)
    }

    fn check_live(&mut self, camera_lost: bool) -> Outcome {
        let Some(show) = &mut self.live else {
            return Ok(());
        };
        let now = Instant::now();
        let phase = show.relay.phase();
        let is_new = phase != show.phase;
        show.phase = phase.clone();
        let service = show.service.clone();
        if camera_lost {
            return self.end_live(Some("the camera stopped".into()), now);
        }
        if let Phase::Refused(reason) = phase {
            return self.end_live(Some(reason), now);
        }
        if self.feed.tape.is_live_broken() {
            return self.end_live(Some("FFmpeg stopped".into()), now);
        }
        if let Some(show) = &mut self.live {
            show.looks.push_back(Look {
                at: now,
                traffic: show.relay.traffic(),
                filled: self.feed.tape.live_filled(),
            });
            while show.looks.len() > 1 && now.duration_since(show.looks[0].at) > LOOK_BACK {
                show.looks.pop_front();
            }
        }
        self.show_live();
        if let Some(details) = self.live.as_mut().and_then(|show| show.report(now)) {
            // Only for the history of streams, so a recording does not get it as well.
            self.activity.note(&self.log, "live.progress", &details)?;
        }
        if is_new {
            if phase == Phase::Live
                && let Some(show) = &mut self.live
            {
                show.connected.get_or_insert(now);
            }
            let kind = match phase {
                Phase::Live => "live.connected",
                _ => "live.lost",
            };
            self.note(kind, json!({ "service": service }), now)?;
        }
        Ok(())
    }

    fn show_live(&self) {
        *self.live_shown.lock().unwrap() = self.live.as_ref().map(|show| LiveProgress {
            service: show.service.clone(),
            started: show.started,
            phase: show.phase.clone(),
            kbps: show.kbps(),
            trouble: show.trouble(),
            viewers: show.viewers(),
        });
    }

    fn go_live(
        &mut self,
        service: &Service,
        key: &Secret,
        viewers: Option<AudienceAddress>,
        at: Instant,
    ) -> Outcome {
        if self.live.is_some() {
            self.news.say("You are live already");
            return Ok(());
        }
        let Some((frame, fps)) = self
            .feed
            .latest_frame(self.selector.current())
            .zip(self.feed.fps())
        else {
            self.news.say("Cannot stream: there is no picture");
            return Ok(());
        };
        let sound_rate = self.sound.input().map(|input| input.rate);
        let broadcast = Broadcast::start(
            service,
            key,
            at,
            (&frame, fps),
            sound_rate,
            &self.encoder,
            Quality {
                kbps: self.config.live.bitrate,
                height: self.config.live.height,
                fps: self.config.live.fps,
            },
        )?;
        let (recording, relay) = broadcast.split();
        recording.push(frame, at);
        self.feed.tape.insert_live(Rolling {
            recording,
            sound_rate,
        });
        // Never the key.
        let details = json!({
            "service": service.name,
            "source": self.selector.source().map(|source| source.name),
            "height": self.config.live.height,
            "fps": self.config.live.fps,
            "bitrate": self.config.live.bitrate,
            "encoder": self.encoder.name(),
        });
        self.note("live.started", details, at)?;
        self.live = Some(Show {
            service: service.name.clone(),
            started: at,
            phase: Phase::Connecting,
            relay,
            looks: VecDeque::new(),
            connected: None,
            reported: (at, 0),
            watcher: viewers.map(Watcher::start),
        });
        self.show_live();
        Ok(())
    }

    /// `why` is only there if nobody asked for it to end.
    fn end_live(&mut self, why: Option<String>, at: Instant) -> Outcome {
        let (Some(show), Some(rolling)) = (self.live.take(), self.feed.tape.take_live()) else {
            return Ok(());
        };
        let seconds = at.saturating_duration_since(show.started).as_secs();
        let behind = rolling.recording.behind();
        let traffic = show.relay.traffic();
        let slow = traffic.slow.as_secs();
        let silent = (behind.filled as f64 / self.feed.fps().unwrap_or(60.0)) as u64;
        let audience = show.viewers().audience();
        let average = show
            .connected
            .map(|connected| average_kbps(traffic.bytes, at.saturating_duration_since(connected)));
        let details = json!({
            "service": show.service, "seconds": seconds, "lost": behind.lost, "why": why,
            "megabytes": traffic.bytes / 1_000_000,
            "bytes": traffic.bytes, "average_kbps": average,
            "connection_slow_seconds": slow, "device_silent_seconds": silent,
            "watching": audience.watching, "likes": audience.likes,
            "followers": audience.followers,
        });
        let noted = self.note("live.ended", details, at);
        // Only now, because whoever waits for the end wants it written down.
        self.show_live();
        noted?;
        self.news.say(match why {
            None if slow > 0 => format!(
                "The stream to {} has ended. Your connection was too slow for {slow} s of it",
                show.service
            ),
            None => format!("The stream to {} has ended", show.service),
            Some(why) => format!("You are not live on {} any more: {why}", show.service),
        });
        // The last of it may take a moment to arrive.
        thread::spawn(move || {
            let _ = rolling.recording.stop(at);
            show.relay.stop();
        });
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
        let recording = Recording::start(
            Output::File(video.clone()),
            at,
            &frame,
            fps,
            sound_rate,
            &self.encoder,
        )?;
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

    /// Makes sure that a clip has a picture to write about, and lets the window open it.
    fn open_article(&self, recording: &str, number: usize, at_ms: Option<i64>) -> Outcome {
        let session = self.find(recording)?;
        let clip = session.clip(number).ok_or("that clip is gone")?;
        let first = clip.span.start_ms;
        let shot = article(&self.log, recording, number)?;
        let is_new = shot.is_none();
        let name = match (shot, at_ms) {
            (Some(shot), None) => shot.name,
            (Some(shot), Some(at_ms)) => {
                let file = self.save_frame(&session, number, at_ms)?;
                shot.change_frame(&self.log, &file, at_ms)?;
                shot.name
            }
            (None, at_ms) => {
                let at_ms = at_ms.unwrap_or(first);
                let file = self.save_frame(&session, number, at_ms)?;
                log_article(&self.log, &file, recording, number, at_ms)?;
                file.to_string_lossy().into_owned()
            }
        };
        *self.article.lock().unwrap() = Some(ArticleReady { name, is_new });
        Ok(())
    }

    /// Every moment has its own file, because a picture in the log never changes.
    fn save_frame(
        &self,
        session: &Session,
        number: usize,
        at_ms: i64,
    ) -> Result<PathBuf, Box<dyn Error>> {
        let folder = self.config.folders.screenshots();
        let folder = folder.ok_or("could not find your Pictures folder")?;
        let file = folder.join(format!("{}-clip-{number:02}-{at_ms}.png", session.id));
        if !file.is_file() {
            let made = touchstone_edit::save_frame(&session.source(number), at_ms, &file);
            made.map_err(|error| format!("cannot get a picture of this clip: {error}"))?;
        }
        Ok(file)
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
