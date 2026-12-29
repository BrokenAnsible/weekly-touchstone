//! Lines sound up with the clock that times the video.
//!
//! A sound card has its own clock, which runs a little fast or slow. Over a long
//! recording that adds up to sound you can see is late. So the sound is stretched or
//! squeezed by a few samples at a time, far too little to hear.

/// Beyond this the sound has a hole or a jump, which stretching should not hide.
const JUMP_SECONDS: f64 = 0.1;
/// Single timestamps are shaky, so go by their average over about this long.
const SMOOTH_SECONDS: f64 = 1.0;
/// How quickly to close a gap.
const CORRECT_SECONDS: f64 = 5.0;

pub struct Timeline {
    channels: usize,
    rate: f64,
    /// Frames written so far. A frame is one sample for each channel.
    written: u64,
    started: bool,
    /// Average gap between where sound belongs and where it would land, in frames.
    gap: f64,
    /// Part of a frame still to be corrected.
    carry: f64,
}

impl Timeline {
    pub fn new(rate: u32, channels: usize) -> Self {
        Self {
            channels,
            rate: f64::from(rate),
            written: 0,
            started: false,
            gap: 0.0,
            carry: 0.0,
        }
    }

    /// Adds sound first heard `at` seconds into the recording, which may be just before it.
    pub fn place(&mut self, at: f64, samples: &[f32], out: &mut Vec<f32>) {
        let mut samples = samples;
        let gap = at * self.rate - self.written as f64;
        if !self.started || gap.abs() > JUMP_SECONDS * self.rate {
            if gap > 0.0 {
                self.silence(gap.round() as u64, out);
            } else {
                let skip = (-gap).round() as usize * self.channels;
                samples = &samples[skip.min(samples.len())..];
            }
            self.gap = 0.0;
            self.carry = 0.0;
            // Sound from entirely before the start leaves nothing to line up yet.
            self.started = self.started || !samples.is_empty();
            self.write(samples, 0, out);
            return;
        }

        let seconds = (samples.len() / self.channels) as f64 / self.rate;
        self.gap += (gap - self.gap) * (seconds / SMOOTH_SECONDS).min(1.0);
        self.carry += self.gap * (seconds / CORRECT_SECONDS).min(1.0);
        let extra = self.carry.trunc();
        self.carry -= extra;
        self.write(samples, extra as i64, out);
    }

    /// Fills with silence up to `at` seconds, if the sound has not got that far.
    pub fn pad_to(&mut self, at: f64, out: &mut Vec<f32>) {
        let missing = at * self.rate - self.written as f64;
        if missing > 0.0 {
            self.silence(missing.round() as u64, out);
        }
    }

    fn silence(&mut self, frames: u64, out: &mut Vec<f32>) {
        out.resize(out.len() + frames as usize * self.channels, 0.0);
        self.written += frames;
    }

    /// Writes the samples, spread over `extra` more (or fewer) frames than they came in.
    fn write(&mut self, samples: &[f32], extra: i64, out: &mut Vec<f32>) {
        let channels = self.channels;
        let frames = samples.len() / channels;
        let target = (frames as i64 + extra).max(0) as usize;
        self.written += target as u64;
        if extra == 0 || frames == 0 || target == 0 {
            out.extend_from_slice(&samples[..target.min(frames) * channels]);
            return;
        }
        let step = frames as f64 / target as f64;
        for n in 0..target {
            let position = n as f64 * step;
            let first = (position as usize).min(frames - 1);
            let second = (first + 1).min(frames - 1);
            let blend = (position - first as f64) as f32;
            for side in 0..channels {
                let (a, b) = (
                    samples[first * channels + side],
                    samples[second * channels + side],
                );
                out.push(a + (b - a) * blend);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_start_is_trimmed_and_holes_are_silent() {
        let mut timeline = Timeline::new(10, 2);
        let mut out = Vec::new();
        // Heard from 0.2 seconds before the start, so two frames go.
        timeline.place(-0.2, &[1.0, 1.0, 2.0, 2.0, 3.0, 3.0], &mut out);
        assert_eq!(out, [3.0, 3.0]);
        timeline.place(0.3, &[4.0, 4.0], &mut out);
        assert_eq!(out, [3.0, 3.0, 0.0, 0.0, 0.0, 0.0, 4.0, 4.0]);
        timeline.pad_to(0.5, &mut out);
        assert_eq!(out.len(), 10);
    }

    /// Two hours on a sound card that runs 0.02% fast or slow, with jittery timestamps.
    /// Left alone, that would end up about 1.4 seconds out.
    #[test]
    fn a_drifting_sound_card_stays_in_sync() {
        for real_rate in [47_990.4, 48_009.6] {
            let mut timeline = Timeline::new(48_000, 2);
            let chunk = [0.0; 1024];
            let mut out = Vec::new();
            let mut worst: f64 = 0.0;
            let mut heard: f64 = 0.0;
            while heard < 7200.0 {
                let jitter = (heard * 7919.0).sin() * 0.004;
                timeline.place(heard + jitter, &chunk, &mut out);
                out.clear();
                heard += 512.0 / real_rate;
                if heard > 30.0 {
                    let written = timeline.written as f64 / 48_000.0;
                    worst = worst.max((written - heard).abs());
                }
            }
            assert!(worst < 0.01, "was {:.1} ms out", worst * 1000.0);
        }
    }
}
