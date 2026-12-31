//! The Green Room's own music: which songs, in which order.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rune::tok;
use rune::{Chord, Color, El, KeyEvent, col, el, row};
use touchstone_music::title;

use crate::line;
use crate::music_box::visible;

/// Everything in a folder, by name unless it was put in another order. Clones share it, so
/// the player follows every change at once.
#[derive(Clone, Default)]
pub struct Playlist(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    folder: Option<PathBuf>,
    order: Vec<PathBuf>,
    /// In the folder, but not wanted now.
    skipped: Vec<PathBuf>,
    /// How many seconds of each video come before the songs.
    starts: HashMap<PathBuf, u32>,
}

/// Longer than any opening.
const LATEST_START: u32 = 600;

impl Playlist {
    pub fn set_folder(&self, folder: Option<PathBuf>) {
        self.0.lock().unwrap().folder = folder;
    }

    pub fn set(&self, order: Vec<PathBuf>, skipped: Vec<PathBuf>) {
        let mut state = self.0.lock().unwrap();
        (state.order, state.skipped) = (order, skipped);
    }

    pub fn start_after(&self, video: &Path) -> u32 {
        let state = self.0.lock().unwrap();
        state.starts.get(video).copied().unwrap_or(0)
    }

    pub fn set_start(&self, video: &Path, seconds: u32) {
        let mut state = self.0.lock().unwrap();
        state.starts.insert(video.into(), seconds.min(LATEST_START));
    }

    /// Everything in the folder, by name.
    pub fn all(&self) -> Vec<PathBuf> {
        let folder = self.0.lock().unwrap().folder.clone();
        let found = folder.map(|folder| touchstone_music::songs(&folder));
        found.and_then(Result::ok).unwrap_or_default()
    }

    /// What plays, in order. Songs that are new in the folder come last.
    pub fn songs(&self) -> Vec<PathBuf> {
        let all = self.all();
        let state = self.0.lock().unwrap();
        arrange(all, &state.order, &state.skipped)
    }
}

fn arrange(all: Vec<PathBuf>, order: &[PathBuf], skipped: &[PathBuf]) -> Vec<PathBuf> {
    let mut songs: Vec<_> = all.into_iter().filter(|s| !skipped.contains(s)).collect();
    // Keeps the ones without a place by name.
    songs.sort_by_key(|song| {
        let place = order.iter().position(|known| known == song);
        place.unwrap_or(usize::MAX)
    });
    songs
}

/// The list where it is put together. The songs that are in come first, in their order.
pub struct PlaylistBox {
    songs: Vec<PathBuf>,
    /// How many of them are in.
    count: usize,
    index: usize,
}

#[derive(Debug, PartialEq)]
pub enum Edited {
    Nothing,
    Changed,
    Done,
}

