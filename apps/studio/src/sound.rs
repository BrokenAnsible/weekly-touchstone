//! Reads sound on its own thread: to the recording, the meter and the speakers.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_capture::Source;
use touchstone_character::Ears;
use touchstone_core::Kind;

use crate::feed::Feed;
use crate::level::{Level, Volumes};
use crate::news::News;
use crate::selector::Selector;

const RETRY_EVERY: Duration = Duration::from_secs(3);
/// A working input sends something, even in a silent room. After this long with nothing,
/// it is gone, though not every system says so.
const GONE_AFTER: Duration = Duration::from_secs(3);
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
        // A webcam comes with your voice, which a character on top of it can use.
        let mut ears = (chosen.kind == Kind::Webcam).then(Ears::default);
        let mut last_heard = Instant::now();
        loop {
            let chunk = source.next_chunk(Duration::from_millis(200))?;
            if selector.current() != place {
                return Ok(());
            }

            if !self.is_listening() || self.hushed.load(Ordering::Relaxed) {
                monitor = None;
            } else if monitor.is_none() {
                match source.monitor() {
                    Ok(opened) => monitor = Some(opened),
                    Err(error) => {
                        self.listening.store(false, Ordering::Relaxed);
                        news.say(format!("Cannot listen: {error}"));
                    }
                }
            }

            let Some(mut chunk) = chunk else {
                self.set_level(0.0);
                if last_heard.elapsed() > GONE_AFTER {
                    return Err(io::Error::other("the sound input stopped"));
                }
                continue;
            };
            last_heard = Instant::now();
            if let Some(ears) = &mut ears {
                let voice = ears.hear(&chunk.samples, source.rate);
                // Behind the curtain nobody hears it, so nobody should see it either.
                feed.cast
                    .say(if feed.curtain.is_down() { 0.0 } else { voice });
            }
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
