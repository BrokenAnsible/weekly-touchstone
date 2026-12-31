//! Choosing an overlay and moving it to where it should be. Viewers see every step,
//! because the overlay is part of the picture.

use std::path::{Path, PathBuf};

use rune::tok;
use rune::{Chord, Color, El, KeyEvent, col, el, row};
use touchstone_core::Keys;
use touchstone_overlay::{Change, Overlay, Placement, Showing, name};

use crate::line;
use crate::music_box::visible;

/// In percent of the picture's height.
const STEP: f32 = 2.0;
const FINE_STEP: f32 = 0.2;
const SIZE_STEP: f32 = 5.0;
const FINE_SIZE_STEP: f32 = 1.0;

const CHANGES: [(&str, Change); 18] = [
    ("h", Change::Move(-STEP, 0.0)),
    ("left", Change::Move(-STEP, 0.0)),
    ("l", Change::Move(STEP, 0.0)),
    ("right", Change::Move(STEP, 0.0)),
    ("k", Change::Move(0.0, -STEP)),
    ("up", Change::Move(0.0, -STEP)),
    ("j", Change::Move(0.0, STEP)),
    ("down", Change::Move(0.0, STEP)),
    ("shift+h", Change::Move(-FINE_STEP, 0.0)),
    ("shift+l", Change::Move(FINE_STEP, 0.0)),
    ("shift+k", Change::Move(0.0, -FINE_STEP)),
    ("shift+j", Change::Move(0.0, FINE_STEP)),
    ("-", Change::Size(-SIZE_STEP)),
    ("=", Change::Size(SIZE_STEP)),
    ("shift+-", Change::Size(-FINE_SIZE_STEP)),
    ("shift+=", Change::Size(FINE_SIZE_STEP)),
    ("tab", Change::NextAnchor),
    ("f", Change::Flip),
];

fn is(event: &KeyEvent, chord: &str) -> bool {
    Chord::parse(chord).is_ok_and(|chord| chord.matches(event))
}

/// An overlay being moved around.
pub struct Placing {
    /// Where it was before, or `None` if it was not there at all.
    before: Option<Placement>,
}

pub enum Placed {
    /// Still moving.
    Moving,
    Kept(Showing),
    /// Back where it was.
    Cancelled,
    /// Gone again, since it had no place before.
    Removed,
    /// Not a key for placing, so it does what it always does.
    Unused,
}

impl Placing {
    pub fn start(before: Option<Placement>) -> Self {
        Self { before }
    }

    pub fn on_key(&self, event: &KeyEvent, repeated: bool, overlay: &Overlay) -> Placed {
        if let Some((_, change)) = CHANGES.iter().find(|(chord, _)| is(event, chord)) {
            // Holding a key should not spin through the spots.
            if !repeated || matches!(change, Change::Move(..) | Change::Size(_)) {
                overlay.change(*change);
            }
            return Placed::Moving;
        }
        if is(event, "enter") {
            return overlay.keep().map_or(Placed::Removed, Placed::Kept);
        }
        if is(event, "escape") {
            return match self.before {
                Some(before) => {
                    overlay.place(before);
                    Placed::Cancelled
                }
                None => {
                    overlay.hide();
                    Placed::Removed
                }
            };
        }
        Placed::Unused
    }

    pub fn view(&self) -> El {
        let hint = "H J K L: move    - =: size    Shift: small steps    Tab: next spot    \
                    F: flip    Enter: keep    Esc: cancel";
        line(hint.into(), yellow())
    }
}

/// The list where an overlay or a character is chosen.
pub struct PictureBox {
    pictures: Vec<PathBuf>,
    index: usize,
    title: &'static str,
}

pub enum Picked {
    Waiting,
    Picture(PathBuf),
    Cancelled,
}

impl PictureBox {
    pub fn open(pictures: Vec<PathBuf>) -> Self {
        Self {
            pictures,
            index: 0,
            title: "Choose who or what goes on",
        }
    }

    pub fn called(mut self, title: &'static str) -> Self {
        self.title = title;
        self
    }

    pub fn on_key(&mut self, event: &KeyEvent) -> Picked {
        if is(event, "j") || is(event, "down") {
            self.index = (self.index + 1).min(self.pictures.len() - 1);
        } else if is(event, "k") || is(event, "up") {
            self.index = self.index.saturating_sub(1);
        } else if is(event, "enter") {
            return Picked::Picture(self.pictures[self.index].clone());
        } else if is(event, "escape") {
            return Picked::Cancelled;
        }
        Picked::Waiting
    }

    pub fn view(&self) -> El {
        let theme = tok::theme(true);
        let title = format!(
            "{}, {} of {}.    J K: move    Enter: use it    Esc: cancel",
            self.title,
            self.index + 1,
            self.pictures.len()
        );
        let mut list = col().w_full().gap(2.0).child(line(title, yellow()));
        for index in visible(self.index, self.pictures.len()) {
            let chosen = index == self.index;
            let color = match chosen {
                true => theme.text,
                false => theme.text_secondary,
            };
            let mut entry = row()
                .key(format!("picture-{index}"))
                .w_full()
                .px(8.0)
                .py(2.0)
                .radius(5.0)
                .child(line(label(&self.pictures[index]), color))
                .child(el().grow(1.0));
            if chosen {
                entry = entry.fill(theme.control_off);
            }
            list = list.child(entry);
        }
        list
    }
}

/// A character is a folder.
fn label(path: &Path) -> String {
    match path.is_dir() {
        true => format!("{}  (character)", name(path)),
        false => name(path),
    }
}

/// Such as `Overlay: me.png, bottom right, 45%`, with the keys that change it.
pub fn describe(showing: Option<&Showing>, keys: &Keys) -> String {
    let (overlay, place) = (
        keys.overlay.to_uppercase(),
        keys.overlay_place.to_uppercase(),
    );
    match showing {
        None => format!("Overlay off      {overlay}: choose"),
        Some(Showing {
            name,
            placement,
            is_moving,
        }) => {
            let what = if *is_moving { "Character" } else { "Overlay" };
            let flipped = if placement.flipped { ", flipped" } else { "" };
            format!(
                "{what}: {name}, {}, {:.0}%{flipped}      {overlay}: take off   {place}: move",
                placement.anchor.name(),
                placement.size
            )
        }
    }
}

fn yellow() -> Color {
    Color::srgb_u8(255, 205, 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_key_is_valid() {
        for (chord, _) in CHANGES {
            assert!(Chord::parse(chord).is_ok(), "{chord}");
        }
    }

    #[test]
    fn the_line_says_what_is_on() {
        let keys = Keys::default();
        assert_eq!(describe(None, &keys), "Overlay off      P: choose");
        let showing = Showing {
            name: "me.png".into(),
            placement: Placement::first(false),
            is_moving: false,
        };
        assert_eq!(
            describe(Some(&showing), &keys),
            "Overlay: me.png, bottom right, 45%      P: take off   SHIFT+P: move"
        );
    }
}
