//! Commercials: every few minutes one of them comes over the video that loops, which waits
//! under it and then goes on.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::Duration;

use image::RgbaImage;
use touchstone_media::audio_tracks;

use crate::mix;
use crate::reel::{Pictures, TOO_LONG, length_of, start};

/// How many seconds it takes to fade to a commercial and back.
const BLEND: f64 = 1.0;
/// How many seconds before it is needed a commercial is opened.
const EARLY: usize = 3;

/// What someone who plays the sound has to know.
#[derive(Debug, Clone, PartialEq)]
pub enum Spot {
    /// It has sound, lasts this many seconds and starts in a moment.
    Coming(PathBuf, f64),
    /// It can be seen from now on.
    On(PathBuf),
}

pub type Tell = Arc<dyn Fn(Spot) + Send + Sync>;

/// Which commercials there are and how often one is shown.
#[derive(Clone)]
pub struct Plan {
    /// In the order they are shown.
    pub videos: Vec<PathBuf>,
    pub every: Duration,
    pub tell: Tell,
}

impl Default for Plan {
    fn default() -> Self {
        Self {
            videos: Vec::new(),
            every: Duration::from_secs(120),
            tell: Arc::new(|_| {}),
        }
    }
}

/// What is on now.
#[derive(Debug, Clone, PartialEq)]
pub struct Air {
    pub video: Option<PathBuf>,
    /// How much of its sound should be heard, from 0 to 1.
    pub sound: f32,
    /// The same for the songs. The two are never heard at once.
    pub songs: f32,
}

impl Default for Air {
    fn default() -> Self {
        Self {
            video: None,
            sound: 0.0,
            songs: 1.0,
        }
    }
}

/// Decides when one is due. Everything is counted in pictures.
#[derive(Default)]
pub struct Break {
    /// Since the last one, or since the beginning.
    waited: usize,
    last: Option<PathBuf>,
    last_had_sound: bool,
    opening: Option<Receiver<Option<Open>>>,
    open: Option<Open>,
    /// When it starts, in the pictures that are waited.
    starts: usize,
}

struct Open {
    video: PathBuf,
    pictures: Pictures,
    count: usize,
    blend: usize,
    shown: usize,
    has_sound: bool,
}

impl Break {
    /// Keeps its place when only the size of the picture has changed. One that was on
    /// starts again.
    pub fn moved(self) -> Self {
        Self {
            waited: self.waited,
            last: self.last,
            last_had_sound: self.last_had_sound,
            ..Self::default()
        }
    }

    /// Whether a commercial is in front now.
    fn is_on(&self) -> bool {
        self.open.is_some() && self.waited >= self.starts
    }

    /// The next picture. `under` gives the next one of the video that waits under it, and
    /// is told whether that is needed even if nothing has changed.
    pub fn over(
        &mut self,
        plan: &Plan,
        size: (u32, u32),
        fps: usize,
        mut under: impl FnMut(bool) -> Option<RgbaImage>,
    ) -> Option<RgbaImage> {
        if !self.is_on() {
            self.waited += 1;
            self.get_ready(plan, size, fps);
            // Right after a commercial, the last of it has to go.
            return under(self.waited == 1);
        }
        let open = self.open.as_mut()?;
        let picture = open.pictures.items.recv_timeout(TOO_LONG).ok();
        let picture = picture.and_then(|pixels| RgbaImage::from_raw(size.0, size.1, pixels));
        let Some(picture) = picture else {
            // Shorter than it said, or broken.
            self.finish();
            return under(true);
        };
        open.shown += 1;
        let level = open.level();
        let is_over = open.shown >= open.count;
        let mut shown = picture;
        if level < 1.0
            && let Some(mut below) = under(true)
        {
            mix(&mut below, shown.as_raw(), level);
            shown = below;
        }
        if is_over {
            self.finish();
        }
        Some(shown)
    }

    fn finish(&mut self) {
        if let Some(open) = self.open.take() {
            self.last = Some(open.video);
            self.last_had_sound = open.has_sound;
        }
        self.waited = 0;
    }