impl PlaylistBox {
    pub fn open(chosen: Vec<PathBuf>, all: Vec<PathBuf>) -> Self {
        let count = chosen.len();
        let others: Vec<_> = all.into_iter().filter(|s| !chosen.contains(s)).collect();
        Self {
            songs: chosen.into_iter().chain(others).collect(),
            count,
            index: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.songs.is_empty()
    }

    pub fn chosen(&self) -> &[PathBuf] {
        &self.songs[..self.count]
    }

    pub fn skipped(&self) -> &[PathBuf] {
        &self.songs[self.count..]
    }

    pub fn on_key(&mut self, event: &KeyEvent) -> Edited {
        const KEYS: [(&str, Key); 10] = [
            ("j", Key::Down),
            ("down", Key::Down),
            ("k", Key::Up),
            ("up", Key::Up),
            ("shift+j", Key::Later),
            ("shift+down", Key::Later),
            ("shift+k", Key::Earlier),
            ("shift+up", Key::Earlier),
            ("space", Key::Toggle),
            ("enter", Key::Done),
        ];
        let is = |chord: &str| Chord::parse(chord).is_ok_and(|chord| chord.matches(event));
        if is("escape") || is("e") {
            return Edited::Done;
        }
        match KEYS.iter().find(|(chord, _)| is(chord)) {
            Some((_, key)) => self.press(*key),
            None => Edited::Nothing,
        }
    }

    fn press(&mut self, key: Key) -> Edited {
        let index = self.index;
        match key {
            Key::Down => self.index = (index + 1).min(self.songs.len().saturating_sub(1)),
            Key::Up => self.index = index.saturating_sub(1),
            Key::Later if index + 1 < self.count => {
                self.songs.swap(index, index + 1);
                self.index += 1;
                return Edited::Changed;
            }
            Key::Earlier if index > 0 && index < self.count => {
                self.songs.swap(index, index - 1);
                self.index -= 1;
                return Edited::Changed;
            }
            Key::Later | Key::Earlier => {}
            Key::Toggle if index < self.count => {
                // Out of the list, to where the others are by name.
                let song = self.songs.remove(index);
                self.count -= 1;
                let name = |song: &Path| title(song).to_lowercase();
                let others = &self.songs[self.count..];
                let place = others.partition_point(|other| name(other) < name(&song));
                self.songs.insert(self.count + place, song);
                return Edited::Changed;
            }
            Key::Toggle if index < self.songs.len() => {
                let song = self.songs.remove(index);
                self.songs.insert(self.count, song);
                self.count += 1;
                // Stay among the others, so several can be added in a row.
                self.index = (index + 1).min(self.songs.len() - 1);
                return Edited::Changed;
            }
            Key::Toggle => {}
            Key::Done => return Edited::Done,
        }
        Edited::Nothing
    }

    pub fn view(&self) -> El {
        let theme = tok::theme(true);
        let yellow = Color::srgb_u8(255, 205, 60);
        let mut list = col().w_full().gap(2.0).child(line(
            format!(
                "Green Room playlist, {} songs.    J K: move    Space: skip or bring back    \
                 Shift+J K: change the order    Enter: done",
                self.count
            ),
            yellow,
        ));
        for index in visible(self.index, self.songs.len()) {
            let color = match index < self.count {
                true => theme.text,
                false => theme.text_secondary,
            };
            let place = match index < self.count {
                true => format!("{}.", index + 1),
                false => "skipped".into(),
            };
            let mut entry = row()
                .key(format!("playlist-{index}"))
                .w_full()
                .px(8.0)
                .py(2.0)
                .gap(10.0)
                .radius(5.0)
                .child(line(place, color))
                .child(line(title(&self.songs[index]), color))
                .child(el().grow(1.0));
            if index == self.index {
                entry = entry.fill(theme.control_off);
            }
            list = list.child(entry);
        }
        list
    }
}

#[derive(Debug, Clone, Copy)]
enum Key {
    Down,
    Up,
    Later,
    Earlier,
    Toggle,
    Done,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|name| format!("{name}.mp3").into())
            .collect()
    }

    #[test]
    fn songs_are_added_removed_and_moved() {
        let mut list = PlaylistBox::open(paths(&["c"]), paths(&["a", "b", "c", "d"]));
        assert_eq!(list.songs, paths(&["c", "a", "b", "d"]));
        // Two in a row.
        list.press(Key::Down);
        assert_eq!(list.press(Key::Toggle), Edited::Changed);
        list.press(Key::Toggle);
        assert_eq!(list.chosen(), paths(&["c", "a", "b"]));
        list.index = 2;
        assert_eq!(list.press(Key::Earlier), Edited::Changed);
        list.press(Key::Earlier);
        assert_eq!(list.press(Key::Earlier), Edited::Nothing);
        assert_eq!(
            (list.chosen(), list.index),
            (&paths(&["b", "c", "a"])[..], 0)
        );
        // Out again, back among the others in order.
        list.index = 1;
        list.press(Key::Toggle);
        assert_eq!(list.songs, paths(&["b", "a", "c", "d"]));
        assert_eq!(list.count, 2);
        list.index = 3;
        assert_eq!(list.press(Key::Later), Edited::Nothing);
        assert_eq!(list.press(Key::Done), Edited::Done);
    }

    #[test]
    fn new_songs_come_last_and_missing_ones_do_not_matter() {
        let songs = arrange(
            paths(&["a", "b", "c", "d", "e"]),
            &paths(&["d", "gone", "b"]),
            &paths(&["c"]),
        );
        assert_eq!(songs, paths(&["d", "b", "a", "e"]));
        assert_eq!(arrange(paths(&["b", "c"]), &[], &[]), paths(&["b", "c"]));
    }

    #[test]
    fn an_empty_list_does_not_mind_any_key() {
        let mut list = PlaylistBox::open(Vec::new(), Vec::new());
        for key in [Key::Down, Key::Up, Key::Later, Key::Earlier, Key::Toggle] {
            assert_eq!(list.press(key), Edited::Nothing);
        }
    }
}
