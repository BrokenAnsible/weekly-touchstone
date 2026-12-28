//! Draws the clip viewer, and carries out what it decides.

use rune::tok::{self, type_};
use rune::{Chord, Color, El, KeyEvent, Pixels, SurfaceFit, col, el, row, text};
use touchstone_library::Session;
use touchstone_play::{HEIGHT, Loop, Player, WIDTH};

use crate::line;
use crate::news::News;
use crate::recorder::{Command, Recorder};
use crate::viewer::{Edge, Effect, Key, Viewer};

const KEYS: [(&str, Key); 17] = [
    ("h", Key::Earlier),
    ("left", Key::Earlier),
    ("l", Key::Later),
    ("right", Key::Later),
    ("shift+h", Key::EarlierFrame),
    ("shift+l", Key::LaterFrame),
    ("tab", Key::SwitchEdge),
    ("space", Key::Pause),
    ("j", Key::Next),
    ("down", Key::Next),
    ("k", Key::Previous),
    ("up", Key::Previous),
    ("x", Key::Toss),
    ("u", Key::Undo),
    ("o", Key::Original),
    ("enter", Key::Save),
    ("escape", Key::Close),
];
const HINT: &str = "H L: move   Shift: one frame   Tab: start or end   Space: pause   \
                    J K: next, back   X: toss   U: undo   O: original   Enter: save   Esc: live";

/// How finely the marker moves along the strip.
const STEPS: f32 = 400.0;

pub struct ViewerScreen {
    viewer: Viewer,
    player: Player,
    picture: Pixels,
    closed: bool,
    /// Nothing is loaded, so there is nothing to pause or resume.
    stopped: bool,
    /// Where the marker was last drawn, in steps, and whether the video was playing.
    drawn: (i32, bool),
}

