//! Notices when someone is talking.

/// A voice stands out this much from the noise in the room.
const ABOVE_NOISE_DB: f32 = 10.0;
/// Quieter than this is never talking.
const QUIETEST_DB: f32 = -50.0;
/// Louder than this is never only noise.
const NOISIEST_DB: f32 = -32.0;
/// How fast the idea of what is noise goes up. It goes down much faster.
const GET_USED_TO_DB: f32 = 1.5;
/// A click is shorter than this.
const START_SECONDS: f32 = 0.03;
/// People pause between words.
const STOP_SECONDS: f32 = 0.3;

pub struct Ears {
    noise_db: f32,
    loud_for: f32,
    quiet_for: f32,
    talking: bool,
}

impl Default for Ears {
    fn default() -> Self {
        Self {
            noise_db: QUIETEST_DB,
            loud_for: 0.0,
            quiet_for: 0.0,
            talking: false,
        }
    }
}

impl Ears {
    /// Listens to a bit of stereo sound. Returns how loud the voice is, from 0 to 1, where 0
    /// is not talking.
    pub fn hear(&mut self, samples: &[f32], rate: u32) -> f32 {
        if samples.is_empty() {
            return 0.0;
        }
        let seconds = samples.len() as f32 / 2.0 / rate as f32;
        let power = samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32;
        let loud_db = 10.0 * power.max(1e-10).log10();

        if loud_db < self.noise_db {
            self.noise_db += (loud_db - self.noise_db) * (seconds * 10.0).min(1.0);
        } else {
            self.noise_db += GET_USED_TO_DB * seconds;
        }
        self.noise_db = self.noise_db.clamp(-80.0, NOISIEST_DB - ABOVE_NOISE_DB);

        let line = (self.noise_db + ABOVE_NOISE_DB).max(QUIETEST_DB);
        if loud_db > line {
            self.loud_for += seconds;
            self.quiet_for = 0.0;
        } else {
            self.loud_for = 0.0;
            self.quiet_for += seconds;
        }
        if self.loud_for >= START_SECONDS {
            self.talking = true;
        } else if self.quiet_for >= STOP_SECONDS {
            self.talking = false;
        }
        match self.talking {
            true => ((loud_db - line) / 30.0).clamp(0.05, 1.0),
            false => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;

    /// Feeds it sound in 10 ms pieces, and returns for how much of the time it heard talking.
    fn share(ears: &mut Ears, level: f32, seconds: f32) -> f32 {
        let count = (seconds * 100.0) as usize;
        let piece: Vec<f32> = (0..960).map(|n| level * (n as f32 * 0.1).sin()).collect();
        let heard = (0..count).filter(|_| ears.hear(&piece, RATE) > 0.0).count();
        heard as f32 / count as f32
    }

    #[test]
    fn talking_starts_at_once_and_bridges_pauses() {
        let mut ears = Ears::default();
        assert_eq!(share(&mut ears, 0.001, 2.0), 0.0);
        assert!(share(&mut ears, 0.1, 1.0) > 0.95);
        // Between two words.
        assert_eq!(share(&mut ears, 0.001, 0.2), 1.0);
        assert!(share(&mut ears, 0.1, 1.0) > 0.99);
        let after = share(&mut ears, 0.001, 1.0);
        assert!((0.2..0.4).contains(&after), "{after}");
    }

    #[test]
    fn a_fan_is_not_talking_but_a_voice_over_it_is() {
        let mut ears = Ears::default();
        share(&mut ears, 0.012, 20.0);
        assert_eq!(share(&mut ears, 0.012, 5.0), 0.0);
        assert!(share(&mut ears, 0.12, 1.0) > 0.95);
    }

    #[test]
    fn a_long_speech_does_not_become_noise() {
        let mut ears = Ears::default();
        share(&mut ears, 0.001, 1.0);
        assert!(share(&mut ears, 0.08, 120.0) > 0.99);
    }

    #[test]
    fn a_click_is_not_a_word() {
        let mut ears = Ears::default();
        share(&mut ears, 0.0005, 1.0);
        assert_eq!(share(&mut ears, 0.5, 0.02), 0.0);
    }
}