    fn get_ready(&mut self, plan: &Plan, size: (u32, u32), fps: usize) {
        let due = (plan.every.as_secs_f64() * fps as f64) as usize;
        if let Some(opening) = &self.opening {
            match opening.try_recv() {
                Ok(Some(open)) => {
                    // The songs need a second to fade out.
                    self.starts = due.max(self.waited + fps);
                    self.open = Some(open);
                }
                Err(TryRecvError::Empty) => return,
                // None of them could be opened. Look again after a while.
                Ok(None) | Err(TryRecvError::Disconnected) => self.waited = 0,
            }
            self.opening = None;
        } else if self.open.is_none() && self.waited + EARLY * fps >= due {
            let queue = after(&plan.videos, self.last.as_deref());
            if queue.is_empty() {
                return;
            }
            let (sender, receiver) = mpsc::channel();
            let tell = plan.tell.clone();
            // Looking into a file takes a moment, which must not be seen.
            thread::spawn(move || {
                let found = queue.iter().find_map(|video| Open::new(video, size, fps));
                if let Some(open) = &found
                    && open.has_sound
                {
                    let seconds = open.count as f64 / fps as f64;
                    tell(Spot::Coming(open.video.clone(), seconds));
                }
                let _ = sender.send(found);
            });
            self.opening = Some(receiver);
        }
    }

    pub fn air(&self, fps: usize) -> Air {
        let part = |pictures: usize| (pictures as f32 / fps as f32).min(1.0);
        // The songs come back after the last one...
        let back = match self.last_had_sound {
            true => part(self.waited),
            false => 1.0,
        };
        let Some(open) = &self.open else {
            return Air {
                songs: back,
                ..Air::default()
            };
        };
        if !self.is_on() || open.shown == 0 {
            // ...and go before the next.
            let gone = match open.has_sound {
                true => part(self.starts.saturating_sub(self.waited)),
                false => 1.0,
            };
            return Air {
                songs: back.min(gone),
                ..Air::default()
            };
        }
        let sound = match open.has_sound {
            // Its first word should be heard.
            true if open.shown <= open.blend => (open.level() * 4.0).min(1.0),
            true => open.level(),
            false => 0.0,
        };
        Air {
            video: Some(open.video.clone()),
            sound,
            songs: if open.has_sound { 0.0 } else { back },
        }
    }
}

impl Open {
    fn new(video: &Path, size: (u32, u32), fps: usize) -> Option<Self> {
        let (count, blend) = length_of(video, fps, BLEND)?;
        Some(Self {
            video: video.into(),
            pictures: start(video, size, fps, 0)?,
            count,
            blend,
            shown: 0,
            has_sound: audio_tracks(video).unwrap_or(0) > 0,
        })
    }

    /// How much of it is seen: a fade at both ends.
    fn level(&self) -> f32 {
        let left = (self.count + 1).saturating_sub(self.shown);
        self.shown.min(left) as f32 / (self.blend + 1) as f32
    }
}

/// All of them, starting with the one after `last`, and with the first one at the
/// beginning.
fn after(videos: &[PathBuf], last: Option<&Path>) -> Vec<PathBuf> {
    let place = last.and_then(|last| videos.iter().position(|video| video == last));
    let (before, after) = videos.split_at(place.map_or(0, |place| place + 1));
    after.iter().chain(before).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_take_turns_from_the_oldest_to_the_newest() {
        let videos: Vec<PathBuf> = ["old", "newer", "newest"].map(PathBuf::from).into();
        let first = |last: Option<&str>| after(&videos, last.map(Path::new))[0].clone();
        assert_eq!(first(None), PathBuf::from("old"));
        assert_eq!(first(Some("old")), PathBuf::from("newer"));
        assert_eq!(first(Some("newest")), PathBuf::from("old"));
        assert_eq!(first(Some("taken out")), PathBuf::from("old"));
        assert_eq!(after(&videos, Some(Path::new("old"))).len(), 3);
        assert!(after(&[], None).is_empty());
    }
}
