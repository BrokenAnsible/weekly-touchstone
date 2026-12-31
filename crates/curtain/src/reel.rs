//! A video going round and round, its end blended into its beginning. Something else can
//! play once before it.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use image::RgbaImage;
use touchstone_media::{Decoder, ffmpeg, video_duration_ms, video_fps};

use crate::mix;

/// More pictures per second than this only make work.
const FASTEST: f64 = 30.0;
/// How many seconds of the end are blended into the beginning.
const LOOP_BLEND: f64 = 0.7;
/// The same for an intro and what follows it.
pub const INTRO_BLEND: f64 = 1.0;
/// Each picture takes 8 MB, so do not keep many.
const AHEAD: usize = 4;
/// Being further behind than this is not made up for.
const TOO_LATE: Duration = Duration::from_secs(2);
const TOO_LONG: Duration = Duration::from_secs(5);

type Pictures = Decoder<Vec<u8>>;
/// How many pictures something has, and how many of them are blended into what follows.
type Length = (usize, usize);

pub struct Reel {
    pub take: u32,
    video: PathBuf,
    size: (u32, u32),
    fps: usize,
    /// Unknown for something that only has one picture or cannot be read.
    loop_length: Option<Length>,
    /// Of what is playing now.
    length: Option<Length>,
    is_intro: bool,
    playing: Option<Pictures>,
    /// How many pictures of it were shown.
    shown: usize,
    following: Option<Pictures>,
    /// When the last picture was due, or `None` until the first one after a start.
    due: Option<Instant>,
}

pub fn fps_of(video: &Path) -> usize {
    let fps = video_fps(video).unwrap_or(FASTEST).min(FASTEST);
    (fps.round() as usize).max(1)
}

pub fn length_of(video: &Path, fps: usize, blend: f64) -> Option<Length> {
    let count = video_duration_ms(video).unwrap_or(0) as usize * fps / 1000;
    let blended = (blend * fps as f64) as usize;
    (count >= 8).then(|| (count, blended.min(count / 4)))
}

impl Reel {
    /// Starts with the intro, without its first `skip` pictures.
    pub fn open(
        video: &Path,
        intro: Option<&Path>,
        size: (u32, u32),
        skip: usize,
        take: u32,
    ) -> Self {
        let fps = fps_of(video);
        let loop_length = length_of(video, fps, LOOP_BLEND);
        let intro = intro.and_then(|intro| Some((intro, length_of(intro, fps, INTRO_BLEND)?)));
        let (first, length) = match intro {
            Some((intro, length)) => (intro, Some(length)),
            None => (video, loop_length),
        };
        let shown = if intro.is_some() { skip } else { 0 };
        Self {
            take,
            video: video.into(),
            size,
            fps,
            loop_length,
            length,
            is_intro: intro.is_some(),
            playing: start(first, size, fps, shown),
            shown,
            following: None,
            due: None,
        }
    }

    pub fn is_for(&self, video: &Path, size: (u32, u32)) -> bool {
        self.video == video && self.size == size
    }

    /// How much of the intro was shown, or `usize::MAX` if it is over.
    pub fn shown_of_intro(&self) -> usize {
        match self.is_intro {
            true => self.shown,
            false => usize::MAX,
        }
    }

    /// Goes on after a pause without making up for it.
    pub fn resume(&mut self) {
        self.due = self.due.map(|_| Instant::now());
    }

    /// The next picture, when it is time for it. `None` if the last one should stay.
    pub fn next(&mut self) -> Option<RgbaImage> {
        let step = Duration::from_secs(1) / self.fps as u32;
        let due = self.due.map(|due| due + step);
        let late = due.map(|due| Instant::now().saturating_duration_since(due));
        let (Some(due), Some(late)) = (due, late.filter(|late| *late <= TOO_LATE)) else {
            // The first one, or something like the computer sleeping came between. Time
            // starts when it is there, since opening a video takes a moment.
            let picture = self.advance();
            self.due = Some(Instant::now());
            return picture;
        };
        self.due = Some(due);
        thread::sleep(due.saturating_duration_since(Instant::now()));
        // Leave some out, so that the picture stays with its sound.
        let mut picture = self.advance();
        for _ in 0..late.as_nanos() / step.as_nanos() {
            self.due = self.due.map(|due| due + step);
            picture = self.advance().or(picture);
        }
        picture
    }

    fn advance(&mut self) -> Option<RgbaImage> {
        let Some(playing) = &self.playing else {
            thread::sleep(Duration::from_millis(100));
            return None;
        };
        let picture = playing.items.recv_timeout(TOO_LONG).ok();
        let Some((count, overlap)) = self.length else {
            // A still picture. Once it was shown there is nothing more to do.
            self.playing = None;
            return picture.and_then(|picture| self.framed(picture));
        };
        self.shown += 1;
        // Opening a video takes a moment, so start a second before it is needed.
        if self.following.is_none() && self.shown + overlap + self.fps >= count {
            self.following = start(&self.video, self.size, self.fps, 0);
        }
        // From here on two of them play at once.
        let blended = (self.shown + overlap).saturating_sub(count);
        let next = match &self.following {
            Some(following) if blended > 0 => following.items.recv_timeout(TOO_LONG).ok(),
            _ => None,
        };
        let picture = match (picture, next) {
            (Some(picture), Some(next)) => {
                let mut picture = self.framed(picture)?;
                mix(&mut picture, &next, blended as f32 / (overlap + 1) as f32);
                Some(picture)
            }
            (Some(only), None) | (None, Some(only)) => self.framed(only),
            (None, None) => None,
        };
        if picture.is_none() || blended >= overlap {
            // The beginning has been playing for a while already.
            let following = self.following.take();
            self.playing = following.or_else(|| start(&self.video, self.size, self.fps, 0));
            self.shown = blended;
            self.length = self.loop_length;
            self.is_intro = false;
        }
        picture
    }

