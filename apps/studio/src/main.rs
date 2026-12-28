//! The Weekly Touchstone window: a live preview with keys to capture it.

mod clips;
mod feed;
mod news;
mod recorder;
mod screenshot;

use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use feed::{Feed, Status};
use news::News;
use recorder::{Command, Progress, Recorder};
use rune::tok::{self, type_};
use rune::{AppSpec, Chord, Color, Cx, El, KeyEvent, SurfaceFit, Tx, Waker, col, el, text};

// Fixed until the config file can change them.
const RECORD_KEY: &str = "r";
const CLIP_KEY: &str = "c";
const SCREENSHOT_KEY: &str = "s";

const MESSAGE_SECONDS: f64 = 5.0;

struct Studio {
    feed: Feed,
    recorder: Recorder,
    /// Taken by the recorder thread when it starts.
    commands: Option<Receiver<Command>>,
    news: News,
    inbox: Receiver<String>,

    // What the window last showed, so it only rebuilds when something changes.
    status: Status,
    progress: Option<String>,
    message: Option<Message>,
}

struct Message {
    text: String,
    shown_at: f64,
}

impl Studio {
    fn new() -> Self {
        let (sender, inbox) = mpsc::channel();
        let (recorder, commands) = Recorder::new();
        Self {
            feed: Feed::new(),
            recorder,
            commands: Some(commands),
            news: News::new(sender),
            inbox,
            status: Status::Starting,
            progress: None,
            message: None,
        }
    }
}

fn setup(studio: &mut Studio, waker: Waker) {
    studio.news.set_waker(waker.clone());
    studio.feed.start(waker);
    if let Some(commands) = studio.commands.take() {
        let (feed, news) = (studio.feed.clone(), studio.news.clone());
        studio.recorder.start(commands, feed, news);
    }
}

/// Picks up changes from the background threads. Returns whether to redraw.
fn poll(studio: &mut Studio, now: f64, _: &mut Tx) -> bool {
    let mut changed = false;

    let status = studio.feed.status();
    if status != studio.status {
        studio.status = status;
        changed = true;
    }
    let progress = studio.recorder.progress();
    let progress = progress.map(|p| describe_progress(&p, Instant::now()));
    if progress != studio.progress {
        studio.progress = progress;
        changed = true;
    }

    if let Some(text) = studio.inbox.try_iter().last() {
        studio.message = Some(Message {
            text,
            shown_at: now,
        });
        changed = true;
    } else if let Some(message) = &studio.message
        && now - message.shown_at >= MESSAGE_SECONDS
    {
        studio.message = None;
        changed = true;
    }
    changed
}

/// Returns whether the key was used.
fn on_key(studio: &mut Studio, event: &KeyEvent, tx: &mut Tx) -> bool {
    let is = |key| Chord::parse(key).is_ok_and(|chord| chord.matches(event));
    let action: fn(&Studio) = if is(RECORD_KEY) {
        |studio| {
            studio
                .recorder
                .send(Command::ToggleRecording(Instant::now()))
        }
    } else if is(CLIP_KEY) {
        |studio| studio.recorder.send(Command::ToggleClip(Instant::now()))
    } else if is(SCREENSHOT_KEY) {
        |studio| screenshot::take(&studio.feed, &studio.recorder, &studio.news)
    } else {
        return false;
    };
    // Holding a key down counts once.
    if !tx.key_repeat() {
        action(studio);
    }
    true
}

fn view(studio: &Studio, _: &mut Cx<Studio>) -> El {
    let theme = tok::theme(true);
    let recording = studio.progress.is_some();
    let status = match &studio.progress {
        Some(progress) => line(progress.clone(), Color::srgb_u8(255, 90, 82)),
        None => line(describe(&studio.status), theme.text),
    };
    let hint = match &studio.message {
        Some(message) => message.text.clone(),
        None if recording => "R: stop   C: start or stop a clip   S: screenshot".into(),
        None => "R: record   S: screenshot".into(),
    };
    col()
        .w_full()
        .h_full()
        .fill(theme.bg)
        .child(
            el().key("preview")
                .label("Live preview")
                .w_full()
                .grow(1.0)
                .pixels_fit(&studio.feed.picture, SurfaceFit::Fit),
        )
        .child(
            col()
                .w_full()
                .padding(10.0)
                .gap(4.0)
                .child(status)
                .child(line(hint, theme.text_secondary)),
        )
}

fn line(content: String, color: Color) -> El {
    text(content).font(type_::BODY).color(color)
}

fn describe(status: &Status) -> String {
    match status {
        Status::Starting => "Starting camera...".into(),
        Status::Live {
            device,
            width,
            height,
            code,
            fps,
        } => format!("{device}  |  {width}x{height} {code}  |  {fps:.0} fps"),
        Status::Failed(reason) => format!("Camera stopped: {reason}"),
    }
}

fn describe_progress(progress: &Progress, now: Instant) -> String {
    let clock = |since: Instant| {
        let seconds = now.saturating_duration_since(since).as_secs();
        let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
        match hours {
            0 => format!("{minutes:02}:{:02}", seconds % 60),
            _ => format!("{hours}:{minutes:02}:{:02}", seconds % 60),
        }
    };
    let mut line = format!("REC {}", clock(progress.started));
    if let Some(started) = progress.clip_started {
        line += &format!("  |  CLIP {} {}", progress.clips + 1, clock(started));
    } else if progress.clips > 0 {
        line += &format!("  |  clips marked: {}", progress.clips);
    }
    line
}

fn main() {
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Weekly Touchstone", (960.0, 600.0), Studio::new, view)
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn preview_takes_the_space_above_the_status_line() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut window = Runtime::new(Studio::new(), view, (960.0, 600.0), env);
        window.frame(0.0);
        let [_, _, width, height] = window.presented("preview").unwrap().0;
        assert_eq!(width, 960.0);
        assert!(height > 500.0 && height < 600.0, "got {height}");
    }

    #[test]
    fn progress_shows_the_recording_and_the_open_clip() {
        let started = Instant::now();
        let after = |seconds| started + std::time::Duration::from_secs(seconds);
        let mut progress = Progress {
            started,
            clips: 2,
            clip_started: None,
        };
        let line = describe_progress(&progress, after(65));
        assert_eq!(line, "REC 01:05  |  clips marked: 2");
        progress.clip_started = Some(after(60));
        let line = describe_progress(&progress, after(3665));
        assert_eq!(line, "REC 1:01:05  |  CLIP 3 1:00:05");
    }

    #[test]
    fn a_failure_says_why() {
        let status = Status::Failed("No video device found".into());
        assert_eq!(describe(&status), "Camera stopped: No video device found");
    }
}
