//! Plays a character's clips on a thread of its own, so the game never waits for it.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use image::RgbaImage;
use image::imageops::{self, FilterType};
use touchstone_overlay::Moving;

use crate::clip::{Clip, Edges};
use crate::{Mood, load};

const EVERY: Duration = Duration::from_millis(33);
/// How long one clip takes to turn into another.
const BLEND: Duration = Duration::from_millis(130);
/// How much taller it gets at the loudest, when a mood has no clip for talking.
const BOUNCE: f32 = 0.05;

/// A character on stage. Clones share it. It leaves when the last one is gone.
#[derive(Clone)]
pub struct Actor(Arc<Stage>);

struct Stage {
    name: String,
    moods: Vec<Mood>,
    /// Around everything in any clip.
    edges: Edges,
    mood: AtomicUsize,
    /// How loud the voice is, from 0 to 1, as the bits of an `f32`.
    voice: AtomicU32,
    /// The size that is needed, and whether to look the other way.
    wanted: Mutex<((u32, u32), bool)>,
    picture: Mutex<Arc<RgbaImage>>,
}

impl Actor {
    /// Reads all the clips in the folder, which can take a few seconds.
    pub fn load(folder: &Path) -> io::Result<Self> {
        let moods = load(folder)?;
        let clips = moods
            .iter()
            .flat_map(|m| std::iter::once(&m.quiet).chain(&m.talking));
        let edges = clips
            .map(|clip| clip.edges)
            .reduce(|[l, t, r, b], [ol, ot, or, ob]| [l.min(ol), t.min(ot), r.max(or), b.max(ob)])
            .filter(|[left, top, right, bottom]| left < right && top < bottom)
            .ok_or_else(|| io::Error::other("the clips are empty"))?;
        let stage = Arc::new(Stage {
            name: touchstone_overlay::name(folder),
            moods,
            edges,
            mood: AtomicUsize::new(0),
            voice: AtomicU32::new(0),
            wanted: Mutex::default(),
            picture: Mutex::default(),
        });
        let theirs = Arc::downgrade(&stage);
        thread::spawn(move || perform(&theirs));
        Ok(Self(stage))
    }

    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// The names of its moods, in the order of the number keys.
    pub fn moods(&self) -> impl Iterator<Item = &str> {
        self.0.moods.iter().map(|mood| mood.name.as_str())
    }

    pub fn mood(&self) -> usize {
        self.0.mood.load(Ordering::Relaxed)
    }

    /// Returns whether there is such a mood.
    pub fn set_mood(&self, mood: usize) -> bool {
        let known = mood < self.0.moods.len();
        if known {
            self.0.mood.store(mood, Ordering::Relaxed);
        }
        known
    }

    /// How loud the voice is, from 0 to 1. More than 0 is talking.
    pub fn say(&self, loud: f32) {
        self.0.voice.store(loud.to_bits(), Ordering::Relaxed);
    }

    pub fn is_talking(&self) -> bool {
        self.0.voice() > 0.0
    }

    /// As something to lay over a picture.
    pub fn moving(&self) -> Arc<dyn Moving> {
        self.0.clone()
    }
}

impl Stage {
    fn voice(&self) -> f32 {
        f32::from_bits(self.voice.load(Ordering::Relaxed))
    }

    fn clip(&self, mood: usize, talking: bool) -> &Clip {
        let mood = &self.moods[mood];
        match (&mood.talking, talking) {
            (Some(clip), true) => clip,
            _ => &mood.quiet,
        }
    }
}

impl Moving for Stage {
    fn shape(&self) -> f32 {
        let [left, top, right, bottom] = self.edges;
        (right - left) as f32 / (bottom - top) as f32
    }

    fn picture(&self, size: (u32, u32), flipped: bool) -> Arc<RgbaImage> {
        *self.wanted.lock().unwrap() = (size, flipped);
        self.picture.lock().unwrap().clone()
    }
}

/// What was drawn, so the same thing is not drawn again.
#[derive(PartialEq, Clone, Copy)]
struct Drawn {
    clip: (usize, bool),
    place: usize,
    size: (u32, u32),
    flipped: bool,
}

