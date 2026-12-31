//! Puts a clip's sound together from its separate tracks.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{LazyLock, Mutex};

use crate::{ffmpeg, tool};

/// Songs are brought to this loudness (in LUFS), so a volume means the same for each.
const SONG_LOUDNESS: f64 = -16.0;
/// Enough of a song to judge its loudness by.
const LISTEN_SECONDS: &str = "120";
const FADE_SECONDS: f64 = 0.5;

/// Recordings that keep their tracks apart have the game here.
const GAME: usize = 1;
/// And whatever was said over it here, if they are new enough. It belongs with the game, so
/// changing the music never takes it out.
const VOICE: usize = 3;

/// What a clip sounds like.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundPlan {
    /// One track as it is. A video without it is silent.
    Track(usize),
    /// A track, with another one added at this volume.
    WithTrack {
        game: usize,
        music: usize,
        volume: u8,
    },
    /// A track, with a song added that starts when the clip does.
    WithSong {
        game: usize,
        song: PathBuf,
        volume: u8,
    },
}

/// The part of a clip to make sound for. Playing can start partway through.
#[derive(Debug, Clone, Copy)]
pub struct Part {
    pub from_ms: i64,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// What to add to an FFmpeg command whose first input is the video, already cut to the
/// part. The result is labeled `[sound]`.
#[derive(Debug, PartialEq)]
pub struct SoundArgs {
    pub inputs: Vec<String>,
    pub filter: String,
}

impl SoundPlan {
    /// `None` means there is no sound at all.
    pub fn args(&self, video: &Path, part: Part) -> io::Result<Option<SoundArgs>> {
        let tracks = audio_tracks(video)?;
        let level = match self {
            Self::WithSong { song, .. } => song_level_db(song)?,
            _ => 0.0,
        };
        Ok(self.args_for(tracks, level, part))
    }

