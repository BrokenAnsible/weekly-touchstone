//! The list where a song is chosen. Music is always the user's own choice, so nothing
//! starts without this.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

use rune::tok;
use rune::{Chord, Color, El, KeyEvent, col, el, row};
use touchstone_core::MusicMode;
use touchstone_media::song_length_ms;
use touchstone_music::{Deck, songs, title};

use crate::line;
use crate::news::News;

/// How many songs to show at once.
const ROWS: usize = 6;

type Lengths = Arc<Mutex<HashMap<PathBuf, i64>>>;

pub enum Choice {
    /// Still choosing, or the key means nothing here.
    Waiting,
    Song(PathBuf),
    Cancelled,
}

pub struct MusicBox {
    songs: Vec<PathBuf>,
    index: usize,
    name: &'static str,
    lengths: Lengths,
    /// Plays a song to hear what it is. Never recorded.
    preview: Deck,
    drawn: (usize, bool),
}

impl MusicBox {
    /// `None` if there are no songs in the folder.
    pub fn open(folder: &Path, volume: u8, news: &News) -> io::Result<Option<Self>> {
        let songs = songs(folder)?;
        if songs.is_empty() {
            return Ok(None);
        }
        let lengths = Lengths::default();
        let (found, list, wake) = (lengths.clone(), songs.clone(), news.clone());
        // Can take a while with many songs, so they are filled in as they come.
        thread::spawn(move || {
            for song in list {
                if let Ok(length) = song_length_ms(&song) {
                    found.lock().unwrap().insert(song, length);
                    wake.wake();
                }
            }
        });
        let news = news.clone();
        let preview = Deck::new(
            None,
            MusicMode::Repeat,
            volume,
            |_| {},
            move |happened, _| {
                if let touchstone_music::Happened::Failed(problem) = happened {
                    news.say(problem);
                }
                news.wake();
            },
        );
        Ok(Some(Self {
            songs,
            index: 0,
            name: "music",
            lengths,
            preview,
            drawn: (0, false),
        }))
    }

    /// What the list says it holds.
    pub fn called(mut self, name: &'static str) -> Self {
        self.name = name;
        self
    }

    /// Returns whether to redraw.
    pub fn poll(&mut self) -> bool {
        let playing = self.preview.playing().song.is_some();
        let now = (self.lengths.lock().unwrap().len(), playing);
        let changed = now != self.drawn;
        self.drawn = now;
        changed
    }

    pub fn on_key(&mut self, event: &KeyEvent) -> Choice {
        let is = |chords: &[&str]| {
            let mut chords = chords.iter().filter_map(|chord| Chord::parse(chord).ok());
            chords.any(|chord| chord.matches(event))
        };
        if is(&["j", "down"]) {
            self.go((self.index + 1).min(self.songs.len() - 1));
        } else if is(&["k", "up"]) {
            self.go(self.index.saturating_sub(1));
        } else if is(&["space"]) {
            match self.preview.playing().song {
                Some(_) => self.preview.stop(),
                None => self.preview.play(self.songs[self.index].clone()),
            }
        } else if is(&["enter"]) {
            self.preview.stop();
            return Choice::Song(self.songs[self.index].clone());
        } else if is(&["escape"]) {
            self.preview.stop();
            return Choice::Cancelled;
        }
        Choice::Waiting
    }

    fn go(&mut self, index: usize) {
        if index != self.index {
            self.index = index;
            // What is playing should always be what is chosen.
            self.preview.stop();
        }
    }

    pub fn view(&self) -> El {
        let theme = tok::theme(true);
        let yellow = Color::srgb_u8(255, 205, 60);
        let listen = match self.preview.playing().song {
            Some(_) => "stop listening",
            None => "listen",
        };
        let mut list = col().w_full().gap(2.0).child(line(
            format!(
                "Choose {}, {} of {}.    J K: move    Space: {listen}    Enter: use it    \
                 Esc: cancel",
                self.name,
                self.index + 1,
                self.songs.len()
            ),
            yellow,
        ));
        let lengths = self.lengths.lock().unwrap();
        for index in visible(self.index, self.songs.len()) {
            let song = &self.songs[index];
            let chosen = index == self.index;
            let color = if chosen {
                theme.text
            } else {
                theme.text_secondary
            };
            let length = lengths.get(song).map_or(String::new(), |ms| clock(*ms));
            let mut entry = row()
                .key(format!("song-{index}"))
                .w_full()
                .px(8.0)
                .py(2.0)
                .radius(5.0)
                .child(line(title(song), color))
                .child(el().grow(1.0))
                .child(line(length, color));
            if chosen {
                entry = entry.fill(theme.control_off);
            }
            list = list.child(entry);
        }
        list
    }
}

/// The rows on show, keeping the chosen one among them.
pub fn visible(index: usize, count: usize) -> std::ops::Range<usize> {
    let first = index
        .saturating_sub(ROWS / 2)
        .min(count.saturating_sub(ROWS));
    first..(first + ROWS).min(count)
}

fn clock(ms: i64) -> String {
    let seconds = (ms + 500) / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chosen_song_is_always_visible() {
        assert_eq!(visible(0, 3), 0..3);
        assert_eq!(visible(0, 20), 0..6);
        assert_eq!(visible(10, 20), 7..13);
        assert_eq!(visible(19, 20), 14..20);
        assert_eq!(clock(191_600), "3:12");
    }
}
