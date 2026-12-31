//! A curtain in front of the game: a video that loops while viewers wait, and then fades
//! into what goes on behind it.

mod commercial;
mod reel;

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use image::RgbaImage;

pub use commercial::Spot;
use commercial::{Air, Plan};
use reel::Reel;

const FADE: Duration = Duration::from_millis(1200);
/// Do not leave people looking at the game for longer than this because a video is slow.
const PATIENCE: Duration = Duration::from_millis(1500);
/// The same for sound that waits for the picture.
const SOUND_PATIENCE: Duration = Duration::from_secs(3);
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// What is there without a video.
const PLAIN: [u8; 4] = [38, 34, 48, 255];
const KINDS: [&str; 8] = ["mp4", "mkv", "webm", "mov", "m4v", "png", "jpg", "jpeg"];

/// What an intro's name ends with, before the kind of file.
const INTRO: &str = "-intro";

/// The part that plays once before a video starts to loop: `show-intro.mp4` for `show.mp4`.
pub fn intro_of(video: &Path) -> Option<PathBuf> {
    let name = video.file_stem()?.to_string_lossy();
    let found = fs::read_dir(video.parent()?).ok()?.flatten();
    let mut found = found.map(|entry| entry.path());
    let wanted = format!("{name}{INTRO}").to_lowercase();
    found.find(|path| {
        is_video(path)
            && path
                .file_stem()
                .is_some_and(|s| s.to_string_lossy().to_lowercase() == wanted)
    })
}

/// How long an intro plays before it starts to fade into the loop.
pub fn intro_seconds(intro: &Path, video: &Path) -> f64 {
    let fps = reel::fps_of(video);
    let (count, blended) = reel::length_of(intro, fps, reel::INTRO_BLEND).unwrap_or_default();
    (count - blended) as f64 / fps as f64
}

fn is_video(path: &Path) -> bool {
    let kind = path.extension().map(|k| k.to_string_lossy().to_lowercase());
    path.is_file() && kind.is_some_and(|kind| KINDS.contains(&kind.as_str()))
}

