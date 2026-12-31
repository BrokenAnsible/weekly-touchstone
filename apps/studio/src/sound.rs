//! Reads sound on its own thread: to the recording, the meter and the speakers.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_capture::{AudioChunk, AudioSource, Monitor, Source};
use touchstone_character::Ears;
use touchstone_core::Kind;

use crate::feed::Feed;
use crate::level::{Level, Volumes};
use crate::news::News;
use crate::selector::Selector;
use crate::voice::{Even, RATE};

const RETRY_EVERY: Duration = Duration::from_secs(3);
/// A working input sends something, even in a silent room. After this long with nothing,
/// it is gone, though not every system says so.
const GONE_AFTER: Duration = Duration::from_secs(3);
/// How much silence to send at a time while the microphone is off.
const SILENCE: Duration = Duration::from_millis(20);
/// The quietest level the meter shows.
const FLOOR_DB: f32 = -60.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Input {
    pub name: String,
    pub rate: u32,
}

/// The sound input's state. Clones share it.
#[derive(Clone, Default)]
pub struct Sound {
    input: Arc<Mutex<Option<Input>>>,
    /// Loudness from 0 to 1, stored as the bits of an `f32`.
    level: Arc<AtomicU32>,
    listening: Arc<AtomicBool>,
    /// Set while the viewer plays, so live sound does not talk over it.
    hushed: Arc<AtomicBool>,
    pub volumes: Volumes,
}

impl Sound {
    /// The open input, if there is one.
    pub fn input(&self) -> Option<Input> {
        self.input.lock().unwrap().clone()
    }

    pub fn level(&self) -> f32 {
        f32::from_bits(self.level.load(Ordering::Relaxed))
    }

    pub fn is_listening(&self) -> bool {
        self.listening.load(Ordering::Relaxed)
    }

    pub fn hush(&self, hushed: bool) {
        self.hushed.store(hushed, Ordering::Relaxed);
    }

    /// Turns the speakers on or off, and returns whether they are now on.
    pub fn toggle_listening(&self) -> bool {
        !self.listening.fetch_xor(true, Ordering::Relaxed)
    }

    fn set_level(&self, level: f32) {
        self.level.store(level.to_bits(), Ordering::Relaxed);
    }

    /// Forgets the input that was on, while another is being opened.
    pub fn clear(&self) {
        *self.input.lock().unwrap() = None;
        self.set_level(0.0);
    }

    /// Keeps the sound of whichever source is on open, coming back to it if it is
    /// unplugged.
    pub fn start(&self, selector: Selector, feed: Feed, news: News) {
        let sound = self.clone();
        thread::spawn(move || {
            let mut last_error = String::new();
            loop {
                let place = selector.current();
                let result = match selector.source() {
                    // Nothing plays in there. Your voice is heard elsewhere.
                    Some(source) if source.is_dressing_room() => {
                        sound.clear();
                        selector.wait_for_change(place, RETRY_EVERY);
                        continue;
                    }
                    Some(source) if source.kind == Kind::Webcam => {
                        sound.run_webcam(&source, place, &selector, &feed, &news)
                    }
                    Some(source) => sound.run(&source, place, &selector, &feed, &news),
                    None => Err(io::Error::other("there is no source")),
                };
                if selector.current() != place {
                    last_error.clear();
                    continue;
                }
                let Err(error) = result else { continue };
                sound.clear();
                let error = error.to_string();
                // Say it once, not every few seconds.
                if error != last_error {
                    news.say(format!("No sound: {error}"));
                    last_error = error;
                }
                news.wake();
                selector.wait_for_change(place, RETRY_EVERY);
            }
        });
    }

    /// Returns when another source is chosen.
    fn run(
        &self,
        chosen: &Source,
        place: usize,
        selector: &Selector,
        feed: &Feed,
        news: &News,
    ) -> io::Result<()> {
        let source = chosen.open_sound()?;
        if selector.current() != place {
            return Ok(());
        }
        *self.input.lock().unwrap() = Some(Input {
            name: source.name.clone(),
            rate: source.rate,
        });
        if selector.current() != place {
            // Another one was chosen just now, so take that back.
            self.clear();
            return Ok(());
        }
        let mut monitor = None;
        let mut volume = Level::new(self.volumes.of(&chosen.name), source.rate);
        let mut level: f32 = 0.0;
        let mut last_heard = Instant::now();
        loop {
            let chunk = source.next_chunk(Duration::from_millis(200))?;
            if selector.current() != place {
                return Ok(());
            }

            self.keep_listening(&source, &mut monitor, news);

            let Some(mut chunk) = chunk else {
                self.set_level(0.0);
                if last_heard.elapsed() > GONE_AFTER {
                    return Err(io::Error::other("the sound input stopped"));
                }
                continue;
            };
            last_heard = Instant::now();
            let share = 1.0 - feed.curtain.level();
            let samples = Arc::make_mut(&mut chunk.samples);
            volume.apply(self.volumes.of(&chosen.name), share, samples);
            if let Some(monitor) = &monitor {
                monitor.play(&chunk.samples);
            }
            // Jump up at once and fall slowly, so short sounds can be seen.
            level = loudness(&chunk.samples).max(level - 0.02);
            self.set_level(level);
            feed.tape.push_sound(chunk, source.rate);
        }
    }

