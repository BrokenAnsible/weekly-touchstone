//! Your own voice, while a character speaks for you. The microphone is only open then.

use std::io;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_capture::{AudioChunk, AudioSource, SoundChoice};
use touchstone_character::Ears;
use touchstone_core::Kind;

use crate::feed::Feed;
use crate::level::{Level, Volumes};
use crate::news::News;
use crate::selector::Selector;
use crate::sound::loudness;

/// What its volume is remembered by.
pub const YOURS: &str = "your voice";
/// What recordings expect.
const RATE: u32 = 48_000;
const LOOK_EVERY: Duration = Duration::from_millis(50);
const RETRY_EVERY: Duration = Duration::from_secs(3);
const GONE_AFTER: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    pub name: String,
    /// From 0 to 1, after its volume.
    pub level: f32,
}

/// Clones share it.
#[derive(Clone, Default)]
pub struct Voice(Arc<Mutex<Option<Heard>>>);

/// Whether a microphone of its own is needed now. A webcam already comes with your voice.
fn is_needed(selector: &Selector, feed: &Feed) -> bool {
    // Nobody should hear you getting ready.
    if feed.curtain.is_down() {
        return false;
    }
    match selector.source().map(|source| source.kind) {
        Some(Kind::DressingRoom) => true,
        Some(Kind::Capture) => feed.overlay.showing().is_some_and(|on| on.is_moving),
        Some(Kind::Webcam) | None => false,
    }
}

impl Voice {
    /// The microphone, if it is on.
    pub fn heard(&self) -> Option<Heard> {
        self.0.lock().unwrap().clone()
    }

    pub fn start(
        &self,
        device: &str,
        selector: Selector,
        feed: Feed,
        volumes: Volumes,
        news: News,
    ) {
        let voice = self.clone();
        let choice = match device.is_empty() {
            true => SoundChoice::Default,
            false => SoundChoice::Named(device.into()),
        };
        thread::spawn(move || {
            let mut last_error = String::new();
            loop {
                if !is_needed(&selector, &feed) {
                    last_error.clear();
                    thread::sleep(LOOK_EVERY);
                    continue;
                }
                let needed = || is_needed(&selector, &feed);
                let result = voice.listen(&choice, needed, &feed, &volumes);
                *voice.0.lock().unwrap() = None;
                feed.cast.say(0.0);
                feed.tape.pause_voice();
                let Err(error) = result else { continue };
                let error = error.to_string();
                if error != last_error {
                    news.say(format!("Cannot hear your voice: {error}"));
                    last_error = error;
                }
                thread::sleep(RETRY_EVERY);
            }
        });
    }

    fn listen(
        &self,
        choice: &SoundChoice,
        needed: impl Fn() -> bool,
        feed: &Feed,
        volumes: &Volumes,
    ) -> io::Result<()> {
        let source = AudioSource::open(choice)?;
        let mut ears = Ears::default();
        let mut even = Even::new(source.rate);
        let mut volume = Level::new(volumes.of(YOURS), RATE);
        let mut level: f32 = 0.0;
        let mut last_heard = Instant::now();
        while needed() {
            let Some(chunk) = source.next_chunk(LOOK_EVERY)? else {
                if last_heard.elapsed() > GONE_AFTER {
                    return Err(io::Error::other("the microphone stopped"));
                }
                continue;
            };
            last_heard = Instant::now();
            // The character talks along whatever the volume is, even when it is muted.
            feed.cast.say(ears.hear(&chunk.samples, source.rate));
            let mut samples = even.out(&chunk.samples);
            volume.apply(volumes.of(YOURS), 1.0, &mut samples);
            level = loudness(&samples).max(level - 0.02);
            *self.0.lock().unwrap() = Some(Heard {
                name: source.name.clone(),
                level,
            });
            feed.tape.push_voice(AudioChunk {
                captured: chunk.captured,
                samples: samples.into(),
            });
        }
        Ok(())
    }
}

/// Brings stereo sound of any rate to the one that recordings use.
struct Even {
    /// How far to go in the sound that comes in for each frame that goes out.
    step: f64,
    /// Where the next frame lies, counted from `last`.
    at: f64,
    last: [f32; 2],
}

impl Even {
    fn new(rate: u32) -> Self {
        Self {
            step: f64::from(rate) / f64::from(RATE),
            at: 1.0,
            last: [0.0; 2],
        }
    }

    fn out(&mut self, samples: &[f32]) -> Vec<f32> {
        if self.step == 1.0 {
            return samples.to_vec();
        }
        let frames = samples.as_chunks::<2>().0;
        let Some(end) = frames.last() else {
            return Vec::new();
        };
        let frame = |n: usize| if n == 0 { self.last } else { frames[n - 1] };
        let mut out = Vec::with_capacity((samples.len() as f64 / self.step) as usize + 2);
        let mut at = self.at;
        while at <= frames.len() as f64 {
            let first = at as usize;
            let far = (at - first as f64) as f32;
            let (a, b) = (frame(first), frame((first + 1).min(frames.len())));
            out.extend([a[0] + (b[0] - a[0]) * far, a[1] + (b[1] - a[1]) * far]);
            at += self.step;
        }
        self.at = at - frames.len() as f64;
        self.last = *end;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_rate_keeps_the_same_tone() {
        let tone = |rate: f64| -> Vec<f32> {
            let wave = |n: usize| (n as f64 / rate * 300.0 * std::f64::consts::TAU).sin() as f32;
            (0..rate as usize).flat_map(|n| [wave(n); 2]).collect()
        };
        for rate in [16_000, 44_100, 96_000] {
            let mut even = Even::new(rate);
            let sound = tone(f64::from(rate));
            let out: Vec<f32> = sound
                .chunks(882)
                .flat_map(|piece| even.out(piece))
                .collect();
            assert!(out.len().abs_diff(96_000) <= 8, "{rate}: {}", out.len());
            let expected = tone(48_000.0);
            // Where the first frame lands may differ a little.
            let shift = |by: usize| {
                let pairs = out[by * 2..80_000].iter().zip(&expected);
                pairs.fold(0.0_f32, |most, (a, b)| most.max((a - b).abs()))
            };
            let off = (0..5).map(shift).fold(f32::MAX, f32::min);
            assert!(off < 0.03, "{rate}: {off}");
        }
    }

    #[test]
    fn the_usual_rate_is_left_alone() {
        let sound = [0.1, 0.2, 0.3, 0.4];
        assert_eq!(Even::new(RATE).out(&sound), sound);
    }
}
