//! Cuts clips out of recordings. The recording itself is never changed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use touchstone_media::{Encoder, Part, Running, SoundPlan, ffmpeg};

pub struct ClipExport {
    pub source: PathBuf,
    pub output: PathBuf,
    pub start_ms: i64,
    pub end_ms: i64,
    pub sound: SoundPlan,
}

impl ClipExport {
    /// Encodes the clip again so it starts on exactly the marked frame.
    ///
    /// `tick` runs a few times a second. If it fails, the export is abandoned.
    pub fn run(&self, encoder: &Encoder, tick: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        let mut command = ffmpeg();
        command
            .stdin(Stdio::null())
            .args(encoder.device_args())
            .args(["-ss", &seconds(self.start_ms)])
            .args(["-t", &seconds(self.end_ms - self.start_ms)])
            .arg("-i")
            .arg(&self.source);
        self.add_sound(&mut command)?;
        command.args(encoder.output_args("null", 60));
        self.finish(&mut command, tick)
    }

    /// Turns the whole source into the output. The picture is copied as it is, so
    /// this is quick and loses nothing.
    pub fn repackage(&self, tick: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        let mut command = ffmpeg();
        command.stdin(Stdio::null()).arg("-i").arg(&self.source);
        self.add_sound(&mut command)?;
        command.args(["-c:v", "copy"]);
        self.finish(&mut command, tick)
    }

    fn add_sound(&self, command: &mut Command) -> io::Result<()> {
        let part = Part {
            from_ms: self.start_ms,
            start_ms: self.start_ms,
            end_ms: self.end_ms,
        };
        let sound = self.sound.args(&self.source, part)?;
        if let Some(sound) = &sound {
            command
                .args(&sound.inputs)
                .args(["-filter_complex", &sound.filter]);
        }
        command.args(["-map", "0:v:0"]);
        if sound.is_some() {
            command.args(["-map", "[sound]", "-c:a", "aac", "-b:a", "192k"]);
        }
        Ok(())
    }

    /// Work under another name, so a half-written clip never looks finished.
    fn partial(&self) -> PathBuf {
        self.output.with_extension("partial.mp4")
    }

    fn finish(
        &self,
        command: &mut Command,
        mut tick: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let partial = self.partial();
        command.args(["-movflags", "+faststart"]).arg(&partial);
        let mut running = Running::start(command)?;
        while !running.has_ended()? {
            if let Err(error) = tick() {
                let _ = running.child.kill();
                let _ = running.child.wait();
                remove(&partial);
                return Err(error);
            }
            thread::sleep(Duration::from_millis(100));
        }
        if let Err(error) = running.wait() {
            remove(&partial);
            return Err(error);
        }
        fs::rename(&partial, &self.output)
    }
}

/// Saves the picture at this moment of a video as a PNG.
pub fn save_frame(video: &Path, at_ms: i64, output: &Path) -> io::Result<()> {
    if let Some(folder) = output.parent() {
        fs::create_dir_all(folder)?;
    }
    let partial = output.with_extension("partial.png");
    let mut command = ffmpeg();
    command
        .stdin(Stdio::null())
        .args(["-ss", &seconds(at_ms)])
        .arg("-i")
        .arg(video)
        .args(["-frames:v", "1", "-update", "1"])
        .arg(&partial);
    Running::start(&mut command)?.wait()?;
    // Past the end there is no picture, and FFmpeg does not mind.
    fs::rename(&partial, output)
}

fn remove(path: &Path) {
    let _ = fs::remove_file(path);
}