    /// Opens or closes the speakers.
    fn keep_listening(&self, source: &AudioSource, monitor: &mut Option<Monitor>, news: &News) {
        if !self.is_listening() || self.hushed.load(Ordering::Relaxed) {
            *monitor = None;
        } else if monitor.is_none() {
            match source.monitor() {
                Ok(opened) => *monitor = Some(opened),
                Err(error) => {
                    self.listening.store(false, Ordering::Relaxed);
                    news.say(format!("Cannot listen: {error}"));
                }
            }
        }
    }

    /// The sound of a webcam is your microphone, so it is only open while you are on the
    /// air. Until then there is silence, always at the same rate, so that you can go on the
    /// air in the middle of a recording.
    fn run_webcam(
        &self,
        chosen: &Source,
        place: usize,
        selector: &Selector,
        feed: &Feed,
        news: &News,
    ) -> io::Result<()> {
        let mut next = Instant::now();
        let quiet: Arc<[f32]> = vec![0.0; (RATE / 50) as usize * 2].into();
        let input = |name: &str| {
            let name = name.into();
            *self.input.lock().unwrap() = Some(Input { name, rate: RATE });
        };
        input("Microphone");
        while selector.current() == place {
            if feed.is_on_air(place) {
                if let Err(error) = self.speak(chosen, place, selector, feed, news, input) {
                    // The sign must not say that someone hears you.
                    feed.mic.off();
                    news.say(format!(
                        "You are off the air. Your microphone failed: {error}"
                    ));
                }
                feed.cast.say(0.0);
                self.set_level(0.0);
                input("Microphone");
                next = Instant::now();
                continue;
            }
            let chunk = AudioChunk {
                captured: next,
                samples: quiet.clone(),
            };
            feed.tape.push_sound(chunk, RATE);
            next += SILENCE;
            match next.checked_duration_since(Instant::now()) {
                Some(wait) => thread::sleep(wait),
                // Such as after the computer slept.
                None if next.elapsed() > GONE_AFTER => next = Instant::now(),
                None => {}
            }
        }
        Ok(())
    }

    /// Returns when you go off the air or choose another source.
    fn speak(
        &self,
        chosen: &Source,
        place: usize,
        selector: &Selector,
        feed: &Feed,
        news: &News,
        input: impl Fn(&str),
    ) -> io::Result<()> {
        let source = chosen.open_sound()?;
        input(&source.name);
        let mut monitor = None;
        let mut volume = Level::new(self.volumes.of(&chosen.name), source.rate);
        let mut level: f32 = 0.0;
        let mut ears = Ears::default();
        let mut even = Even::new(source.rate);
        let mut last_heard = Instant::now();
        loop {
            let chunk = source.next_chunk(Duration::from_millis(50))?;
            if selector.current() != place || !feed.is_on_air(place) {
                return Ok(());
            }
            self.keep_listening(&source, &mut monitor, news);
            let Some(mut chunk) = chunk else {
                self.set_level(0.0);
                if last_heard.elapsed() > GONE_AFTER {
                    return Err(io::Error::other("the microphone stopped"));
                }
                continue;
            };
            last_heard = Instant::now();
            // A character on top of the picture talks along, whatever the volume is.
            feed.cast.say(ears.hear(&chunk.samples, source.rate));
            let samples = Arc::make_mut(&mut chunk.samples);
            volume.apply(self.volumes.of(&chosen.name), 1.0, samples);
            if let Some(monitor) = &monitor {
                monitor.play(&chunk.samples);
            }
            level = loudness(&chunk.samples).max(level - 0.02);
            self.set_level(level);
            chunk.samples = even.out(&chunk.samples).into();
            feed.tape.push_sound(chunk, RATE);
        }
    }
}

/// The loudest sample on a scale where equal steps sound equal: 0 is silent, 1 is as
/// loud as it can go.
pub fn loudness(samples: &[f32]) -> f32 {
    let peak = samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
    (1.0 - 20.0 * peak.log10() / FLOOR_DB).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loudness_runs_from_silent_to_full() {
        assert_eq!(loudness(&[0.0, 0.0]), 0.0);
        assert_eq!(loudness(&[0.1, -1.0]), 1.0);
        assert!((loudness(&[0.0316]) - 0.5).abs() < 0.01); // -30 dB
    }

    #[test]
    fn listening_toggles() {
        let sound = Sound::default();
        assert!(sound.toggle_listening());
        assert!(!sound.toggle_listening());
    }
}