/// Everything in the folder that can be on the curtain, by name. Makes the folder if it is
/// not there, so there is somewhere to put them.
pub fn videos(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(folder)?;
    let mut found: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_video(path))
        .collect();
    // An intro belongs to its video and is not one to choose.
    let intros: Vec<_> = found.iter().filter_map(|path| intro_of(path)).collect();
    found.retain(|path| !intros.contains(path));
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
    /// Plays once before the video, if there is one.
    intro: Option<PathBuf>,
    /// Counts how often it was started from the top.
    take: u32,
    /// Until the newest take can be seen: when it was asked for.
    asked: Option<Instant>,
    /// Stay on the first picture until told to go on.
    held: bool,
    /// Which take the picture is from.
    seen: u32,
    picture: Option<Arc<RgbaImage>>,
    plan: Plan,
    air: Air,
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
            intro: None,
            take: 0,
            asked: None,
            held: false,
            seen: 0,
            picture: None,
            plan: Plan::default(),
            air: Air::default(),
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

    /// What comes over the video every now and then, in this order. The first one is first
    /// again whenever the video starts from the top.
    pub fn set_commercials(&self, videos: Vec<PathBuf>) {
        self.0.lock().unwrap().plan.videos = videos;
    }

    pub fn commercials(&self) -> Vec<PathBuf> {
        self.0.lock().unwrap().plan.videos.clone()
    }

    /// How long the video goes on between two of them.
    pub fn set_commercials_every(&self, every: Duration) {
        self.0.lock().unwrap().plan.every = every;
    }

    pub fn commercials_every(&self) -> Duration {
        self.0.lock().unwrap().plan.every
    }

    /// `tell` hears about each one, from another thread.
    pub fn on_commercial(&self, tell: impl Fn(Spot) + Send + Sync + 'static) {
        self.0.lock().unwrap().plan.tell = Arc::new(tell);
    }

    /// The commercial that can be seen now.
    pub fn on_air(&self) -> Option<PathBuf> {
        self.0.lock().unwrap().air.video.clone()
    }

    /// How much of a commercial's own sound should be heard, from 0 to 1.
    pub fn commercial_level(&self) -> f32 {
        let sound = self.0.lock().unwrap().air.sound;
        sound * self.level()
    }

    /// The same for the songs, which make way for it.
    pub fn songs_level(&self) -> f32 {
        let songs = self.0.lock().unwrap().air.songs;
        songs * self.level()
    }

    /// Starts the video from the top, after an intro if it should have one.
    pub fn begin(&self, intro: Option<PathBuf>) {
        let mut state = self.0.lock().unwrap();
        state.intro = intro;
        state.take += 1;
        state.asked = state.video.is_some().then(Instant::now);
        state.held = false;
    }

    /// Stays on the first picture until `go_on`, for something that has to be ready first.
    pub fn hold(&self) {
        self.0.lock().unwrap().held = true;
    }

    pub fn go_on(&self) {
        let mut state = self.0.lock().unwrap();
        if std::mem::take(&mut state.held) {
            state.asked = None;
        }
    }

    /// Whether the first picture is there, held or not.
    pub fn is_ready(&self) -> bool {
        let state = self.0.lock().unwrap();
        state.seen == state.take || state.video.is_none()
    }

    /// Whether the video that was started last can be seen. One that cannot be read does
    /// not hold everything up.
    pub fn has_begun(&self) -> bool {
        let state = self.0.lock().unwrap();
        let waited = |asked: Instant| asked.elapsed() > SOUND_PATIENCE;
        !state.held && state.asked.is_none_or(waited)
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
        let (video, size, intro, take, plan) = {
            let mut state = shared.lock().unwrap();
            let is_seen = state.down || state.level(Instant::now()) > 0.0;
            if !is_seen {
                state.picture = None;
                state.air = Air::default();
            }
            let video = state.video.clone().filter(|_| is_seen);
            (
                video,
                state.size,
                state.intro.clone(),
                state.take,
                state.plan.clone(),
            )
        };
        let Some(video) = video else {
            reel = None;
            shared.lock().unwrap().picture = None;
            drop(shared);
            thread::sleep(LOOK_EVERY);
            continue;
        };
        let same = |reel: &Reel| reel.is_for(&video, size) && reel.take == take;
        if !reel.as_ref().is_some_and(same) {
            // Only its size may have changed. Then it goes on from where it was.
            let going = reel.take().filter(|reel| reel.take == take);
            let skip = going.as_ref().map_or(0, |reel| reel.shown_of_intro());
            let intro = intro.filter(|_| skip != usize::MAX);
            let mut opened = Reel::open(&video, intro.as_deref(), size, skip, take);
            if let Some(going) = going {
                opened.take_over(going);
            }
            reel = Some(opened);
        }
        let is_held = {
            let state = shared.lock().unwrap();
            state.held && state.seen == take
        };
        if is_held {
            drop(shared);
            thread::sleep(Duration::from_millis(5));
            if let Some(reel) = &mut reel {
                reel.resume();
            }
            continue;
        }
        if let Some(reel) = &mut reel {
            drop(shared);
            // Waits until it is time for the next picture.
            let picture = reel.next(&plan);
            let air = reel.air();
            let Some(shared) = state.upgrade() else {
                return;
            };
            let started = {
                let mut state = shared.lock().unwrap();
                let started = air.video.clone().filter(|_| state.air.video != air.video);
                state.air = air;
                started
            };
            if let Some(video) = started {
                (plan.tell)(Spot::On(video));
            }
            if let Some(picture) = picture {
                let mut state = shared.lock().unwrap();
                state.picture = Some(Arc::new(picture));
                state.seen = reel.take;
                if state.take == reel.take && !state.held {
                    state.asked = None;
                }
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
    fn an_intro_belongs_to_its_video() {
        let folder = std::env::temp_dir().join(format!("touchstone-room-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for name in [
            "show.mp4",
            "Show-Intro.webm",
            "other.mp4",
            "x-intro.mp4",
            "a.txt",
        ] {
            fs::write(folder.join(name), "").unwrap();
        }
        let found = videos(&folder).unwrap();
        let (show, other) = (folder.join("show.mp4"), folder.join("other.mp4"));
        let intros = (intro_of(&show), intro_of(&other));
        fs::remove_dir_all(&folder).unwrap();
        // One that belongs to nothing is a video like any other.
        assert_eq!(found, [other, show, folder.join("x-intro.mp4")]);
        assert_eq!(intros, (Some(folder.join("Show-Intro.webm")), None));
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
