//! The Weekly Touchstone window. For now, just the live preview.

mod feed;

use feed::{Feed, Status};
use rune::tok::{self, type_};
use rune::{AppSpec, Cx, El, SurfaceFit, col, el, text};

struct Studio {
    feed: Feed,
    /// What the window last showed, so it only rebuilds when this changes.
    status: Status,
}

impl Studio {
    fn new() -> Self {
        Self {
            feed: Feed::new(),
            status: Status::Starting,
        }
    }
}

fn view(studio: &Studio, _: &mut Cx<Studio>) -> El {
    let theme = tok::theme(true);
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
            col().w_full().padding(10.0).child(
                text(describe(&studio.status))
                    .font(type_::BODY)
                    .color(theme.text),
            ),
        )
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
        setup: Some(|studio: &mut Studio, waker| studio.feed.start(waker)),
        poll: Some(|studio, _, _| {
            let status = studio.feed.status();
            let changed = status != studio.status;
            studio.status = status;
            changed
        }),
        ..AppSpec::new("Weekly Touchstone", (960.0, 580.0), Studio::new, view)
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
        let mut window = Runtime::new(Studio::new(), view, (960.0, 580.0), env);
        window.frame(0.0);
        let [_, _, width, height] = window.presented("preview").unwrap().0;
        assert_eq!(width, 960.0);
        assert!(height > 500.0 && height < 580.0, "got {height}");
    }

    #[test]
    fn a_failure_says_why() {
        let status = Status::Failed("No video device found".into());
        assert_eq!(describe(&status), "Camera stopped: No video device found");
    }
}
