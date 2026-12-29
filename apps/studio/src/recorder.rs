//! Recording, clip marks and the event log, on a thread of their own.

use std::error::Error;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::tag_box::Target;
use jiff::ZonedDateTime;
use touchstone_capture::{AudioChunk, Frame};
use touchstone_core::{Config, EncoderChoice};
use touchstone_library::{Kind, Session, Span, default_log_path, log_screenshot, reuse_spelling};
use touchstone_log::EventLog;
use touchstone_media::{Encoder, video_duration_ms};
use touchstone_record::Recording;

use crate::clips;
use crate::feed::Feed;
use crate::news::News;
use crate::selector::Selector;
use crate::sound::Sound;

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
    Trim {
        recording: String,
        number: usize,
        span: Span,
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

    /// Adds sound if recording. A different input plugged in partway may run at another
    /// rate, which this recording cannot use.
    pub fn push_sound(&self, chunk: AudioChunk, rate: u32) {
        if let Some(rolling) = &*self.0.lock().unwrap()
            && rolling.sound_rate == Some(rate)
        {
            rolling.recording.push_sound(chunk);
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
            let mut worker =
                match Worker::new(config, selector, feed, sound, news.clone(), progress, tags) {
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
            Command::Trim {
                recording,
                number,
                span,
            } => {
                let mut session = self.find(&recording)?;
                session.trim(&self.log, number, span)?;
                self.export(&session)?;
                Ok(())
            }
            Command::Toss {
                recording,
                number,
                tossed,
            } => self.toss(&recording, number, tossed),
            Command::Choose(number) => {
                self.choose(number);
                Ok(())
            }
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
    fn choose(&mut self, number: u8) {
        if self.session.is_some() {
            self.news.say("Stop recording first, then switch sources");
            return;
        }
        match self.selector.find(number) {
            None => self.news.say(format!("There is no source {number}")),
            Some(place) if place == self.selector.current() => {}
            Some(place) => {
                let source = &self.selector.all()[place];
                if source.video_device().is_err() {
                    self.news.say(format!("{} is not connected", source.name));
                    return;
                }
                self.selector.select(place);
                self.feed.clear();
                self.sound.clear();
            }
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
        let id = ZonedDateTime::now()
            .strftime("%Y-%m-%d_%H-%M-%S-%3f")
            .to_string();
        let folder = self
            .config
            .folders
            .recordings()
            .ok_or("could not find your Videos folder")?;
        let video = match kind {
            Kind::Recording => folder.join(&id).join("recording.mkv"),
            Kind::Single => folder.join("clips").join(format!("{id}.recording.mkv")),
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