    fn framed(&self, pixels: Vec<u8>) -> Option<RgbaImage> {
        RgbaImage::from_raw(self.size.0, self.size.1, pixels)
    }
}

fn start(video: &Path, (width, height): (u32, u32), fps: usize, skip: usize) -> Option<Pictures> {
    let mut command = ffmpeg();
    if skip > 0 {
        command.args(["-ss", &format!("{:.3}", skip as f64 / fps as f64)]);
    }
    command
        .arg("-i")
        .arg(video)
        .args(["-map", "0:v:0", "-vf"])
        .arg(format!(
            "fps={fps},scale={width}:{height}:force_original_aspect_ratio=decrease,\
             pad={width}:{height}:-1:-1:color=black,format=rgba"
        ))
        .args(["-f", "rawvideo", "-"]);
    let bytes = (width * height * 4) as usize;
    Decoder::start(command, bytes, AHEAD, |pixels| pixels).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use touchstone_media::Running;

    fn make(name: &str, what: &str, more: &[&str]) -> PathBuf {
        let name = format!("touchstone-{}-{name}", std::process::id());
        let path = std::env::temp_dir().join(name);
        let mut make = ffmpeg();
        make.stdin(Stdio::null())
            .args(["-f", "lavfi", "-i", what])
            .args(more)
            .arg(&path);
        Running::start(&mut make).unwrap().wait().unwrap();
        path
    }

    const H264: [&str; 4] = ["-c:v", "libx264", "-pix_fmt", "yuv420p"];

    #[test]
    fn it_goes_round_without_a_jump() {
        // Goes from black to white in two seconds, so the loop would be a hard cut.
        let video = "color=black:s=64x36:r=30:d=2,geq=lum='16+219*N/60':cb=128:cr=128";
        let video = make("ramp.mp4", video, &H264);
        let mut reel = Reel::open(&video, None, (64, 36), 0, 0);
        let begin = Instant::now();
        let shades: Vec<i32> = (0..150)
            .filter_map(|_| reel.next())
            .map(|picture| i32::from(picture.get_pixel(30, 18).0[0]))
            .collect();
        let took = begin.elapsed().as_secs_f32();
        std::fs::remove_file(&video).unwrap();
        assert_eq!(shades.len(), 150);
        assert!((4.5..6.5).contains(&took), "{took}");
        let steps = shades.windows(2).map(|pair| (pair[1] - pair[0]).abs());
        let largest = steps.max().unwrap();
        assert!(largest < 40, "{largest}: {shades:?}");
        let turns = shades.windows(2).filter(|pair| pair[1] < pair[0] - 4);
        assert!(turns.count() > 10, "it never went back: {shades:?}");
    }

    #[test]
    fn an_intro_plays_once_and_fades_into_the_loop() {
        let intro = make("red.mp4", "color=red:s=64x36:r=24:d=2.5", &H264);
        let video = make("blue.mp4", "color=blue:s=64x36:r=24:d=2", &H264);
        let mut reel = Reel::open(&video, Some(&intro), (64, 36), 0, 0);
        let seen: Vec<[u8; 4]> = (0..130)
            .filter_map(|_| reel.next())
            .map(|picture| picture.get_pixel(30, 18).0)
            .collect();
        let late = Reel::open(&video, Some(&intro), (64, 36), 30, 0).shown_of_intro();
        let fps = fps_of(&video);
        std::fs::remove_file(&intro).unwrap();
        std::fs::remove_file(&video).unwrap();
        assert_eq!((fps, late, reel.shown_of_intro()), (24, 30, usize::MAX));
        // A second and a half of red, a fade, and never red again.
        let red = seen.iter().take_while(|color| color[0] > 240).count();
        assert!((44..=49).contains(&red), "{red}");
        let mixed = seen.iter().filter(|c| c[0] > 30 && c[2] > 30).count();
        assert!((10..=16).contains(&mixed), "{mixed}");
        assert!(
            seen[62..]
                .iter()
                .all(|color| color[0] < 30 && color[2] > 200)
        );
    }

    #[test]
    fn it_keeps_time_on_a_busy_computer() {
        let video = make("time.mp4", "color=blue:s=64x36:r=24:d=4", &H264);
        let mut reel = Reel::open(&video, None, (64, 36), 0, 0);
        let begin = Instant::now();
        let mut pictures = 0;
        while begin.elapsed() < Duration::from_secs(2) {
            pictures += usize::from(reel.next().is_some());
            // Far too slow for 24 pictures per second.
            thread::sleep(Duration::from_millis(90));
        }
        std::fs::remove_file(&video).unwrap();
        assert!(pictures < 25, "{pictures}");
        assert!((42..=54).contains(&reel.shown), "{}", reel.shown);
    }

    #[test]
    fn a_picture_is_shown_once_and_stays() {
        let picture = make("still.png", "color=red:s=32x32", &["-frames:v", "1"]);
        let mut reel = Reel::open(&picture, None, (64, 36), 0, 0);
        let first = reel.next().unwrap();
        let second = reel.next();
        std::fs::remove_file(&picture).unwrap();
        // With black on both sides, since it has another shape.
        assert_eq!(first.get_pixel(2, 18).0[0], 0);
        assert!(first.get_pixel(32, 18).0[0] > 240);
        assert!(second.is_none());
    }
}
