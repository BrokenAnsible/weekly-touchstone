//! The clip viewer: watch clips, and pull their ends out into the recording around them.
//!
//! This file only decides what should happen. The window carries it out.

use std::path::PathBuf;

use touchstone_library::{ClipMusic, Kind, Session, Span};
use touchstone_music::{step_volume, title};
use touchstone_play::Loop;

use crate::clip_sound;
use crate::tag_box::Target;

/// How much recording to show on each side of a clip.
const GRACE_MS: i64 = 10_000;
const STEP_MS: f64 = 500.0;
const SHORTEST_MS: i64 = 200;
const TOSSED: &str = "This clip is tossed. X brings it back";
/// When playing from the end being moved, start this far before it.
const RUN_UP_MS: i64 = 1500;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Edge {
    Start,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Key {
    Earlier,
    Later,
    EarlierFrame,
    LaterFrame,
    SwitchEdge,
    Pause,
    Next,
    Previous,
    Toss,
    TagClip,
    TagRecording,
    /// Take music away, or choose some.
    Music,
    Softer,
    Louder,
    /// Write an article about the clip.
    Article,
    /// The same, with the picture that is on show now.
    ArticleFromHere,
    Undo,
    Original,
    Save,
    Close,
}

/// A picture to stop on, and what to play from there.
#[derive(Debug, PartialEq)]
pub struct Shot {
    pub picture_ms: i64,
    pub then: Loop,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    Nothing,
    Show(Shot),
    Pause,
    /// The sound changed, and the picture did not.
    Refresh(Loop),
    /// Ask which song to use.
    ChooseMusic,
    Save {
        recording: String,
        number: usize,
        span: Option<Span>,
        music: Option<ClipMusic>,
        /// The clip to show next.
        then: Shot,
    },
    Toss {
        recording: String,
        number: usize,
        tossed: bool,
    },
    Article {
        recording: String,
        number: usize,
        from_here: bool,
    },
    /// Ask for new tags, starting from these.
    Tag(Target, Vec<String>),
    Say(&'static str),
    Close,
}

/// Everything about a clip that can be edited.
#[derive(Debug, Clone, PartialEq)]
struct Edit {
    span: Span,
    music: ClipMusic,
}

#[derive(Debug, Clone)]
pub struct Item {
    session: Session,
    pub number: usize,
    original: Span,
    saved: Edit,
    pub span: Span,
    music: ClipMusic,
    pub tossed: bool,
    pub tags: Vec<String>,
    /// The part of the recording on show.
    pub view: Span,
    undo: Vec<Edit>,
}

pub struct Viewer {
    items: Vec<Item>,
    index: usize,
    pub edge: Edge,
    warned: bool,
}

impl Viewer {
    /// Shows the newest recording's first clip. `None` if there are no clips at all.
    pub fn open(sessions: &[Session]) -> Option<Self> {
        let finished = sessions.iter().filter(|session| session.finished);
        let items: Vec<Item> = finished
            .flat_map(|session| {
                session
                    .clips
                    .iter()
                    .map(|clip| Item::new(session, clip.number))
            })
            .flatten()
            .collect();
        let newest = &items.last()?.session.id;
        let index = items.iter().position(|item| &item.session.id == newest)?;
        Some(Self {
            items,
            index,
            edge: Edge::Start,
            warned: false,
        })
    }

    pub fn item(&self) -> &Item {
        &self.items[self.index]
    }

    /// Which clip this is, counting from 1, and how many there are.
    pub fn place(&self) -> (usize, usize) {
        (self.index + 1, self.items.len())
    }

    pub fn press(&mut self, key: Key) -> Effect {
        let warned = std::mem::take(&mut self.warned);
        match key {
            Key::Earlier => self.nudge(-STEP_MS),
            Key::Later => self.nudge(STEP_MS),
            Key::EarlierFrame => self.nudge(-1000.0 / self.item().session.fps),
            Key::LaterFrame => self.nudge(1000.0 / self.item().session.fps),
            Key::SwitchEdge => {
                self.edge = match self.edge {
                    Edge::Start => Edge::End,
                    Edge::End => Edge::Start,
                };
                Effect::Show(self.shot())
            }
            Key::Pause => Effect::Pause,
            Key::Next => self.go(1),
            Key::Previous => self.go(-1),
            Key::Toss => {
                let item = &mut self.items[self.index];
                item.tossed = !item.tossed;
                Effect::Toss {
                    recording: item.session.id.clone(),
                    number: item.number,
                    tossed: item.tossed,
                }
            }
            Key::TagRecording if !self.item().is_single() => {
                let session = &self.item().session;
                Effect::Tag(
                    Target::Recording(session.id.clone()),
                    self.item().tags.clone(),
                )
            }
            Key::TagClip | Key::TagRecording => {
                let item = self.item();
                let target = Target::Clip {
                    recording: item.session.id.clone(),
                    number: item.number,
                };
                Effect::Tag(target, item.tags.clone())
            }
            Key::Article | Key::ArticleFromHere if self.item().tossed => Effect::Say(TOSSED),
            Key::Article | Key::ArticleFromHere if self.item().is_changed() => {
                Effect::Say("This clip is not saved. Press Enter first, and then come back")
            }
            Key::Article | Key::ArticleFromHere => Effect::Article {
                recording: self.item().session.id.clone(),
                number: self.item().number,
                from_here: key == Key::ArticleFromHere,
            },
            Key::Music if self.item().tossed => Effect::Say(TOSSED),
            Key::Music => match self.item().heard() {
                Some(_) => self.change_music(ClipMusic::None),
                None => Effect::ChooseMusic,
            },
            Key::Softer | Key::Louder => match self.item().heard() {
                Some((_, volume)) => {
                    let next = step_volume(volume, key == Key::Louder);
                    match next == volume {
                        true => Effect::Nothing,
                        false => self.change_music(self.item().music.at(next)),
                    }
                }
                None => Effect::Say("This clip has no music. B adds some"),
            },
            Key::Undo => match self.items[self.index].undo.pop() {
                Some(before) => {
                    let moved = before.span != self.item().span;
                    let item = &mut self.items[self.index];
                    item.music = before.music;
                    item.set(before.span);
                    self.show_change(moved)
                }
                None => Effect::Say("Nothing to undo. O goes back to the original clip"),
            },
            Key::Original if self.item().tossed => Effect::Say(TOSSED),
            Key::Original => {
                let item = self.item();
                let original = Edit {
                    span: item.original,
                    music: ClipMusic::Captured,
                };
                self.change(original)
            }
            Key::Save => self.save(),
            Key::Close if !warned && self.items.iter().any(Item::is_changed) => {
                self.warned = true;
                Effect::Say("Some changes are not saved. Press Esc again to drop them")
            }
            Key::Close => Effect::Close,
        }
    }

    /// Shows new tags right away, while they are being saved.
    pub fn set_tags(&mut self, target: &Target, tags: &[String]) {
        for item in &mut self.items {
            let chosen = match target {
                Target::Live => false,
                Target::Clip { recording, number } => {
                    &item.session.id == recording && item.number == *number
                }
                Target::Recording(recording) => &item.session.id == recording,
            };
            if chosen {
                item.tags = tags.to_vec();
            }
        }
    }

    /// The picture at the end being moved. Playing goes on from the start, or shows the
    /// run-up to the end.
    pub fn shot(&self) -> Shot {
        let item = self.item();
        let span = item.span;
        let frame = (1000.0 / item.session.fps).round() as i64;
        let (picture_ms, from_ms) = match self.edge {
            Edge::Start => (span.start_ms, span.start_ms),
            Edge::End => (
                (span.end_ms - frame).max(span.start_ms),
                (span.end_ms - RUN_UP_MS).max(span.start_ms),
            ),
        };
        Shot {
            picture_ms,
            then: item.play_from(from_ms),
        }
    }

    fn nudge(&mut self, by_ms: f64) -> Effect {
        let item = self.item();
        let by = by_ms.round() as i64;
        let mut span = item.span;
        match self.edge {
            Edge::Start => {
                span.start_ms = (span.start_ms + by).min(span.end_ms - SHORTEST_MS).max(0);
            }
            Edge::End => {
                span.end_ms = (span.end_ms + by)
                    .max(span.start_ms + SHORTEST_MS)
                    .min(item.session.duration_ms);
            }
        }
        if item.is_single() {
            return Effect::Say("This clip was taken on its own, so there is no more to show");
        }
        if item.tossed {
            return Effect::Say(TOSSED);
        }
        let music = item.music.clone();
        self.change(Edit { span, music })
    }

    /// Uses a song that was just chosen, at this volume.
    pub fn use_song(&mut self, song: PathBuf, volume: u8) -> Effect {
        self.change_music(ClipMusic::Song { song, volume })
    }

    fn change_music(&mut self, music: ClipMusic) -> Effect {
        if self.item().tossed {
            return Effect::Say(TOSSED);
        }
        let span = self.item().span;
        self.change(Edit { span, music })
    }

    fn change(&mut self, edit: Edit) -> Effect {
        let item = &mut self.items[self.index];
        let before = item.edit();
        if edit == before {
            return Effect::Nothing;
        }
        let moved = edit.span != before.span;
        item.undo.push(before);
        item.music = edit.music;
        item.set(edit.span);
        self.show_change(moved)
    }

    fn show_change(&self, moved: bool) -> Effect {
        match moved {
            true => Effect::Show(self.shot()),
            false => Effect::Refresh(self.item().play_from(self.item().span.start_ms)),
        }
    }

    fn go(&mut self, by: isize) -> Effect {
        let index = self.index.saturating_add_signed(by);
        if index == self.index || index >= self.items.len() {
            return Effect::Say(if by > 0 {
                "That was the last clip"
            } else {
                "This is the first clip"
            });
        }
        self.index = index;
        self.edge = Edge::Start;
        Effect::Show(self.shot())
    }

    fn save(&mut self) -> Effect {
        if !self.item().is_changed() {
            return self.go(1);
        }
        let item = &mut self.items[self.index];
        let now = item.edit();
        let before = std::mem::replace(&mut item.saved, now.clone());
        item.undo.clear();
        let (recording, number) = (item.session.id.clone(), item.number);
        if self.index + 1 < self.items.len() {
            self.index += 1;
            self.edge = Edge::Start;
        }
        Effect::Save {
            recording,
            number,
            span: (now.span != before.span).then_some(now.span),
            music: (now.music != before.music).then_some(now.music),
            then: self.shot(),
        }
    }
}

impl Item {
    fn new(session: &Session, number: usize) -> Option<Self> {
        let clip = session.clip(number)?;
        let mut item = Self {
            session: session.clone(),
            number,
            original: clip.original,
            saved: Edit {
                span: clip.span,
                music: clip.music.clone(),
            },
            span: clip.span,
            music: clip.music.clone(),
            tossed: clip.tossed,
            tags: clip.tags.clone(),
            view: clip.span,
            undo: Vec::new(),
        };
        item.show_grace();
        Some(item)
    }

    pub fn is_changed(&self) -> bool {
        self.edit() != self.saved
    }

    fn edit(&self) -> Edit {
        Edit {
            span: self.span,
            music: self.music.clone(),
        }
    }

    /// The song that can be heard in it, and its volume.
    fn heard(&self) -> Option<(PathBuf, u8)> {
        self.music.heard(&self.session.music, self.span)
    }

    /// Such as `theme   25%`.
    pub fn describe_music(&self) -> Option<String> {
        let (song, volume) = self.heard()?;
        Some(format!("{}   {volume}%", title(&song)))
    }

    /// How far each end has moved from where it was marked, in milliseconds.
    pub fn moved(&self, edge: Edge) -> i64 {
        match edge {
            Edge::Start => self.span.start_ms - self.original.start_ms,
            Edge::End => self.span.end_ms - self.original.end_ms,
        }
    }

    pub fn is_single(&self) -> bool {
        self.session.kind == Kind::Single
    }

    /// When it was recorded, such as `2026-12-28 15:10`.
    pub fn taken(&self) -> String {
        match self.session.id.split_once('_') {
            Some((date, time)) => {
                let time: Vec<&str> = time.split('-').take(2).collect();
                format!("{date} {}", time.join(":"))
            }
            None => self.session.id.clone(),
        }
    }

    fn set(&mut self, span: Span) {
        self.span = span;
        self.show_grace();
    }

    /// Shows more of the recording whenever an end reaches the edge of what is on show.
    fn show_grace(&mut self) {
        if self.is_single() {
            return;
        }
        if self.span.start_ms <= self.view.start_ms {
            self.view.start_ms = (self.span.start_ms - GRACE_MS).max(0);
        }
        if self.span.end_ms >= self.view.end_ms {
            self.view.end_ms = (self.span.end_ms + GRACE_MS).min(self.session.duration_ms);
        }
    }

    fn play_from(&self, from_ms: i64) -> Loop {
        let session = &self.session;
        // Tossing may just have moved the file.
        let video = match session.kind {
            Kind::Recording => session.video.clone(),
            Kind::Single => {
                let mut session = session.clone();
                for clip in &mut session.clips {
                    clip.tossed = self.tossed;
                }
                session.source(self.number)
            }
        };
        Loop {
            video,
            sound: clip_sound::plan(session.separate, &self.music),
            fps: self.session.fps,
            from_ms,
            start_ms: self.span.start_ms,
            end_ms: self.span.end_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use touchstone_log::EventLog;

    fn span(start_ms: i64, end_ms: i64) -> Span {
        Span { start_ms, end_ms }
    }

    /// An old single clip, then a minute long recording with clips at 5-8 and 30-40 seconds.
    fn viewer() -> Viewer {
        let log = EventLog::in_memory().unwrap();
        let mut single =
            Session::start(&log, "a", Kind::Single, Path::new("a.mkv"), 30.0, &[]).unwrap();
        single.stop(&log, 4000).unwrap();
        let video = Path::new("r/recording.mkv");
        let mut recording = Session::start(
            &log,
            "2026-12-28_15-10-02-417",
            Kind::Recording,
            video,
            25.0,
            &[],
        )
        .unwrap();
        for at in [5000, 8000, 30_000, 40_000] {
            recording.toggle_clip(&log, at, &[]).unwrap();
        }
        recording.stop(&log, 60_000).unwrap();
        Viewer::open(&Session::all(&log).unwrap()).unwrap()
    }

    #[test]
    fn opens_on_the_newest_recording_with_grace_around_the_clip() {
        let viewer = viewer();
        assert_eq!(viewer.place(), (2, 3));
        // There are only 5 seconds before this clip.
        assert_eq!(viewer.item().view, span(0, 18_000));
        assert_eq!(viewer.item().taken(), "2026-12-28 15:10");
        assert!(Viewer::open(&[]).is_none());
    }

    #[test]
    fn a_panic_clip_can_be_pulled_out() {
        let mut viewer = viewer();
        viewer.press(Key::Next);
        for _ in 0..20 {
            viewer.press(Key::Earlier);
        }
        assert_eq!(viewer.item().span, span(20_000, 40_000));
        // The start reached the edge, so ten more seconds appeared.
        assert_eq!(viewer.item().view, span(10_000, 50_000));

        viewer.press(Key::SwitchEdge);
        let effect = viewer.press(Key::LaterFrame);
        assert_eq!(viewer.item().span, span(20_000, 40_040));
        let Effect::Show(shot) = effect else {
            panic!("{effect:?}")
        };
        // It stops on the clip's last picture, and plays the run-up to it.
        assert_eq!((shot.picture_ms, shot.then.from_ms), (40_000, 38_540));
        assert_eq!(shot.then.start_ms, 20_000);
        assert_eq!(viewer.item().moved(Edge::Start), -10_000);
        assert_eq!(viewer.item().moved(Edge::End), 40);
    }

    #[test]
    fn ends_stay_inside_the_recording_and_apart() {
        let mut viewer = viewer();
        for _ in 0..50 {
            viewer.press(Key::Earlier);
        }
        assert_eq!(viewer.item().span.start_ms, 0);
        for _ in 0..50 {
            viewer.press(Key::Later);
        }
        assert_eq!(viewer.item().span, span(7800, 8000));
    }

    #[test]
    fn an_article_needs_a_saved_clip() {
        let mut viewer = viewer();
        viewer.press(Key::Next);
        let article = |from_here| Effect::Article {
            recording: "2026-12-28_15-10-02-417".into(),
            number: 2,
            from_here,
        };
        assert_eq!(viewer.press(Key::Article), article(false));
        assert_eq!(viewer.press(Key::ArticleFromHere), article(true));
        viewer.press(Key::Earlier);
        assert!(matches!(viewer.press(Key::Article), Effect::Say(_)));
        viewer.press(Key::Undo);
        viewer.press(Key::Toss);
        assert_eq!(viewer.press(Key::Article), Effect::Say(TOSSED));
    }

    #[test]
    fn tags_go_to_one_clip_or_to_the_whole_recording() {
        let mut viewer = viewer();
        let hades = vec![String::from("Hades")];
        let Effect::Tag(one, _) = viewer.press(Key::TagClip) else {
            panic!()
        };
        viewer.set_tags(&one, &hades);
        assert_eq!(viewer.item().tags, hades);
        viewer.press(Key::Next);
        assert!(viewer.item().tags.is_empty());

        let Effect::Tag(all, _) = viewer.press(Key::TagRecording) else {
            panic!()
        };
        viewer.set_tags(&all, &hades);
        assert_eq!(viewer.item().tags, hades);
        // The single clip belongs to no recording.
        viewer.press(Key::Previous);
        viewer.press(Key::Previous);
        assert!(viewer.item().is_single() && viewer.item().tags.is_empty());
    }

    #[test]
    fn undo_original_and_save() {
        let mut viewer = viewer();
        viewer.press(Key::Earlier);
        viewer.press(Key::Earlier);
        viewer.press(Key::Undo);
        assert_eq!(viewer.item().span, span(4500, 8000));
        let effect = viewer.press(Key::Save);
        assert!(
            matches!(effect, Effect::Save { number: 1, span: Some(s), music: None, .. } if s == span(4500, 8000))
        );
        // Saving moves on to the next clip.
        assert_eq!(viewer.place(), (3, 3));

        viewer.press(Key::Previous);
        assert!(!viewer.item().is_changed());
        viewer.press(Key::Original);
        assert_eq!(viewer.item().span, span(5000, 8000));
        assert!(viewer.item().is_changed());
    }

    #[test]
    fn music_is_removed_undone_and_chosen_again() {
        let mut viewer = viewer();
        // Nothing was playing during this clip.
        assert_eq!(viewer.item().describe_music(), None);
        assert_eq!(viewer.press(Key::Music), Effect::ChooseMusic);
        assert!(matches!(viewer.press(Key::Louder), Effect::Say(_)));
        let added = viewer.use_song("/m/boss.mp3".into(), 25);
        assert!(matches!(added, Effect::Refresh(_)));
        viewer.press(Key::Louder);
        assert_eq!(
            viewer.item().describe_music().as_deref(),
            Some("boss   50%")
        );

        // B takes it away. Pressing it again asks, and only undo brings it back.
        viewer.press(Key::Music);
        assert_eq!(viewer.item().describe_music(), None);
        assert_eq!(viewer.press(Key::Music), Effect::ChooseMusic);
        viewer.press(Key::Undo);
        assert_eq!(
            viewer.item().describe_music().as_deref(),
            Some("boss   50%")
        );

        let saved = viewer.press(Key::Save);
        assert!(matches!(
            saved,
            Effect::Save {
                span: None,
                music: Some(_),
                ..
            }
        ));
        viewer.press(Key::Previous);
        viewer.press(Key::Original);
        assert_eq!(viewer.item().describe_music(), None);
        assert!(viewer.item().is_changed());
    }

    #[test]
    fn a_single_clip_can_have_music_but_not_move() {
        let mut viewer = viewer();
        viewer.press(Key::Previous);
        assert!(viewer.item().is_single());
        assert_eq!(viewer.press(Key::Music), Effect::ChooseMusic);
        viewer.use_song("/m/boss.mp3".into(), 25);
        assert!(viewer.item().is_changed());
    }

    #[test]
    fn leaving_with_changes_needs_a_second_press() {
        let mut viewer = viewer();
        viewer.press(Key::Earlier);
        assert!(matches!(viewer.press(Key::Close), Effect::Say(_)));
        viewer.press(Key::Pause);
        assert!(matches!(viewer.press(Key::Close), Effect::Say(_)));
        assert_eq!(viewer.press(Key::Close), Effect::Close);
    }

    #[test]
    fn single_and_tossed_clips_cannot_be_moved() {
        let mut viewer = viewer();
        viewer.press(Key::Toss);
        assert!(matches!(viewer.press(Key::Earlier), Effect::Say(_)));
        viewer.press(Key::Previous);
        assert!(viewer.item().is_single());
        assert!(matches!(viewer.press(Key::Later), Effect::Say(_)));
        assert_eq!(viewer.item().span, span(0, 4000));
    }
}