fn seconds(ms: i64) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use touchstone_media::video_duration_ms;

    #[test]
    fn exports_the_marked_length() {
        let dir = std::env::temp_dir().join(format!("touchstone-edit-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("recording.mkv");
        let mut make = ffmpeg();
        make.args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=4",
        ])
        .args(["-f", "lavfi", "-i", "sine=duration=4", "-c:a", "flac"])
        .args(Encoder::X264.output_args("null", 30))
        .arg(&source);
        Running::start(&mut make).unwrap().wait().unwrap();

        let whole = ClipExport {
            source: source.clone(),
            output: dir.join("whole.mp4"),
            start_ms: 0,
            end_ms: 4000,
            sound: SoundPlan::Track(0),
        };
        whole.repackage(|| Ok(())).unwrap();
        let whole_length = video_duration_ms(&whole.output).unwrap();
        fs::remove_file(&whole.output).unwrap();
        assert!((whole_length - 4000).abs() <= 34, "got {whole_length} ms");

        let export = ClipExport {
            source,
            output: dir.join("clip-01.mp4"),
            start_ms: 1500,
            end_ms: 3000,
            sound: SoundPlan::Track(0),
        };
        export.run(&Encoder::X264, || Ok(())).unwrap();
        let length = video_duration_ms(&export.output).unwrap();
        let probe = Command::new(touchstone_media::tool("ffprobe"))
            .args(["-v", "error", "-select_streams", "a"])
            .args(["-show_entries", "stream=codec_name", "-of", "csv=p=0"])
            .arg(&export.output)
            .output()
            .unwrap();
        let files = fs::read_dir(&dir).unwrap().count();
        fs::remove_dir_all(&dir).unwrap();

        assert!((length - 1500).abs() <= 34, "got {length} ms");
        assert_eq!(
            probe.stdout.trim_ascii(),
            b"aac",
            "the clip should have sound"
        );
        assert_eq!(files, 2, "the partial file should be gone");
    }

    /// How loud each quarter second is, in hundredths.
    fn levels(path: &Path) -> Vec<u32> {
        let output = Command::new(touchstone_media::tool("ffmpeg"))
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-f", "f32le", "-ac", "1", "-ar", "48000", "-"])
            .output()
            .unwrap();
        let samples = touchstone_media::samples(output.stdout);
        let parts = samples.as_chunks::<12_000>().0.iter();
        parts
            .map(|part| (part.iter().fold(0.0_f32, |m, s| m.max(s.abs())) * 100.0) as u32)
            .collect()
    }

    #[test]
    fn a_song_can_be_added_to_a_silent_clip() {
        let dir = std::env::temp_dir().join(format!("touchstone-song-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (source, song) = (dir.join("clip.mkv"), dir.join("it's a \"song\", ok.wav"));
        let mut make = ffmpeg();
        make.args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x180:rate=30:duration=4",
        ])
        .args(Encoder::X264.output_args("null", 30))
        .arg(&source);
        Running::start(&mut make).unwrap().wait().unwrap();
        // Quiet, and shorter than the clip.
        let mut make = ffmpeg();
        make.args(["-f", "lavfi", "-i", "sine=duration=1,volume=0.3"])
            .arg(&song);
        Running::start(&mut make).unwrap().wait().unwrap();

        let make = |volume, name: &str| {
            let export = ClipExport {
                source: source.clone(),
                output: dir.join(name),
                start_ms: 500,
                end_ms: 3500,
                sound: SoundPlan::WithSong {
                    game: 0,
                    song: song.clone(),
                    volume,
                },
            };
            export.run(&Encoder::X264, || Ok(())).unwrap();
            (
                levels(&export.output),
                video_duration_ms(&export.output).unwrap(),
            )
        };
        let (loud, length) = make(100, "loud.mp4");
        let (quiet, _) = make(10, "quiet.mp4");
        fs::remove_dir_all(&dir).unwrap();

        assert!((length - 3000).abs() <= 34, "got {length} ms");
        // It repeats to the end, and fades there.
        assert!(loud[9] > 10 && loud[9].abs_diff(loud[4]) <= 2, "{loud:?}");
        assert!(loud[11] < loud[9] && loud[0] < loud[4], "{loud:?}");
        assert!(quiet[5] * 10 < loud[5], "{quiet:?} {loud:?}");
    }

    #[test]
    fn saves_the_picture_at_a_moment() {
        let folder = std::env::temp_dir().join(format!("touchstone-frame-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let video = folder.join("v.mkv");
        // Black for a second, and white after that.
        let input = "color=white:size=32x32:rate=30:duration=2,drawbox=t=fill:enable='lt(t,1)'";
        let mut make = ffmpeg();
        make.args(["-f", "lavfi", "-i", input, "-c:v", "ffv1"])
            .arg(&video);
        Running::start(&mut make).unwrap().wait().unwrap();
        let bytes = |at_ms| {
            let picture = folder.join(format!("{at_ms}.png"));
            save_frame(&video, at_ms, &picture).unwrap();
            fs::read(picture).unwrap()
        };
        assert!(bytes(0).starts_with(b"\x89PNG") && bytes(0) != bytes(1500));
        assert_eq!(bytes(1000), bytes(1500));
        assert!(save_frame(&video, 9000, &folder.join("late.png")).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
