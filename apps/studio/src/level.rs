//! How loud each source is. What this makes of the sound is what you hear and what is
//! recorded.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use touchstone_media::music_gain;

/// Percent. Over 100 is for sources that come in too quiet.
const STEPS: [u8; 8] = [0, 10, 25, 50, 75, 100, 150, 200];
const USUAL: u8 = 100;
/// A sudden change would click, so take this long to go from silent to full.
const FADE_SECONDS: f32 = 0.05;
/// How loud a source that was made louder can get.
const CEILING: f32 = 0.97;
/// How long it takes to come back after a loud moment.
const RECOVER_SECONDS: f32 = 0.3;

/// The volume of every source, by name. Clones share it.
#[derive(Clone, Default)]
pub struct Volumes(Arc<Mutex<HashMap<String, u8>>>);

impl Volumes {
    pub fn of(&self, source: &str) -> u8 {
        *self.0.lock().unwrap().get(source).unwrap_or(&USUAL)
    }

    /// Goes one step up or down. Returns the new volume, or nothing if it was at the end.
    pub fn step(&self, source: &str, louder: bool) -> Option<u8> {
        let now = self.of(source);
        let next = match louder {
            true => STEPS.into_iter().find(|step| *step > now),
            false => STEPS.into_iter().rev().find(|step| *step < now),
        }?;
        self.0.lock().unwrap().insert(source.into(), next);
        Some(next)
    }

    /// Brings back what was chosen before, except where something was chosen since.
    pub fn remember(&self, before: HashMap<String, u8>) {
        let mut volumes = self.0.lock().unwrap();
        for (source, volume) in before {
            volumes.entry(source).or_insert(volume.min(200));
        }
    }
}

/// Changes the loudness of stereo sound, without clicks and without going over the top.
pub struct Level {
    gain: f32,
    /// How far loud moments are held down. 1 is not at all.
    held: f32,
    fade: f32,
    recover: f32,
}

impl Level {
    pub fn new(volume: u8, rate: u32) -> Self {
        Self {
            gain: music_gain(volume),
            held: 1.0,
            fade: 1.0 / (FADE_SECONDS * rate as f32),
            recover: 1.0 / (RECOVER_SECONDS * rate as f32),
        }
    }

    /// `share` is how much of it should be heard, from 0 to 1.
    pub fn apply(&mut self, volume: u8, share: f32, samples: &mut [f32]) {
        let goal = music_gain(volume) * share;
        for frame in samples.as_chunks_mut::<2>().0 {
            self.gain += (goal - self.gain).clamp(-self.fade, self.fade);
            // As it came in, down to the last bit.
            if self.gain == 1.0 && self.held == 1.0 {
                continue;
            }
            // Only making it louder can push it over the top.
            self.held = (self.held + self.recover).min(1.0);
            let peak = frame[0].abs().max(frame[1].abs()) * self.gain;
            if self.gain > 1.0 && peak * self.held > CEILING {
                self.held = CEILING / peak;
            }
            for sample in frame {
                *sample *= self.gain * self.held;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(loud: f32) -> Vec<f32> {
        let wave = (0..48_000).map(|n| loud * (n as f32 * 0.06).sin());
        wave.flat_map(|sample| [sample, sample]).collect()
    }

    fn peak(samples: &[f32]) -> f32 {
        samples.iter().fold(0.0, |peak, s| peak.max(s.abs()))
    }

    #[test]
    fn each_source_has_its_own_volume() {
        let volumes = Volumes::default();
        assert_eq!(volumes.step("GameCube", false), Some(75));
        assert_eq!((volumes.of("GameCube"), volumes.of("PS4")), (75, 100));
        assert_eq!(volumes.step("PS4", true), Some(150));
        assert_eq!(volumes.step("PS4", true), Some(200));
        assert_eq!(volumes.step("PS4", true), None);

        let before = [("GameCube".into(), 10), ("Wii".into(), 0)];
        volumes.remember(before.into());
        assert_eq!((volumes.of("GameCube"), volumes.of("Wii")), (75, 0));
        assert_eq!(volumes.step("Wii", false), None);
    }

    #[test]
    fn the_usual_volume_changes_nothing() {
        let before = tone(1.0);
        let mut after = before.clone();
        Level::new(100, 48_000).apply(100, 1.0, &mut after);
        assert_eq!(before, after);
    }

    #[test]
    fn a_change_is_smooth_and_gets_there() {
        let mut level = Level::new(100, 48_000);
        let mut steady = vec![0.5; 48_000];
        level.apply(0, 1.0, &mut steady);
        let jump = steady.as_chunks::<2>().0.windows(2);
        let jump = jump.map(|pair| (pair[0][0] - pair[1][0]).abs());
        assert!(jump.fold(0.0, f32::max) < 0.001);
        assert_eq!(steady.last(), Some(&0.0));
        // And back to exactly what comes in.
        level.apply(100, 1.0, &mut vec![0.5; 48_000]);
        let mut after = tone(0.3);
        level.apply(100, 1.0, &mut after);
        assert_eq!(after, tone(0.3));
    }

    #[test]
    fn louder_never_goes_over_the_top() {
        let mut quiet = tone(0.1);
        Level::new(200, 48_000).apply(200, 1.0, &mut quiet);
        assert!((peak(&quiet) - 0.283).abs() < 0.01, "{}", peak(&quiet));
        let mut loud = tone(0.9);
        Level::new(200, 48_000).apply(200, 1.0, &mut loud);
        assert!(peak(&loud) <= 0.9701, "{}", peak(&loud));
    }
}
