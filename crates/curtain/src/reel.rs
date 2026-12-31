//! A video going round and round, its end blended into its beginning.

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use image::RgbaImage;
use touchstone_media::{Decoder, ffmpeg, video_duration_ms};

use crate::mix;

const FPS: usize = 30;
/// How much of the end is blended into the beginning.
const OVERLAP: usize = FPS * 7 / 10;
/// Opening a video takes a moment, so start before it is needed.
const HEAD_START: usize = FPS;
/// Each picture takes 8 MB, so do not keep many.
const AHEAD: usize = 4;
const TOO_LONG: Duration = Duration::from_secs(5);

type Pictures = Decoder<Vec<u8>>;

pub struct Reel {
    video: PathBuf,
    size: (u32, u32),
    /// How many pictures it has, and how many of them are blended. Unknown for something
    /// that only has one picture or cannot be read.
    length: Option<(usize, usize)>,
    playing: Option<Pictures>,
    /// How many pictures of it were shown.
    shown: usize,
    following: Option<Pictures>,
    due: Instant,
}

impl Reel {
    pub fn open(video: &Path, size: (u32, u32)) -> Self {
        let count = video_duration_ms(video).unwrap_or(0) as usize * FPS / 1000;
        Self {
            video: video.into(),
            size,
            length: (count >= 8).then(|| (count, OVERLAP.min(count / 4))),
            playing: start(video, size),
            shown: 0,
            following: None,
            due: Instant::now(),
        }
    }

    pub fn is_for(&self, video: &Path, size: (u32, u32)) -> bool {
        self.video == video && self.size == size
    }

    /// The next picture, when it is time for it. `None` if the last one should stay.
    pub fn next(&mut self) -> Option<RgbaImage> {
        self.due += Duration::from_secs(1) / FPS as u32;
        let now = Instant::now();
        match self.due.checked_duration_since(now) {
            Some(wait) => thread::sleep(wait),
            // Too busy to keep up, so do not rush after it either.
            None => self.due = now,
        }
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
        if self.following.is_none() && self.shown + overlap + HEAD_START >= count {
            self.following = start(&self.video, self.size);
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
            self.playing = self
                .following
                .take()
                .or_else(|| start(&self.video, self.size));
            self.shown = blended;
        }
        picture
    }

    fn framed(&self, pixels: Vec<u8>) -> Option<RgbaImage> {
        RgbaImage::from_raw(self.size.0, self.size.1, pixels)
    }
}

fn start(video: &Path, (width, height): (u32, u32)) -> Option<Pictures> {
    let mut command = ffmpeg();
    command
        .arg("-i")
        .arg(video)
        .args(["-map", "0:v:0", "-vf"])
        .arg(format!(
            "fps={FPS},scale={width}:{height}:force_original_aspect_ratio=decrease,\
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

    #[test]
    fn it_goes_round_without_a_jump() {
        // Goes from black to white in two seconds, so the loop would be a hard cut.
        let video = "color=black:s=64x36:r=30:d=2,geq=lum='16+219*N/60':cb=128:cr=128";
        let video = make(
            "ramp.mp4",
            video,
            &["-c:v", "libx264", "-pix_fmt", "yuv420p"],
        );
        let mut reel = Reel::open(&video, (64, 36));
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
        let turns = shades
            .windows(2)
            .filter(|pair| pair[1] < pair[0] - 4)
            .count();
        assert!(turns > 10, "it never went back: {shades:?}");
    }

    #[test]
    fn a_picture_is_shown_once_and_stays() {
        let picture = make("still.png", "color=red:s=32x32", &["-frames:v", "1"]);
        let mut reel = Reel::open(&picture, (64, 36));
        let first = reel.next().unwrap();
        let second = reel.next();
        std::fs::remove_file(&picture).unwrap();
        // With black on both sides, since it has another shape.
        assert_eq!(first.get_pixel(2, 18).0[0], 0);
        assert!(first.get_pixel(32, 18).0[0] > 240);
        assert!(second.is_none());
    }
}
