//! A curtain in front of the game: a video that loops while viewers wait, and then fades
//! into what goes on behind it.

mod reel;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use image::RgbaImage;

use reel::Reel;

const FADE: Duration = Duration::from_millis(1200);
/// Do not leave people looking at the game for longer than this because a video is slow.
const PATIENCE: Duration = Duration::from_millis(1500);
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// What is there without a video.
const PLAIN: [u8; 4] = [38, 34, 48, 255];
const KINDS: [&str; 8] = ["mp4", "mkv", "webm", "mov", "m4v", "png", "jpg", "jpeg"];

/// Everything in the folder that can be on the curtain, by name. Makes the folder if it is
/// not there, so there is somewhere to put them.
pub fn videos(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(folder)?;
    let is_usable = |path: &PathBuf| {
        let kind = path.extension().map(|k| k.to_string_lossy().to_lowercase());
        path.is_file() && kind.is_some_and(|kind| KINDS.contains(&kind.as_str()))
    };
    let mut found: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(is_usable)
        .collect();
    found.sort_by_key(|path| path.to_string_lossy().to_lowercase());
    Ok(found)
}

/// Clones share it.
#[derive(Clone)]
pub struct Curtain(Arc<Mutex<State>>);

struct State {
    video: Option<PathBuf>,
    /// Whether it should be in front.
    down: bool,
    /// What has to be there behind it before it goes up.
    behind: Option<usize>,
    /// Going down, but the video has nothing to show yet.
    unrolling: Option<Instant>,
    /// How far down it was when it last changed direction, and when that was.
    from: f32,
    since: Instant,
    /// The size that is needed.
    size: (u32, u32),
    picture: Option<Arc<RgbaImage>>,
}

impl Default for Curtain {
    fn default() -> Self {
        let state = Arc::new(Mutex::new(State {
            video: None,
            down: false,
            behind: None,
            unrolling: None,
            from: 0.0,
            since: Instant::now(),
            size: (1920, 1080),
            picture: None,
        }));
        let theirs = Arc::downgrade(&state);
        thread::spawn(move || roll(&theirs));
        Self(state)
    }
}

impl State {
    /// How much of the curtain is seen, from 0 to 1.
    fn level(&mut self, now: Instant) -> f32 {
        if let Some(started) = self.unrolling {
            if self.picture.is_none() && now.duration_since(started) < PATIENCE {
                return self.from;
            }
            self.unrolling = None;
            self.since = now;
        }
        let far = now.saturating_duration_since(self.since).as_secs_f32() / FADE.as_secs_f32();
        let way = if self.down { far } else { -far };
        (self.from + way).clamp(0.0, 1.0)
    }

    fn turn(&mut self, down: bool) {
        if self.down != down {
            let now = Instant::now();
            self.from = self.level(now);
            (self.down, self.since) = (down, now);
        }
    }
}

/// Starts and ends gently.
fn ease(level: f32) -> f32 {
    level * level * (3.0 - 2.0 * level)
}

impl Curtain {
    pub fn set_video(&self, video: Option<PathBuf>) {
        self.0.lock().unwrap().video = video;
    }

    pub fn video(&self) -> Option<PathBuf> {
        self.0.lock().unwrap().video.clone()
    }

    /// Lowers it over whatever is on, or has it there `at_once`.
    pub fn lower(&self, at_once: bool) {
        let mut state = self.0.lock().unwrap();
        state.behind = None;
        if at_once {
            (state.down, state.from, state.unrolling) = (true, 1.0, None);
        } else if !state.down {
            state.turn(true);
            if state.from == 0.0 {
                state.unrolling = Some(Instant::now());
            }
        }
    }

    /// Raises it as soon as there is something to see behind it from the source at `place`.
    pub fn raise(&self, place: usize) {
        let mut state = self.0.lock().unwrap();
        if state.down {
            state.behind = Some(place);
        }
    }

    /// Something arrived from the source at `place`.
    pub fn arrived(&self, place: usize) {
        let mut state = self.0.lock().unwrap();
        if state.behind == Some(place) {
            state.behind = None;
            state.turn(false);
        }
    }

    /// Takes it away without a fade.
    pub fn remove(&self) {
        let mut state = self.0.lock().unwrap();
        (state.down, state.from) = (false, 0.0);
        (state.behind, state.unrolling) = (None, None);
    }

    /// Whether it is in front and stays there, or is on its way.
    pub fn is_down(&self) -> bool {
        self.0.lock().unwrap().down
    }

    /// How much of it is seen, from 0 to 1. Sound goes along with this.
    pub fn level(&self) -> f32 {
        ease(self.0.lock().unwrap().level(Instant::now()))
    }

    /// How it looks when it is all there is, or `None` if something else can be seen too.
    pub fn alone(&self, size: (u32, u32)) -> Option<RgbaImage> {
        let mut state = self.0.lock().unwrap();
        state.size = size;
        if state.level(Instant::now()) < 1.0 {
            return None;
        }
        let picture = state.picture.clone();
        drop(state);
        Some(
            match picture.filter(|picture| picture.dimensions() == size) {
                Some(picture) => (*picture).clone(),
                None => plain(size),
            },
        )
    }