fn perform(stage: &Weak<Stage>) {
    let mut playing = (0, false);
    let mut since = Instant::now();
    let mut last: Option<Drawn> = None;
    // The last picture of the clip before this one, while it fades.
    let mut leaving: Option<(RgbaImage, Instant)> = None;
    let mut bounce = 0.0;
    let mut art = RgbaImage::default();
    let mut next = Instant::now();
    loop {
        next += EVERY;
        let now = Instant::now();
        match next.checked_duration_since(now) {
            Some(wait) => thread::sleep(wait),
            // Too busy to keep up, so do not try to catch up either.
            None => next = now,
        }
        let Some(stage) = stage.upgrade() else { return };
        let (size, flipped) = *stage.wanted.lock().unwrap();
        if size.0 == 0 || size.1 == 0 {
            continue; // Nobody is looking yet.
        }
        let voice = stage.voice();
        let mood = stage.mood.load(Ordering::Relaxed);
        let has_talk = stage.moods[mood].talking.is_some();
        let want = (mood, has_talk && voice > 0.0);
        let now = Instant::now();
        if want != playing {
            if last.is_some() {
                leaving = Some((art.clone(), now));
            }
            (playing, since) = (want, now);
        }
        let clip = stage.clip(playing.0, playing.1);
        let drawn = Drawn {
            clip: playing,
            place: clip.place(now - since),
            size,
            flipped,
        };
        let goal = if has_talk { 0.0 } else { voice * BOUNCE };
        let before = bounce;
        // Up quickly, down slowly.
        bounce += (goal - bounce) * if goal > bounce { 0.6 } else { 0.25 };
        if bounce < 0.002 {
            bounce = 0.0;
        }
        leaving = leaving.filter(|(_, since)| since.elapsed() < BLEND);
        if last == Some(drawn) && leaving.is_none() && before == bounce {
            continue;
        }
        if last.is_none_or(|last| (last.clip, last.place) != (drawn.clip, drawn.place)) {
            art = clip.picture(drawn.place, stage.edges);
        }
        last = Some(drawn);
        let mixed = leaving.as_ref().map(|(old, since)| {
            mix(
                old,
                &art,
                since.elapsed().as_secs_f32() / BLEND.as_secs_f32(),
            )
        });
        // It stands on the floor, so it grows upwards.
        let tall = (size.1 as f32 * (1.0 + bounce)).round() as u32;
        let from = mixed.as_ref().unwrap_or(&art);
        let mut sized = imageops::resize(from, size.0, tall, FilterType::Triangle);
        if flipped {
            imageops::flip_horizontal_in_place(&mut sized);
        }
        *stage.picture.lock().unwrap() = Arc::new(sized);
    }
}

/// From one picture to another. `far` runs from 0 to 1.
fn mix(from: &RgbaImage, to: &RgbaImage, far: f32) -> RgbaImage {
    if from.dimensions() != to.dimensions() {
        return to.clone();
    }
    let far = (far.clamp(0.0, 1.0) * 256.0) as u32;
    let mut mixed = to.clone();
    for (new, old) in mixed.iter_mut().zip(from.iter()) {
        *new = ((u32::from(*old) * (256 - far) + u32::from(*new) * far) >> 8) as u8;
    }
    mixed
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Stdio;
    use touchstone_media::{Running, ffmpeg};

    /// A see-through clip with a box of one color in the middle.
    fn make(folder: &Path, name: &str, color: &str) {
        let mut make = ffmpeg();
        make.stdin(Stdio::null())
            .args(["-f", "lavfi", "-i"])
            .arg(format!(
                "color={color}:s=100x200:r=24:d=1,format=rgba,pad=200:300:50:100:color=black@0"
            ))
            .args(["-c:v", "libvpx-vp9", "-pix_fmt", "yuva420p", "-b:v", "1M"])
            .args(["-deadline", "realtime", "-cpu-used", "8"])
            .arg(folder.join(name));
        Running::start(&mut make).unwrap().wait().unwrap();
    }

    /// The color in the middle, once it has settled.
    fn seen(actor: &Actor) -> (u32, u32, [u8; 4]) {
        let size = (150, 300);
        actor.moving().picture(size, false);
        thread::sleep(Duration::from_millis(400));
        let picture = actor.moving().picture(size, false);
        let (width, height) = picture.dimensions();
        (width, height, picture.get_pixel(width / 2, height / 2).0)
    }

    #[test]
    fn it_changes_mood_and_talks() {
        let folder = std::env::temp_dir().join(format!("touchstone-actor-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        make(&folder, "idle.webm", "red");
        make(&folder, "talk.webm", "lime");
        make(&folder, "smile.webm", "blue");
        let actor = Actor::load(&folder);
        fs::remove_dir_all(&folder).unwrap();
        let actor = actor.unwrap();

        assert_eq!(actor.moods().collect::<Vec<_>>(), ["idle", "smile"]);
        // Without the empty part around it.
        assert!((actor.moving().shape() - 0.5).abs() < 0.02);
        let is = |(_, _, [r, g, b, a]): (u32, u32, [u8; 4]), wanted: [bool; 3]| {
            assert!(a > 250, "{a}");
            assert_eq!([r > 180, g > 180, b > 180], wanted, "{r} {g} {b}");
        };
        let quiet = seen(&actor);
        assert_eq!((quiet.0, quiet.1), (150, 300));
        is(quiet, [true, false, false]);

        actor.say(0.8);
        let talking = seen(&actor);
        assert_eq!(talking.1, 300);
        is(talking, [false, true, false]);

        // This mood has no clip for talking, so it bounces.
        assert!(actor.set_mood(1) && !actor.set_mood(2));
        let bouncing = seen(&actor);
        assert!(bouncing.1 > 305, "{}", bouncing.1);
        is(bouncing, [false, false, true]);
        actor.say(0.0);
        assert_eq!(seen(&actor).1, 300);
    }

    #[test]
    fn a_folder_without_clips_says_so() {
        let folder = std::env::temp_dir().join(format!("touchstone-none-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let none = Actor::load(&folder).err().unwrap().to_string();
        fs::write(folder.join("idle.png"), "nothing").unwrap();
        let broken = Actor::load(&folder).err().unwrap().to_string();
        fs::remove_dir_all(&folder).unwrap();
        assert!(none.contains("no clips"), "{none}");
        assert!(broken.contains("not a picture"), "{broken}");
    }
}