    fn args_for(&self, tracks: usize, level_db: f64, part: Part) -> Option<SoundArgs> {
        let length = (part.end_ms - part.from_ms) as f64 / 1000.0;
        let track = |number: usize| match number < tracks {
            true if number == GAME && VOICE < tracks => format!(
                "[0:a:{GAME}][0:a:{VOICE}]amix=inputs=2:duration=longest:normalize=0,\
                 alimiter=limit=0.97:level=0:latency=1,\
                 aresample=48000,aformat=channel_layouts=stereo"
            ),
            true => format!("[0:a:{number}]aresample=48000,aformat=channel_layouts=stereo"),
            false => format!("anullsrc=r=48000:cl=stereo,atrim=duration={length:.3}"),
        };
        let mix = |game: usize, music: String| {
            format!(
                "{}[game];{music}[music];[game][music]amix=inputs=2:duration=longest:normalize=0,\
                 alimiter=limit=0.97:level=0:latency=1,atrim=duration={length:.3}[sound]",
                track(game)
            )
        };
        match self {
            Self::Track(number) if *number >= tracks => None,
            Self::Track(number) => Some(SoundArgs {
                inputs: Vec::new(),
                filter: format!("{}[sound]", track(*number)),
            }),
            Self::WithTrack {
                game,
                music,
                volume,
            } => Some(SoundArgs {
                inputs: Vec::new(),
                filter: mix(
                    *game,
                    format!("{},volume={:.4}", track(*music), music_gain(*volume)),
                ),
            }),
            Self::WithSong { game, song, volume } => {
                let skipped = (part.from_ms - part.start_ms) as f64 / 1000.0;
                let mut music = format!(
                    "[1:a:0]aresample=48000,aformat=channel_layouts=stereo,\
                     atrim=start={skipped:.3}:duration={length:.3},asetpts=PTS-STARTPTS,\
                     volume={level_db:.2}dB,alimiter=limit=0.97:level=0:latency=1,\
                     volume={:.4}",
                    music_gain(*volume)
                );
                if skipped == 0.0 {
                    music += &format!(",afade=t=in:d={FADE_SECONDS}");
                }
                let fade_at = (length - FADE_SECONDS).max(0.0);
                music += &format!(",afade=t=out:st={fade_at:.3}:d={FADE_SECONDS}");
                Some(SoundArgs {
                    inputs: vec![
                        "-stream_loop".into(),
                        "-1".into(),
                        "-i".into(),
                        song.to_string_lossy().into(),
                    ],
                    filter: mix(*game, music),
                })
            }
        }
    }
}

/// How much to multiply samples by. Ears are not linear, so half of the samples' size
/// does not sound like half as loud.
pub fn music_gain(volume: u8) -> f32 {
    (f32::from(volume) / 100.0).powf(1.5)
}

/// An FFmpeg that writes a song as 48 kHz stereo samples, brought to the usual loudness.
pub fn song_decoder(song: &Path) -> io::Result<Command> {
    let level = song_level_db(song)?;
    let mut command = ffmpeg();
    command
        .stdin(Stdio::null())
        .arg("-i")
        .arg(song)
        .args(["-map", "0:a:0", "-af"])
        .arg(format!(
            "aresample=48000,aformat=channel_layouts=stereo,volume={level:.2}dB,\
             alimiter=limit=0.97:level=0:latency=1"
        ))
        .args(["-f", "f32le", "-"]);
    Ok(command)
}

/// An FFmpeg that writes the first seconds of a video's sound as 48 kHz stereo samples, just
/// as loud as it is, or silence if it has none. The last bit fades out.
pub fn intro_decoder(video: &Path, seconds: f64) -> Command {
    let fade = 0.4_f64.min(seconds / 4.0);
    let mut command = ffmpeg();
    match audio_tracks(video).unwrap_or(0) {
        0 => command.args(["-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo"]),
        _ => command.arg("-i").arg(video),
    };
    command
        .stdin(Stdio::null())
        .args(["-map", "0:a:0", "-af"])
        .arg(format!(
            "aresample=48000,aformat=channel_layouts=stereo,apad,atrim=duration={seconds:.3},\
             afade=t=out:st={:.3}:d={fade:.3}",
            seconds - fade
        ))
        .args(["-f", "f32le", "-"]);
    command
}

/// How far to turn a song up or down, in decibels. Remembered, since it takes a moment.
fn song_level_db(song: &Path) -> io::Result<f64> {
    static KNOWN: LazyLock<Mutex<HashMap<PathBuf, f64>>> = LazyLock::new(Mutex::default);
    if let Some(level) = KNOWN.lock().unwrap().get(song) {
        return Ok(*level);
    }
    let output = Command::new(tool("ffmpeg"))
        .stdin(Stdio::null())
        .args(["-hide_banner", "-nostats", "-t", LISTEN_SECONDS, "-i"])
        .arg(song)
        .args(["-map", "0:a:0", "-af", "ebur128", "-f", "null", "-"])
        .output()?;
    let text = String::from_utf8_lossy(&output.stderr);
    if !output.status.success() {
        return Err(io::Error::other(format!("cannot play {}", song.display())));
    }
    // A silent song has no loudness to correct.
    let level = read_loudness(&text).map_or(0.0, |found| SONG_LOUDNESS - found);
    let level = level.clamp(-30.0, 20.0);
    KNOWN.lock().unwrap().insert(song.into(), level);
    Ok(level)
}

/// Finds `I: -14.2 LUFS` in the summary at the end.
fn read_loudness(text: &str) -> Option<f64> {
    let summary = &text[text.rfind("Integrated loudness:")?..];
    let value = summary.split("I:").nth(1)?.split_whitespace().next()?;
    value.parse().ok().filter(|loudness| *loudness > -70.0)
}

pub fn song_length_ms(song: &Path) -> io::Result<i64> {
    let output = Command::new(tool("ffprobe"))
        .args(["-v", "error", "-show_entries", "format=duration"])
        .args(["-of", "csv=p=0"])
        .arg(song)
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let seconds: Result<f64, _> = text.trim().parse();
    match seconds {
        Ok(seconds) => Ok((seconds * 1000.0).round() as i64),
        Err(_) => Err(io::Error::other(format!("cannot read {}", song.display()))),
    }
}

/// How many sound tracks a video has.
pub fn audio_tracks(video: &Path) -> io::Result<usize> {
    static KNOWN: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Mutex::default);
    if let Some(count) = KNOWN.lock().unwrap().get(video) {
        return Ok(*count);
    }
    let output = Command::new(tool("ffprobe"))
        .args(["-v", "error", "-select_streams", "a"])
        .args(["-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(video)
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!("cannot read {}", video.display())));
    }
    let count = String::from_utf8_lossy(&output.stdout).lines().count();
    KNOWN.lock().unwrap().insert(video.into(), count);
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PART: Part = Part {
        from_ms: 1000,
        start_ms: 1000,
        end_ms: 3000,
    };

    #[test]
    fn loudness_is_read_from_the_summary() {
        let text = "I: -20.0 LUFS\n Integrated loudness:\n    I:         -14.2 LUFS\n";
        assert_eq!(read_loudness(text), Some(-14.2));
        assert_eq!(read_loudness("Integrated loudness:\n I: -70.0 LUFS"), None);
    }

    #[test]
    fn volumes_get_louder() {
        let gains = [10, 25, 50, 75, 100].map(music_gain);
        assert!(gains.is_sorted() && gains[4] == 1.0 && gains[1] < 0.2);
    }

    #[test]
    fn missing_tracks_are_silent() {
        assert_eq!(SoundPlan::Track(0).args_for(0, 0.0, PART), None);
        let plan = SoundPlan::WithTrack {
            game: 1,
            music: 2,
            volume: 50,
        };
        let args = plan.args_for(1, 0.0, PART).unwrap();
        assert_eq!(args.filter.matches("anullsrc").count(), 2);
    }

    #[test]
    fn the_voice_stays_with_the_game() {
        let filter = |plan: SoundPlan, tracks| plan.args_for(tracks, 0.0, PART).unwrap().filter;
        assert!(filter(SoundPlan::Track(1), 4).contains("[0:a:1][0:a:3]amix"));
        // What was heard has it already.
        assert!(!filter(SoundPlan::Track(0), 4).contains("0:a:3"));
        let louder = SoundPlan::WithTrack {
            game: 1,
            music: 2,
            volume: 100,
        };
        assert!(filter(louder, 4).contains("[0:a:1][0:a:3]amix"));
        // From before there were voices.
        assert!(!filter(SoundPlan::Track(1), 3).contains("0:a:3"));
    }

    #[test]
    fn a_song_carries_on_when_playing_starts_partway() {
        let plan = SoundPlan::WithSong {
            game: 0,
            song: "a.mp3".into(),
            volume: 25,
        };
        let start = plan.args_for(1, 0.0, PART).unwrap().filter;
        assert!(start.contains("start=0.000") && start.contains("t=in"));
        let later = Part {
            from_ms: 2500,
            ..PART
        };
        let later = plan.args_for(1, 0.0, later).unwrap().filter;
        assert!(later.contains("start=1.500") && !later.contains("t=in"));
    }
}
