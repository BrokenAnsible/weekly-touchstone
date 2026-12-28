//! Finding and running FFmpeg.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};

/// How to turn video into H.264.
#[derive(Debug, Clone, PartialEq)]
pub enum Encoder {
    /// NVIDIA cards.
    Nvenc,
    /// AMD and Intel graphics on Linux, through this device.
    Vaapi(PathBuf),
    /// No graphics card needed, but uses the processor.
    X264,
}

impl Encoder {
    /// Finds the first encoder that really works, by trying each one.
    pub fn detect() -> io::Result<Self> {
        let mut choices = vec![Self::Nvenc];
        choices.extend(render_devices().into_iter().map(Self::Vaapi));
        choices.push(Self::X264);

        let mut last_error = None;
        for encoder in choices {
            match encoder.test() {
                Ok(()) => return Ok(encoder),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| io::Error::other("no H.264 encoder works")))
    }

    fn test(&self) -> io::Result<()> {
        let mut command = ffmpeg();
        command.args(self.device_args());
        command.args(["-f", "lavfi", "-i", "color=size=640x360:rate=30"]);
        command.args(["-frames:v", "5"]);
        command.args(self.output_args("null", 30));
        command.args(["-f", "null", "-"]);
        Running::start(command.stdin(Stdio::null()))?.wait()
    }

    /// Goes before the input.
    pub fn device_args(&self) -> Vec<String> {
        match self {
            Self::Vaapi(device) => {
                vec!["-vaapi_device".into(), device.to_string_lossy().into()]
            }
            _ => Vec::new(),
        }
    }

    /// Goes before the output file. `filter` runs before encoding.
    pub fn output_args(&self, filter: &str, keyframe_every: u32) -> Vec<String> {
        let (format, codec): (&str, &[&str]) = match self {
            Self::Nvenc => (
                "format=yuv420p",
                &[
                    "h264_nvenc",
                    "-preset",
                    "p5",
                    "-rc",
                    "vbr",
                    "-cq",
                    "19",
                    "-b:v",
                    "0",
                ],
            ),
            Self::Vaapi(_) => ("format=nv12,hwupload", &["h264_vaapi", "-qp", "20"]),
            Self::X264 => (
                "format=yuv420p",
                &["libx264", "-preset", "veryfast", "-crf", "18"],
            ),
        };
        let mut args = vec!["-vf".into(), format!("{filter},{format}"), "-c:v".into()];
        args.extend(codec.iter().map(|arg| arg.to_string()));
        args.extend(["-g".into(), keyframe_every.to_string()]);
        args
    }

    pub fn name(&self) -> &'static str {
        match self {
            Self::Nvenc => "NVENC",
            Self::Vaapi(_) => "VAAPI",
            Self::X264 => "x264",
        }
    }
}

fn render_devices() -> Vec<PathBuf> {
    let mut devices: Vec<PathBuf> = fs::read_dir("/dev/dri")
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.to_string_lossy().contains("renderD"))
        .collect();
    devices.sort();
    devices
}

/// FFmpeg, set to report only errors and to replace its own output.
pub fn ffmpeg() -> Command {
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "error", "-nostats", "-y"]);
    command
}

/// A running FFmpeg whose error messages are being collected.
pub struct Running {
    pub child: Child,
    errors: Option<JoinHandle<String>>,
}

impl Running {
    pub fn start(command: &mut Command) -> io::Result<Self> {
        let mut child = command
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| match error.kind() {
                io::ErrorKind::NotFound => io::Error::new(error.kind(), "FFmpeg is not installed"),
                _ => error,
            })?;
        let mut stderr = child.stderr.take();
        let errors = thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(stderr) = &mut stderr {
                let _ = stderr.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).trim().to_string()
        });
        Ok(Self {
            child,
            errors: Some(errors),
        })
    }

    /// Whether it has ended, without waiting.
    pub fn has_ended(&mut self) -> io::Result<bool> {
        Ok(self.child.try_wait()?.is_some())
    }

    /// Waits for the end, and turns a failure into FFmpeg's last error message.
    pub fn wait(&mut self) -> io::Result<()> {
        let status = self.child.wait()?;
        let errors = self.errors.take().and_then(|thread| thread.join().ok());
        if status.success() {
            return Ok(());
        }
        let errors = errors.unwrap_or_default();
        let last = errors.lines().last().unwrap_or("no error message");
        Err(io::Error::other(format!("FFmpeg failed: {last}")))
    }
}

/// How long a video really is, in milliseconds. Works on files cut off by a crash.
pub fn video_duration_ms(path: &Path) -> io::Result<i64> {
    let output = Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "packet=pts_time,duration_time"])
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let end = text.lines().filter_map(packet_end).max_by(f64::total_cmp);
    end.map(|seconds| (seconds * 1000.0).round() as i64)
        .ok_or_else(|| io::Error::other(format!("no video in {}", path.display())))
}

fn packet_end(line: &str) -> Option<f64> {
    let mut fields = line.split(',');
    let start: f64 = fields.next()?.parse().ok()?;
    let length: f64 = fields.next().and_then(|f| f.parse().ok()).unwrap_or(0.0);
    Some(start + length)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_ends() {
        assert_eq!(packet_end("1.500000,0.500000"), Some(2.0));
        assert_eq!(packet_end("1.500000,N/A"), Some(1.5));
        assert_eq!(packet_end("N/A,0.5"), None);
    }

    #[test]
    fn some_encoder_works() {
        Encoder::detect().unwrap();
    }
}
