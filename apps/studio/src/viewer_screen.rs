//! Draws the clip viewer, and carries out what it decides.

use rune::tok;
use rune::{Chord, Color, El, KeyEvent, Pixels, SurfaceFit, col, el, row};
use std::path::PathBuf;
use touchstone_core::Keys;
use touchstone_library::Session;
use touchstone_play::{HEIGHT, Player, WIDTH};

use crate::line;
use crate::music_box::MusicBox;
use crate::news::News;
use crate::recorder::{Command, Recorder};
use crate::tag_box::{self, TagBox, Target};
use crate::viewer::{Edge, Effect, Item, Key, Shot, Viewer};

const KEYS: [(&str, Key); 21] = [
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
    ("t", Key::TagClip),
    ("shift+t", Key::TagRecording),
    ("w", Key::Article),
    ("shift+w", Key::ArticleFromHere),
    ("u", Key::Undo),
    ("o", Key::Original),
    ("enter", Key::Save),
    ("escape", Key::Close),
];

/// How finely the marker moves along the strip.
const STEPS: f32 = 400.0;

pub struct ViewerScreen {
    viewer: Viewer,
    player: Player,
    picture: Pixels,
    closed: bool,
    /// Nothing is loaded, so there is nothing to pause or resume.
    stopped: bool,
    tag_request: Option<(Target, Vec<String>)>,
    music_wanted: bool,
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
            tag_request: None,
            music_wanted: false,
            drawn: (0, false),
        };
        screen.show(screen.viewer.shot());
        Some(screen)
    }

    /// Makes way for the gallery.
    pub fn close(&mut self) {
        self.player.stop();
        self.closed = true;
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

    /// Set when new tags are wanted, along with the ones to start from.
    pub fn take_tag_request(&mut self) -> Option<(Target, Vec<String>)> {
        self.tag_request.take()
    }

    /// Whether the list of songs should open.
    pub fn take_music_request(&mut self) -> bool {
        std::mem::take(&mut self.music_wanted)
    }

    /// As it is cut now, saved or not.
    pub fn clip_ms(&self) -> i64 {
        let span = self.viewer.item().span;
        span.end_ms - span.start_ms
    }

    pub fn use_song(&mut self, song: PathBuf, volume: u8, recorder: &Recorder, news: &News) {
        let effect = self.viewer.use_song(song, volume);
        self.carry_out(effect, recorder, news);
    }

    pub fn set_tags(&mut self, target: &Target, tags: &[String]) {
        self.viewer.set_tags(target, tags);
    }

    /// Returns whether the key was used. Holding a key keeps moving the clip's end.
    pub fn on_key(&mut self, event: &KeyEvent, recorder: &Recorder, news: &News) -> bool {
        let pressed = KEYS
            .iter()
            .find(|(chord, _)| Chord::parse(chord).is_ok_and(|chord| chord.matches(event)));
        let Some((_, key)) = pressed else {
            return false;
        };
        self.press(*key, recorder, news);
        true
    }

    pub fn press(&mut self, key: Key, recorder: &Recorder, news: &News) {
        let effect = self.viewer.press(key);
        self.carry_out(effect, recorder, news);
    }

    fn carry_out(&mut self, effect: Effect, recorder: &Recorder, news: &News) {
        match effect {
            Effect::Nothing => {}
            Effect::Show(shot) => self.show(shot),
            Effect::Pause if self.stopped => {
                self.stopped = false;
                self.player.play(self.viewer.shot().then);
            }
            Effect::Pause => self.player.toggle_pause(),
            Effect::Refresh(mut what) => {
                // Carry on from the same place, so the change can be heard.
                let position = self.player.position_ms();
                if (what.start_ms..what.end_ms).contains(&position) {
                    what.from_ms = position;
                }
                match self.player.is_playing() {
                    true => self.player.play(what),
                    false => self.player.show(what, position),
                }
                self.stopped = false;
            }
            Effect::ChooseMusic => self.music_wanted = true,
            Effect::Save {
                recording,
                number,
                span,
                music,
                then,
            } => {
                recorder.send(Command::Edit {
                    recording,
                    number,
                    span,
                    music,
                });
                self.show(then);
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
            Effect::Article {
                recording,
                number,
                from_here,
            } => {
                let span = self.viewer.item().span;
                let here = self.player.position_ms();
                // The end of a clip is just after its last picture.
                let last = (span.end_ms - 100).max(span.start_ms);
                recorder.send(Command::Article {
                    recording,
                    number,
                    at_ms: from_here.then(|| here.clamp(span.start_ms, last)),
                });
            }
            Effect::Tag(target, tags) => self.tag_request = Some((target, tags)),
            Effect::Say(message) => news.say(message),
            Effect::Close => {
                self.player.stop();
                self.closed = true;
            }
        }
    }

    fn show(&mut self, shot: Shot) {
        self.stopped = false;
        self.player.show(shot.then, shot.picture_ms);
    }

    /// Where the video is in the strip, from 0 to 1.
    fn marker(&self) -> f32 {
        let view = self.viewer.item().view;
        share(self.player.position_ms(), view.start_ms, view.end_ms)
    }

    pub fn view(
        &self,
        message: Option<&str>,
        tag_box: Option<&TagBox>,
        music_box: Option<&MusicBox>,
        keys: &Keys,
    ) -> El {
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
        for (applies, note) in [(item.tossed, "TOSSED"), (item.is_changed(), "not saved")] {
            if applies {
                title += &format!("  |  {note}");
            }
        }

        let music = item.describe_music().map(|music| format!("Music: {music}"));
        let mut lower = col()
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .child(line(title, theme.text))
            .child(line(
                format!(
                    "{}    |    {}",
                    tag_box::describe(&item.tags),
                    music.as_deref().unwrap_or("no music")
                ),
                theme.text_secondary,
            ));
        if !item.is_single() {
            lower = lower.child(self.strip()).child(self.ends());
        }
        let moving = match (item.is_single(), self.viewer.edge) {
            (true, _) => "Taken on its own, so its start and end cannot move",
            (_, Edge::Start) => {
                "H: start earlier    L: start later    Shift+H, Shift+L: by one frame    \
                 Tab: move the end instead"
            }
            (_, Edge::End) => {
                "H: end earlier    L: end later    Shift+H, Shift+L: by one frame    \
                 Tab: move the start instead"
            }
        };
        let tag = match item.is_single() {
            true => "T: tags",
            false => "T: tags    Shift+T: tag whole recording",
        };
        let play = if self.player.is_playing() {
            "pause"
        } else {
            "play"
        };
        let toss = if item.tossed { "bring back" } else { "toss" };
        let rest = format!(
            "Space: {play}    J: next clip    K: previous    U: undo    O: original    \
             Enter: save    Esc: live view"
        );
        let upper = |key: &str| key.to_uppercase();
        let sound = match music.is_some() {
            true => format!(
                "{}: remove music    {} {}: volume",
                upper(&keys.music),
                upper(&keys.softer),
                upper(&keys.louder)
            ),
            false => format!("{}: add music", upper(&keys.music)),
        };
        let sorting = format!("{sound}    X: {toss}    {tag}    W: write an article");
        lower = match (tag_box, music_box) {
            (Some(tag_box), _) => lower.child(tag_box.view()),
            (None, Some(music_box)) => lower.child(music_box.view()),
            (None, None) => lower
                .child(line(moving.into(), theme.text))
                .child(line(rest, theme.text_secondary))
                .child(line(sorting, theme.text_secondary)),
        };
        // Always there, so the picture does not jump when a message comes and goes.
        lower = lower.child(line(message.unwrap_or(" ").into(), yellow()));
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
            let color = if chosen { yellow() } else { theme.text };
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

    /// Both ends in words, with the one being moved in yellow.
    fn ends(&self) -> El {
        let theme = tok::theme(true);
        let item = self.viewer.item();
        let end = |edge: Edge| {
            let chosen = self.viewer.edge == edge;
            let color = if chosen {
                yellow()
            } else {
                theme.text_secondary
            };
            line(describe_end(item, edge), color)
        };
        row()
            .w_full()
            .child(end(Edge::Start))
            .child(el().grow(1.0))
            .child(end(Edge::End))
    }
}

fn yellow() -> Color {
    Color::srgb_u8(255, 205, 60)
}

/// Such as `START 0:04.0  (1.5 s earlier)`.
fn describe_end(item: &Item, edge: Edge) -> String {
    let (name, at) = match edge {
        Edge::Start => ("START", item.span.start_ms),
        Edge::End => ("END", item.span.end_ms),
    };
    let moved = item.moved(edge);
    let by = moved.abs() as f64 / 1000.0;
    match moved {
        0 => format!("{name} {}", clock(at)),
        ..0 => format!("{name} {}  ({by:.2} s earlier)", clock(at)),
        _ => format!("{name} {}  ({by:.2} s later)", clock(at)),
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
