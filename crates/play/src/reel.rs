//! One run through a piece of video, paced by the clock, or one picture from it.

use std::io::{self, Read};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_media::ffmpeg;

use crate::{HEIGHT, Loop, WIDTH};

pub const SOUND_RATE: u32 = 48_000;

const PICTURE_BYTES: usize = (WIDTH * HEIGHT * 4) as usize;

/// Sound goes out in pieces of 10 ms.
const PIECE_FRAMES: usize = SOUND_RATE as usize / 100;
/// The speakers play sound about this long after getting it, so it is sent early.
const SPEAKER_DELAY: Duration = Duration::from_millis(60);
/// How long to hold the first picture for sound that is slow to start.
const SOUND_PATIENCE: Duration = Duration::from_millis(500);

pub struct Reel {
    from_ms: i64,
    fps: f64,
    pictures: Decoder<Vec<u8>>,
    sound: Decoder<Vec<f32>>,
    opened: Instant,
    /// Set when the first picture is shown.
    started: Option<Instant>,
    /// Waiting to be shown first.
    first: Option<Vec<u8>>,
    first_sound: Option<Vec<f32>>,
    shown: u64,
    pieces_sent: u32,
}

#[derive(Default)]
pub struct Tick {
    pub picture: Option<Vec<u8>>,
    pub sound: Vec<f32>,
    pub ended: bool,
}

impl Reel {
    pub fn open(what: &Loop, from_ms: i64) -> io::Result<Self> {
        let input = |command: &mut Command| {
            command
                .args(["-ss", &seconds(from_ms)])
                .args(["-t", &seconds(what.end_ms - from_ms)])
                .arg("-i")
                .arg(&what.video);
        };
        let mut video = ffmpeg();
        input(&mut video);
        let filter = format!("fps={},{}", what.fps, fit());
        video
            .args(["-map", "0:v:0", "-vf", &filter])
            .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"]);
        let mut sound = ffmpeg();
        input(&mut sound);
        sound.args(["-map", "0:a:0", "-ac", "2"]).args([
            "-ar",
            &SOUND_RATE.to_string(),
            "-f",
            "f32le",
            "-",
        ]);

        Ok(Self {
            from_ms,
            fps: what.fps,
            pictures: Decoder::start(video, PICTURE_BYTES, 8, |bytes| bytes)?,
            sound: Decoder::start(sound, PIECE_FRAMES * 8, 50, |bytes| {
                let samples = bytes.as_chunks().0.iter();
                samples.map(|sample| f32::from_le_bytes(*sample)).collect()
            })?,
            opened: Instant::now(),
            started: None,
            first: None,
            first_sound: None,
            shown: 0,
            pieces_sent: 0,
        })
    }

    pub fn has_shown_anything(&self) -> bool {
        self.shown > 0
    }

    pub fn position_ms(&self) -> i64 {
        let last = self.shown.saturating_sub(1) as f64;
        self.from_ms + (last / self.fps * 1000.0) as i64
    }

    /// Whatever is due by now.
    pub fn tick(&mut self) -> Tick {
        match self.started {
            Some(started) => self.keep_going(started.elapsed()),
            None => self.try_to_start(),
        }
    }

    /// Starts once both picture and sound are ready, so they start together.
    fn try_to_start(&mut self) -> Tick {
        if self.first.is_none() {
            match self.pictures.items.try_recv() {
                Ok(picture) => self.first = Some(picture),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    return Tick {
                        ended: true,
                        ..Tick::default()
                    };
                }
            }
        }
        let mut sound_ready = self.first_sound.is_some();
        if !sound_ready {
            match self.sound.items.try_recv() {
                Ok(piece) => {
                    self.first_sound = Some(piece);
                    sound_ready = true;
                }
                Err(TryRecvError::Empty) => {}
                // This video has no sound.
                Err(TryRecvError::Disconnected) => sound_ready = true,
            }
        }
        if self.first.is_none() || !(sound_ready || self.opened.elapsed() > SOUND_PATIENCE) {
            return Tick::default();
        }
        self.started = Some(Instant::now());
        self.shown = 1;
        let mut tick = self.keep_going(Duration::ZERO);
        // A second picture cannot be due yet.
        tick.picture = self.first.take();
        tick
    }

    fn keep_going(&mut self, elapsed: Duration) -> Tick {
        let mut tick = Tick::default();
        let due = (elapsed.as_secs_f64() * self.fps) as u64 + 1;
        while self.shown < due {
            match self.pictures.items.try_recv() {
                // Skips ahead if the computer cannot keep up.
                Ok(picture) => {
                    tick.picture = Some(picture);
                    self.shown += 1;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    tick.ended = true;
                    break;
                }
            }
        }
        while Duration::from_millis(10) * self.pieces_sent < elapsed + SPEAKER_DELAY {
            let Some(piece) = self
                .first_sound
                .take()
                .or_else(|| self.sound.items.try_recv().ok())
            else {
                break;
            };
            tick.sound.extend(piece);
            self.pieces_sent += 1;
        }
        tick
    }
}

/// The picture on show at `at_ms`.
pub fn picture(what: &Loop, at_ms: i64) -> io::Result<Vec<u8>> {
    let output = ffmpeg()
        .stdin(Stdio::null())
        .args(["-ss", &seconds(at_ms)])
        .arg("-i")
        .arg(&what.video)
        .args(["-map", "0:v:0", "-frames:v", "1", "-vf", &fit()])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()?;
    match output.stdout.len() == PICTURE_BYTES {
        true => Ok(output.stdout),
        false => Err(io::Error::other("there is no picture there")),
    }
}

/// Scales to our size, adding black bars where the shape differs.
fn fit() -> String {
    format!(
        "scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease,\
         pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
    )
}

/// An FFmpeg whose output is read in pieces of equal size.
struct Decoder<T> {
    child: Child,
    items: Receiver<T>,
}

impl<T: Send + 'static> Decoder<T> {
    fn start(
        mut command: Command,
        piece_bytes: usize,
        ahead: usize,
        convert: fn(Vec<u8>) -> T,
    ) -> io::Result<Self> {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut output = child.stdout.take().expect("stdout was piped");
        let (sender, items) = mpsc::sync_channel(ahead);
        thread::spawn(move || {
            loop {
                let mut piece = vec![0; piece_bytes];
                // Ends when FFmpeg does, or when nobody wants more.
                if output.read_exact(&mut piece).is_err() || sender.send(convert(piece)).is_err() {
                    return;
                }
            }
        });
        Ok(Self { child, items })
    }
}

impl<T> Drop for Decoder<T> {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn seconds(ms: i64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}