    /// Lays it over the picture. Returns whether anything changed.
    pub fn draw(&self, under: &mut RgbaImage) -> bool {
        let size = under.dimensions();
        let mut state = self.0.lock().unwrap();
        state.size = size;
        let level = ease(state.level(Instant::now()));
        if level <= 0.0 {
            return false;
        }
        let picture = state.picture.clone();
        drop(state);
        let picture = picture.filter(|picture| picture.dimensions() == size);
        match picture {
            Some(picture) => mix(under, picture.as_raw(), level),
            None => mix(under, plain(size).as_raw(), level),
        }
        true
    }
}

fn plain((width, height): (u32, u32)) -> RgbaImage {
    let pixels = PLAIN.repeat((width * height) as usize);
    RgbaImage::from_raw(width, height, pixels).expect("it has this size")
}

/// Moves a picture towards another one. `far` runs from 0 to 1.
fn mix(picture: &mut RgbaImage, other: &[u8], far: f32) {
    let far = (far.clamp(0.0, 1.0) * 256.0) as u32;
    let pixels = &mut picture.as_flat_samples_mut().samples[..];
    if far == 256 {
        pixels.copy_from_slice(other);
        return;
    }
    let threads = thread::available_parallelism().map_or(1, |count| count.get().min(4));
    let share = pixels.len().div_ceil(threads).max(1);
    thread::scope(|scope| {
        for (mine, theirs) in pixels.chunks_mut(share).zip(other.chunks(share)) {
            scope.spawn(move || {
                for (mine, theirs) in mine.iter_mut().zip(theirs) {
                    let mixed = u32::from(*mine) * (256 - far) + u32::from(*theirs) * far;
                    *mine = (mixed >> 8) as u8;
                }
            });
        }
    });
}

/// Plays the video for as long as the curtain can be seen.
fn roll(state: &Weak<Mutex<State>>) {
    let mut reel: Option<Reel> = None;
    loop {
        let Some(shared) = state.upgrade() else {
            return;
        };
        let (video, size) = {
            let mut state = shared.lock().unwrap();
            let is_seen = state.down || state.level(Instant::now()) > 0.0;
            if !is_seen {
                state.picture = None;
            }
            (state.video.clone().filter(|_| is_seen), state.size)
        };
        let Some(video) = video else {
            reel = None;
            shared.lock().unwrap().picture = None;
            drop(shared);
            thread::sleep(LOOK_EVERY);
            continue;
        };
        if reel.as_ref().is_none_or(|reel| !reel.is_for(&video, size)) {
            reel = Some(Reel::open(&video, size));
        }
        if let Some(reel) = &mut reel {
            drop(shared);
            // Waits until it is time for the next picture.
            let picture = reel.next();
            let Some(shared) = state.upgrade() else {
                return;
            };
            if let Some(picture) = picture {
                shared.lock().unwrap().picture = Some(Arc::new(picture));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait(seconds: f32) {
        thread::sleep(Duration::from_secs_f32(seconds));
    }

    #[test]
    fn it_fades_down_and_waits_for_the_game_to_go_up() {
        let curtain = Curtain::default();
        let game = RgbaImage::from_pixel(64, 36, image::Rgba([200, 200, 200, 255]));
        assert!(!curtain.draw(&mut game.clone()) && !curtain.is_down());
        curtain.lower(false);
        // It has no video, so it does not keep people waiting for one forever.
        wait(PATIENCE.as_secs_f32() + 0.1);
        assert!(curtain.is_down());
        curtain.level();
        wait(FADE.as_secs_f32() / 2.0);
        let halfway = curtain.level();
        assert!((0.2..0.9).contains(&halfway), "{halfway}");
        let mut seen = game.clone();
        assert!(curtain.draw(&mut seen));
        let color = seen.get_pixel(5, 5).0[0];
        assert!((45..195).contains(&color), "{color}");
        wait(FADE.as_secs_f32());
        assert_eq!(curtain.level(), 1.0);
        assert_eq!(curtain.alone((64, 36)).unwrap().get_pixel(0, 0).0, PLAIN);

        curtain.raise(2);
        curtain.arrived(1);
        wait(0.3);
        assert_eq!((curtain.is_down(), curtain.level()), (true, 1.0));
        curtain.arrived(2);
        assert!(!curtain.is_down());
        wait(FADE.as_secs_f32() + 0.1);
        assert_eq!(curtain.level(), 0.0);
        assert!(curtain.alone((64, 36)).is_none());
    }

    #[test]
    fn it_can_be_there_at_once_and_gone_at_once() {
        let curtain = Curtain::default();
        curtain.lower(true);
        assert_eq!((curtain.is_down(), curtain.level()), (true, 1.0));
        curtain.remove();
        assert_eq!((curtain.is_down(), curtain.level()), (false, 0.0));
    }
}
