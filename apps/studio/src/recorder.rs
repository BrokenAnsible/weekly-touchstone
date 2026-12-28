//! Recording, clip marks and the event log, on a thread of their own.

use std::error::Error;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use jiff::ZonedDateTime;
use touchstone_capture::Frame;
use touchstone_library::{Session, default_log_path, default_video_dir, log_screenshot};
use touchstone_log::EventLog;
use touchstone_media::{Encoder, video_duration_ms};
use touchstone_record::Recording;

use crate::clips;
use crate::feed::Feed;
use crate::news::News;

/// How often to check that a recording is still healthy.
const CHECK_EVERY: Duration = Duration::from_millis(500);

/// Times are taken when the key is pressed, so a busy disk cannot shift a mark.
pub enum Command {
    ToggleRecording(Instant),
    ToggleClip(Instant),
    ScreenshotSaved(PathBuf, Instant),
}

/// What the window shows about the recording.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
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
    started: Instant,
}

impl Tape {
    /// Adds a frame if recording.
    pub fn push(&self, frame: &Arc<Frame>, at: Instant) {
        if let Some(rolling) = &*self.0.lock().unwrap() {
            let at = at.saturating_duration_since(rolling.started);
            rolling.recording.push(frame.clone(), at);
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
}

impl Recorder {
    pub fn new() -> (Self, Receiver<Command>) {
        let (commands, receiver) = mpsc::channel();
        let recorder = Self {
            commands,
            progress: Arc::default(),
        };
        (recorder, receiver)
    }

    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    pub fn progress(&self) -> Option<Progress> {
        *self.progress.lock().unwrap()
    }

    pub fn start(&self, commands: Receiver<Command>, feed: Feed, news: News) {
        let progress = self.progress.clone();
        thread::spawn(move || {
            let mut worker = match Worker::new(feed, news.clone(), progress) {
                Ok(worker) => worker,
                Err(error) => return news.say(format!("Recording is off: {error}")),
            };
            loop {
                let outcome = match commands.recv_timeout(CHECK_EVERY) {
                    Ok(command) => worker.handle(command),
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
    log: EventLog,
    encoder: Encoder,
    feed: Feed,
    news: News,
    progress: Arc<Mutex<Option<Progress>>>,
    session: Option<Session>,
    clip_exports: Sender<()>,
    /// Held for as long as the app runs, so two windows cannot share the log.
    _lock: File,
}

type Outcome = Result<(), Box<dyn Error>>;

impl Worker {
    fn new(
        feed: Feed,
        news: News,
        progress: Arc<Mutex<Option<Progress>>>,
    ) -> Result<Self, Box<dyn Error>> {
        let log_path = default_log_path().ok_or("could not find your data folder")?;
        let folder = log_path.parent().ok_or("could not find your data folder")?;
        fs::create_dir_all(folder)?;
        let lock = File::create(folder.join("studio.lock"))?;
        lock.try_lock()
            .map_err(|_| "Weekly Touchstone is already open in another window")?;

        let log = EventLog::open(&log_path)?;
        let encoder = Encoder::detect()?;
        recover(&log, &news)?;
        let clip_exports = clips::start(log_path, encoder.clone(), news.clone());
        Ok(Self {
            log,
            encoder,
            feed,
            news,
            progress,
            session: None,
            clip_exports,
            _lock: lock,
        })
    }

    fn handle(&mut self, command: Command) -> Outcome {
        match command {
            Command::ToggleRecording(at) if self.session.is_none() => self.start(at),
            Command::ToggleRecording(at) => self.stop(at),
            Command::ToggleClip(at) => self.toggle_clip(at),
            Command::ScreenshotSaved(path, at) => {
                let during = self.session.as_ref().zip(self.progress());
                let during = during.map(|(s, p)| (s.id.as_str(), millis(p.started, at)));
                Ok(log_screenshot(&self.log, &path, during)?)
            }
        }
    }

    /// Ends the recording if the camera or FFmpeg has stopped, keeping what was saved.
    fn check(&mut self) -> Outcome {
        if self.session.is_none() {
            return Ok(());
        }
        let camera_lost = self.feed.latest_frame().is_none();
        if camera_lost || self.feed.tape.is_broken() {
            self.stop(Instant::now())?;
        }
        Ok(())
    }

    fn start(&mut self, at: Instant) -> Outcome {
        let Some((frame, fps)) = self.feed.latest_frame().zip(self.feed.fps()) else {
            self.news.say("Cannot record: the camera is not running");
            return Ok(());
        };
        let id = ZonedDateTime::now()
            .strftime("%Y-%m-%d_%H-%M-%S-%3f")
            .to_string();
        let folder = default_video_dir()
            .ok_or("could not find your Videos folder")?
            .join(&id);
        fs::create_dir_all(&folder)?;
        let video = folder.join("recording.mkv");

        let recording = Recording::start(&video, &frame, fps, &self.encoder)?;
        recording.push(frame, Duration::ZERO);
        self.session = Some(Session::start(&self.log, &id, &video)?);
        self.feed.tape.insert(Rolling {
            recording,
            started: at,
        });
        self.set_progress(Some(Progress {
            started: at,
            clips: 0,
            clip_started: None,
        }));
        self.news
            .say(format!("Recording with {}", self.encoder.name()));
        Ok(())
    }

    fn toggle_clip(&mut self, at: Instant) -> Outcome {
        let Some((session, mut progress)) =
            self.session.as_mut().zip(*self.progress.lock().unwrap())
        else {
            self.news.say("Start recording first, then mark clips");
            return Ok(());
        };
        let (number, open) = session.toggle_clip(&self.log, millis(progress.started, at))?;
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
        let elapsed = at.saturating_duration_since(rolling.started);
        let finished = rolling.recording.stop(elapsed);
        match &finished {
            Ok(()) => session.stop(&self.log, elapsed.as_millis() as i64)?,
            // Keep whatever made it to disk.
            Err(_) => session.recover(&self.log, video_duration_ms(&session.video).unwrap_or(0))?,
        }
        let clips = session.queue_clips(&self.log)?;
        let _ = self.clip_exports.send(());
        finished?;
        self.news.say(match clips {
            0 => format!("Saved {}", session.video.display()),
            1 => "Recording saved, exporting 1 clip".into(),
            n => format!("Recording saved, exporting {n} clips"),
        });
        Ok(())
    }

    fn progress(&self) -> Option<Progress> {
        *self.progress.lock().unwrap()
    }

    fn set_progress(&self, progress: Option<Progress>) {
        *self.progress.lock().unwrap() = progress;
    }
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
