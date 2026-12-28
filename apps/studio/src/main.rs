//! The Weekly Touchstone window: a live preview, and S to take a screenshot.

mod feed;
mod screenshot;

use feed::{Feed, Status};
use rune::tok::{self, type_};
use rune::{AppSpec, Chord, Cx, El, KeyEvent, SurfaceFit, Tx, Waker, col, el, text};
use screenshot::Screenshots;

/// Fixed until the config file can change it.
const SCREENSHOT_KEY: &str = "s";
const MESSAGE_SECONDS: f64 = 5.0;

struct Studio {
    feed: Feed,
    screenshots: Screenshots,
    /// What the window last showed, so it only rebuilds when this changes.
    status: Status,
    message: Option<Message>,
}

struct Message {
    text: String,
    shown_at: f64,
}

impl Studio {
    fn new() -> Self {
        Self {
            feed: Feed::new(),
            screenshots: Screenshots::new(),
            status: Status::Starting,
            message: None,
        }
    }
}

fn setup(studio: &mut Studio, waker: Waker) {
    studio.screenshots.set_waker(waker.clone());
    studio.feed.start(waker);
}

/// Picks up news from the background threads. Returns whether to redraw.
fn poll(studio: &mut Studio, now: f64, _: &mut Tx) -> bool {
    let mut changed = false;

    let status = studio.feed.status();
    if status != studio.status {
        studio.status = status;
        changed = true;
    }

    if let Some(text) = studio.screenshots.newest_message() {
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
    let is_screenshot = Chord::parse(SCREENSHOT_KEY).is_ok_and(|chord| chord.matches(event));
    // Holding the key down takes one screenshot, not dozens.
    if is_screenshot && !tx.key_repeat() {
        studio.screenshots.take(&studio.feed);
    }
    is_screenshot
}

fn view(studio: &Studio, _: &mut Cx<Studio>) -> El {
    let theme = tok::theme(true);
    let hint = match &studio.message {
        Some(message) => message.text.clone(),
        None => "S: screenshot".into(),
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
                .child(line(describe(&studio.status), theme.text))
                .child(line(hint, theme.text_secondary)),
        )
}

fn line(content: String, color: rune::Color) -> El {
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
    fn a_failure_says_why() {
        let status = Status::Failed("No video device found".into());
        assert_eq!(describe(&status), "Camera stopped: No video device found");
    }
}