impl ViewerScreen {
    pub fn open(sessions: &[Session], news: &News) -> Option<Self> {
        let viewer = Viewer::open(sessions)?;
        let picture = Pixels::new();
        let (shown, news) = (picture.clone(), news.clone());
        let player = Player::new(
            move |pixels| shown.set(WIDTH, HEIGHT, pixels),
            move |error| news.say(format!("Cannot play this clip: {error}")),
        );
        let mut screen = Self {
            viewer,
            player,
            picture,
            closed: false,
            stopped: true,
            drawn: (0, false),
        };
        screen.play(screen.viewer.play());
        Some(screen)
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Returns whether to redraw.
    pub fn poll(&mut self) -> bool {
        let now = ((self.marker() * STEPS) as i32, self.player.is_playing());
        let changed = now != self.drawn;
        self.drawn = now;
        changed
    }

    /// Returns whether the key was used. Holding a key keeps moving the clip's end.
    pub fn on_key(&mut self, event: &KeyEvent, recorder: &Recorder, news: &News) -> bool {
        let pressed = KEYS
            .iter()
            .find(|(chord, _)| Chord::parse(chord).is_ok_and(|chord| chord.matches(event)));
        let Some((_, key)) = pressed else {
            return false;
        };
        match self.viewer.press(*key) {
            Effect::Nothing => {}
            Effect::Play(what) => self.play(what),
            Effect::Pause if self.stopped => self.play(self.viewer.play()),
            Effect::Pause => self.player.toggle_pause(),
            Effect::Trim {
                recording,
                number,
                span,
                then,
            } => {
                recorder.send(Command::Trim {
                    recording,
                    number,
                    span,
                });
                self.play(then);
            }
            Effect::Toss {
                recording,
                number,
                tossed,
            } => {
                // This file is about to move. A recording's stays where it is.
                if self.viewer.item().is_single() {
                    self.player.stop();
                    self.stopped = true;
                }
                recorder.send(Command::Toss {
                    recording,
                    number,
                    tossed,
                });
            }
            Effect::Say(message) => news.say(message),
            Effect::Close => {
                self.player.stop();
                self.closed = true;
            }
        }
        true
    }

    fn play(&mut self, what: Loop) {
        self.stopped = false;
        self.player.play(what);
    }

    /// Where the video is in the strip, from 0 to 1.
    fn marker(&self) -> f32 {
        let view = self.viewer.item().view;
        share(self.player.position_ms(), view.start_ms, view.end_ms)
    }

    pub fn view(&self, message: Option<&str>) -> El {
        let theme = tok::theme(true);
        let item = self.viewer.item();
        let (place, total) = self.viewer.place();

        let mut title = format!("Clip {place} of {total}  |  {}", item.taken());
        title += &match item.is_single() {
            true => "  |  taken on its own".into(),
            false => format!("  |  clip {}", item.number),
        };
        let length = (item.span.end_ms - item.span.start_ms) as f64 / 1000.0;
        title += &format!("  |  {length:.1} s");
        for (applies, note) in [
            (item.tossed, "TOSSED"),
            (item.is_changed(), "not saved"),
            (!self.player.is_playing(), "paused"),
        ] {
            if applies {
                title += &format!("  |  {note}");
            }
        }

        let mut lower = col()
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .child(line(title, theme.text));
        if !item.is_single() {
            lower = lower.child(self.strip()).child(self.times());
        }
        lower = lower.child(line(message.unwrap_or(HINT).into(), theme.text_secondary));
        col()
            .w_full()
            .h_full()
            .fill(theme.bg)
            .child(
                el().key("clip")
                    .label("Clip")
                    .w_full()
                    .h(0.0)
                    .grow(1.0)
                    .pixels_fit(&self.picture, SurfaceFit::Fit),
            )
            .child(lower)
    }

    /// Grace, clip, grace. The end being moved is yellow, and the marker runs above.
    fn strip(&self) -> El {
        let theme = tok::theme(true);
        let item = self.viewer.item();
        let (view, span) = (item.view, item.span);
        let green = Color::srgb_u8(90, 200, 120);
        let grace = theme.text_secondary.alpha(0.25);
        let part = |ms: i64, color: Color| el().h_full().grow((ms as f32).max(0.001)).fill(color);
        let handle = |edge: Edge| {
            let chosen = self.viewer.edge == edge;
            let color = if chosen {
                Color::srgb_u8(255, 205, 60)
            } else {
                theme.text
            };
            el().w(5.0).h_full().fill(color)
        };
        let marker = self.marker();
        col()
            .w_full()
            .gap(2.0)
            .child(
                row()
                    .w_full()
                    .h(6.0)
                    .child(el().grow(marker.max(0.001)))
                    .child(el().size(3.0, 6.0).fill(theme.text))
                    .child(el().grow((1.0 - marker).max(0.001))),
            )
            .child(
                row()
                    .key("strip")
                    .w_full()
                    .h(18.0)
                    .child(part(span.start_ms - view.start_ms, grace))
                    .child(handle(Edge::Start))
                    .child(part(span.end_ms - span.start_ms, green))
                    .child(handle(Edge::End))
                    .child(part(view.end_ms - span.end_ms, grace)),
            )
    }

    fn times(&self) -> El {
        let theme = tok::theme(true);
        let item = self.viewer.item();
        let small = |ms: i64| line(clock(ms), theme.text_secondary);
        let edge = match self.viewer.edge {
            Edge::Start => "moving the start",
            Edge::End => "moving the end",
        };
        let middle = format!(
            "{} - {}   {edge}",
            clock(item.span.start_ms),
            clock(item.span.end_ms)
        );
        row()
            .w_full()
            .child(small(item.view.start_ms))
            .child(el().grow(1.0))
            .child(text(middle).font(type_::BODY).color(theme.text))
            .child(el().grow(1.0))
            .child(small(item.view.end_ms))
    }
}

fn share(at: i64, start: i64, end: i64) -> f32 {
    match end - start {
        length if length > 0 => ((at - start) as f32 / length as f32).clamp(0.0, 1.0),
        _ => 0.0,
    }
}

/// Such as `1:02.5`.
fn clock(ms: i64) -> String {
    format!("{}:{:02}.{}", ms / 60_000, ms / 1000 % 60, ms / 100 % 10)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_valid() {
        for (chord, _) in KEYS {
            assert!(Chord::parse(chord).is_ok(), "{chord}");
        }
    }

    #[test]
    fn times_and_shares() {
        assert_eq!(clock(62_540), "1:02.5");
        assert_eq!(share(15, 10, 20), 0.5);
        assert_eq!(share(5, 10, 10), 0.0);
    }
}
