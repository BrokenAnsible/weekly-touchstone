//! The list where commercials are added to the Green Room.

use std::path::PathBuf;

use rune::tok;
use rune::{Chord, Color, El, KeyEvent, col, el, row};

use crate::line;
use crate::music_box::visible;

/// Between two commercials, in seconds.
const STEP: u64 = 30;
const LONGEST: u64 = 30 * 60;

/// The ones that are shown come first, oldest first, then what else is in the folder.
pub struct CommercialBox {
    videos: Vec<PathBuf>,
    /// How many of them are shown.
    count: usize,
    index: usize,
    every: u64,
}

#[derive(Debug, PartialEq)]
pub enum Change {
    Nothing,
    Added(PathBuf),
    Removed(PathBuf),
    Every(u64),
    Done,
}

impl CommercialBox {
    pub fn open(added: Vec<PathBuf>, folder: Vec<PathBuf>, every: u64) -> Self {
        let count = added.len();
        let others: Vec<_> = folder.into_iter().filter(|v| !added.contains(v)).collect();
        Self {
            // Someone who opens this most likely wants to add the first of the others.
            index: if others.is_empty() { 0 } else { count },
            videos: added.into_iter().chain(others).collect(),
            count,
            every,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.videos.is_empty()
    }

    pub fn added(&self) -> &[PathBuf] {
        &self.videos[..self.count]
    }

    /// `own` is the key that opens this list, which closes it too.
    pub fn on_key(&mut self, event: &KeyEvent, own: &Chord) -> Change {
        let is = |chord: &str| Chord::parse(chord).is_ok_and(|chord| chord.matches(event));
        let last = self.videos.len().saturating_sub(1);
        if is("escape") || is("enter") || own.matches(event) {
            return Change::Done;
        } else if is("j") || is("down") {
            self.index = (self.index + 1).min(last);
        } else if is("k") || is("up") {
            self.index = self.index.saturating_sub(1);
        } else if is("space") {
            return self.toggle();
        } else if is(".") {
            return self.wait(self.every + STEP);
        } else if is(",") {
            return self.wait(self.every.saturating_sub(STEP));
        }
        Change::Nothing
    }

    fn wait(&mut self, seconds: u64) -> Change {
        let seconds = seconds.clamp(STEP, LONGEST);
        if seconds == self.every {
            return Change::Nothing;
        }
        self.every = seconds;
        Change::Every(seconds)
    }

    fn toggle(&mut self) -> Change {
        if self.index >= self.videos.len() {
            return Change::Nothing;
        }
        let video = self.videos.remove(self.index);
        if self.index < self.count {
            self.count -= 1;
            self.videos.push(video.clone());
            return Change::Removed(video);
        }
        // The newest one is the last to be shown.
        self.videos.insert(self.count, video.clone());
        self.count += 1;
        self.index = (self.index + 1).min(self.videos.len() - 1);
        Change::Added(video)
    }

    pub fn view(&self) -> El {
        let theme = tok::theme(true);
        let yellow = Color::srgb_u8(255, 205, 60);
        let mut list = col().w_full().gap(2.0).child(line(
            format!(
                "Commercials, one every {}.    J K: move    Space: add or take out    \
                 , .: time between them    Enter: done",
                minutes(self.every)
            ),
            yellow,
        ));
        for index in visible(self.index, self.videos.len()) {
            let is_shown = index < self.count;
            let color = if is_shown {
                theme.text
            } else {
                theme.text_secondary
            };
            let video = &self.videos[index];
            let place = match is_shown {
                true if !video.is_file() => format!("{}. missing", index + 1),
                true => format!("{}.", index + 1),
                false => "not added".into(),
            };
            let mut entry = row()
                .key(format!("commercial-{index}"))
                .w_full()
                .px(8.0)
                .py(2.0)
                .gap(10.0)
                .radius(5.0)
                .child(line(place, color))
                .child(line(touchstone_overlay::name(video), color))
                .child(el().grow(1.0));
            if index == self.index {
                entry = entry.fill(theme.control_off);
            }
            list = list.child(entry);
        }
        list
    }
}

/// Such as "2 min" or "1 min 30 s".
pub fn minutes(seconds: u64) -> String {
    match (seconds / 60, seconds % 60) {
        (0, seconds) => format!("{seconds} s"),
        (minutes, 0) => format!("{minutes} min"),
        (minutes, seconds) => format!("{minutes} min {seconds} s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_one_comes_last() {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let mut list = CommercialBox::open(paths(&["old"]), paths(&["a", "b", "old"]), 120);
        assert_eq!(list.toggle(), Change::Added("a".into()));
        assert_eq!(list.toggle(), Change::Added("b".into()));
        assert_eq!(list.added(), paths(&["old", "a", "b"]));
        list.index = 0;
        assert_eq!(list.toggle(), Change::Removed("old".into()));
        assert_eq!(list.added(), paths(&["a", "b"]));
        assert_eq!(list.wait(0), Change::Every(30));
        assert_eq!(list.wait(0), Change::Nothing);
        assert_eq!(
            (minutes(30), minutes(150)),
            ("30 s".into(), "2 min 30 s".into())
        );
    }
}
