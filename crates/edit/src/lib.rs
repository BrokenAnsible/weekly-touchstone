//! Cuts clips out of recordings. The recording itself is never changed.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use touchstone_media::{Encoder, Running, ffmpeg};

pub struct ClipExport {
    pub source: PathBuf,
    pub output: PathBuf,
    pub start_ms: i64,
    pub end_ms: i64,
}

impl ClipExport {
    /// Encodes the clip again so it starts on exactly the marked frame.
    ///
    /// `tick` runs a few times a second. If it fails, the export is abandoned.
    pub fn run(&self, encoder: &Encoder, tick: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        let partial = self.partial();
        let mut command = ffmpeg();
        command
            .stdin(Stdio::null())
            .args(encoder.device_args())
            .args(["-ss", &seconds(self.start_ms)])
            .arg("-i")
            .arg(&self.source)
            .args(["-t", &seconds(self.end_ms - self.start_ms)])
            // The question mark allows for recordings without sound.
            .args([
                "-map", "0:v:0", "-map", "0:a:0?", "-c:a", "aac", "-b:a", "192k",
            ])
            .args(encoder.output_args("null", 60))
            .args(["-movflags", "+faststart"])
            .arg(&partial);
        self.finish(&mut command, tick)
    }

    /// Turns the whole source into the output. The picture is copied as it is, so
    /// this is quick and loses nothing.
    pub fn repackage(&self, tick: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        let mut command = ffmpeg();
        command
            .stdin(Stdio::null())
            .arg("-i")
            .arg(&self.source)
            .args(["-map", "0:v:0", "-map", "0:a:0?", "-c:v", "copy"])
            .args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"])
            .arg(self.partial());
        self.finish(&mut command, tick)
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
}
