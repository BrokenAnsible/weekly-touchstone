//! Finding, installing and running FFmpeg.

mod decoder;
pub mod install;
mod sound;

pub use decoder::{Decoder, samples};
pub use sound::{
    Part, SoundArgs, SoundPlan, audio_tracks, intro_decoder, music_gain, song_decoder,
    song_length_ms,
};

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
        Self::first_working(Self::all())
    }

    /// Every encoder this computer might have, best first.
    pub fn all() -> Vec<Self> {
        let mut choices = vec![Self::Nvenc];
        choices.extend(render_devices().into_iter().map(Self::Vaapi));
        choices.push(Self::X264);
        choices
    }

    pub fn first_working(choices: Vec<Self>) -> io::Result<Self> {
        let mut last_error = None;
        for encoder in choices {
            match encoder.test() {
                Ok(()) => return Ok(encoder),
                Err(error) => last_error = Some(error),
            }
        }
        Err(last_error.unwrap_or_else(|| io::Error::other("this computer does not have it")))
    }

    /// Encodes a few frames to nowhere.
    pub fn test(&self) -> io::Result<()> {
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

    /// The same for a live stream, which has to stay at one size all the time.
    pub fn live_args(&self, filter: &str, keyframe_every: u32, kbps: u32) -> Vec<String> {
        let (format, codec): (&str, &[&str]) = match self {
            Self::Nvenc => (
                "format=yuv420p",
                &[
                    "h264_nvenc",
                    "-preset",
                    "p5",
                    "-rc",
                    "cbr",
                    "-bf",
                    "2",
                    // Also when the picture is black, or services think something is wrong.
                    "-cbr_padding",
                    "1",
                    "-strict_gop",
                    "1",
                ],
            ),
            Self::Vaapi(_) => ("format=nv12,hwupload", &["h264_vaapi", "-rc_mode", "CBR"]),
            Self::X264 => (
                "format=yuv420p",
                &[
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-x264-params",
                    "nal-hrd=cbr",
                    "-bf",
                    "2",
                ],
            ),
        };
        let mut args = vec!["-vf".into(), format!("{filter},{format}"), "-c:v".into()];
        args.extend(codec.iter().map(|arg| arg.to_string()));
        args.extend(["-g".into(), keyframe_every.to_string()]);
        for (name, size) in [("-b:v", kbps), ("-maxrate", kbps), ("-bufsize", kbps)] {
            args.extend([name.into(), format!("{size}k")]);
        }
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

/// Where to find `ffmpeg` or `ffprobe`. Our own copy comes first, so every computer can
/// run the version we tested, and then whatever the system has.
pub fn tool(name: &str) -> PathBuf {
    find_tool(name, &bundled_folders()).unwrap_or_else(|| name.into())
}

/// An `ffmpeg` folder beside the app, or in the app's data folder.
fn bundled_folders() -> Vec<PathBuf> {
    let beside_app = std::env::current_exe()
        .ok()
        .and_then(|app| Some(app.parent()?.join("ffmpeg")));
    beside_app.into_iter().chain(install::folder()).collect()
}

fn find_tool(name: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    folders
        .iter()
        .map(|folder| folder.join(&file))
        .find(|path| path.is_file())
}

/// FFmpeg, set to report only errors and to replace its own output.
pub fn ffmpeg() -> Command {
    let mut command = Command::new(tool("ffmpeg"));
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
                io::ErrorKind::NotFound => io::Error::new(
                    error.kind(),
                    "FFmpeg is missing. Run `touchstone setup` to get it",
                ),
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

    /// Waits for the end, and turns a failure into FFmpeg's error message.
    pub fn wait(&mut self) -> io::Result<()> {
        let status = self.child.wait()?;
        let errors = self.errors.take().and_then(|thread| thread.join().ok());
        if status.success() {
            return Ok(());
        }
        let errors = errors.unwrap_or_default();
        // The first line has the cause. Later ones only say what failed because of it.
        let cause = errors.lines().next().unwrap_or("no error message");
        Err(io::Error::other(format!("FFmpeg failed: {cause}")))
    }
}

/// The first line of `ffmpeg -version`.
pub fn version() -> io::Result<String> {
    let output = Command::new(tool("ffmpeg")).arg("-version").output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text.lines().next().unwrap_or_default().to_string())
}

/// How long a video really is, in milliseconds. Works on files cut off by a crash.
pub fn video_duration_ms(path: &Path) -> io::Result<i64> {
    let output = Command::new(tool("ffprobe"))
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

/// How many pictures per second a video has.
pub fn video_fps(path: &Path) -> io::Result<f64> {
    let output = Command::new(tool("ffprobe"))
        .args(["-v", "error", "-select_streams", "v:0"])
        .args(["-show_entries", "stream=avg_frame_rate"])
        .args(["-of", "csv=p=0"])
        .arg(path)
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let rate = text.trim().split_once('/').and_then(|(count, seconds)| {
        Some(count.parse::<f64>().ok()? / seconds.parse::<f64>().ok()?)
    });
    rate.filter(|rate| rate.is_finite() && *rate > 0.0)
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
    fn our_own_copy_is_found_if_there_is_one() {
        let dir = std::env::temp_dir().join(format!("touchstone-tool-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("ffmpeg{}", std::env::consts::EXE_SUFFIX));
        fs::write(&file, "").unwrap();
        let folders = [dir.join("missing"), dir.clone()];
        let found = find_tool("ffmpeg", &folders);
        let missing = find_tool("ffprobe", &folders);
        fs::remove_dir_all(&dir).unwrap();
        assert_eq!(found, Some(file));
        assert_eq!(missing, None);
    }

    #[test]
    fn some_encoder_works() {
        Encoder::detect().unwrap();
    }
}
