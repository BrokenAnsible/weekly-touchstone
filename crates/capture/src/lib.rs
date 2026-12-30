//! Finds capture devices and reads video and sound from them.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod audio;
mod frame;
#[cfg(target_os = "linux")]
mod linux;
mod raw;
mod redraw;
mod sources;
mod stream;
#[cfg(target_os = "linux")]
mod usb;

pub use audio::{AudioChunk, AudioSource, Monitor, SoundChoice, sound_inputs};
pub use frame::{DecodeError, Frame, RgbImage, RgbaImage};
pub use sources::{Source, guess_kind, sources};
pub use stream::StreamChoice;
#[cfg(target_os = "linux")]
pub use usb::{OffSwitch, UsbDevice, usb_devices};

/// One device that can deliver video, such as a webcam or a capture card.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoDevice {
    pub name: String,
    /// Where the device is right now. This can change between reboots.
    pub path: PathBuf,
    /// A path that stays the same, so it is safe to save in the config.
    pub stable_path: Option<PathBuf>,
    /// The USB device it belongs to, if any. Sound from the same device shares it.
    pub usb: Option<PathBuf>,
    pub formats: Vec<VideoFormat>,
}

impl VideoDevice {
    /// The mode this app would use.
    pub fn best_mode(&self) -> Option<&VideoMode> {
        best_mode(&self.formats).map(|(_, mode)| mode)
    }

    /// Whether it sends finished video with the sound inside, instead of single pictures.
    pub fn sends_stream(&self) -> bool {
        self.formats.iter().any(|format| format.code == "MPEG")
    }

    /// Whether this app can use it.
    pub fn is_usable(&self) -> bool {
        self.best_mode().is_some() || self.sends_stream()
    }

    /// Whether `wanted` is this device's path or part of its name.
    pub fn matches(&self, wanted: &str) -> bool {
        let wanted_path = Path::new(wanted);
        self.path == wanted_path
            || self.stable_path.as_deref() == Some(wanted_path)
            || contains(&self.name, wanted)
    }
}

/// The largest picture up to 1920x1080, then the smoothest. Some cards also offer 4K, but
/// only at half the speed.
fn best_mode(formats: &[VideoFormat]) -> Option<(&str, &VideoMode)> {
    const LARGEST: u64 = 1920 * 1080;
    let readable = formats.iter().filter(|f| Frame::can_decode(&f.code));
    readable
        .flat_map(|format| format.modes.iter().map(|mode| (format.code.as_str(), mode)))
        .max_by_key(|(code, mode)| {
            let area = u64::from(mode.width) * u64::from(mode.height);
            let size = match area <= LARGEST {
                true => (true, area),
                // If all of them are too large, the smallest is the least trouble.
                false => (false, u64::MAX - area),
            };
            let speed = mode.max_fps.unwrap_or(0.0).round().min(60.0) as u32;
            // Raw video has nothing taken away from it.
            (size, speed, *code != "MJPG")
        })
}

/// Looks for part of a name, whatever the capital letters.
fn contains(name: &str, part: &str) -> bool {
    name.to_lowercase().contains(&part.to_lowercase())
}

/// Finds the device the user asked for, or the first one if they did not say.
pub fn find_video_device(wanted: &str) -> io::Result<VideoDevice> {
    let missing = |message: String| io::Error::new(io::ErrorKind::NotFound, message);
    let devices = scan_video_devices()?.devices;
    if wanted.is_empty() {
        let first = devices.into_iter().next();
        return first.ok_or_else(|| missing("no video device found".into()));
    }
    devices
        .into_iter()
        .find(|device| device.matches(wanted))
        .ok_or_else(|| missing(format!("no video device matches \"{wanted}\"")))
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoFormat {
    /// Four-letter code, such as `MJPG` or `YUYV`.
    pub code: String,
    pub description: String,
    pub modes: Vec<VideoMode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VideoMode {
    pub width: u32,
    pub height: u32,
    /// Highest frame rate at this size, if the driver reports one.
    pub max_fps: Option<f64>,
}

/// The devices found, plus any that could not be read and why.
#[derive(Debug, Default)]
pub struct DeviceScan {
    pub devices: Vec<VideoDevice>,
    pub problems: Vec<DeviceProblem>,
}

#[derive(Debug)]
pub struct DeviceProblem {
    pub path: PathBuf,
    pub error: io::Error,
}

/// Lists every device that can capture video.
#[cfg(target_os = "linux")]
pub fn scan_video_devices() -> io::Result<DeviceScan> {
    linux::scan_video_devices()
}

/// Lists every device that can capture video.
#[cfg(not(target_os = "linux"))]
pub fn scan_video_devices() -> io::Result<DeviceScan> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "listing devices is only built for Linux so far",
    ))
}

/// An open device, already sending video.
pub struct VideoSource {
    inner: Inner,
}

enum Inner {
    #[cfg(target_os = "linux")]
    Camera(Box<linux::Source>),
    /// A device whose pictures FFmpeg has to put right first.
    Repaired(stream::Repaired),
    Stream(stream::Pictures),
}

impl VideoSource {
    /// Opens the device at its best mode and starts it.
    pub fn open(device: &Path) -> io::Result<Self> {
        Self::open_camera(&StreamChoice {
            path: device.to_path_buf(),
            input: Default::default(),
            wide: false,
        })
    }

    pub fn open_camera(choice: &StreamChoice) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        {
            let camera = linux::Source::open(choice)?;
            let inner = match camera.repair() {
                Some(repair) => {
                    Inner::Repaired(stream::Repaired::start(camera, repair, choice.wide)?)
                }
                None => Inner::Camera(Box::new(camera)),
            };
            Ok(Self { inner })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = choice;
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "capturing is only built for Linux so far",
            ))
        }
    }

    /// Opens a device that sends finished video.
    pub fn open_stream(choice: &StreamChoice) -> io::Result<Self> {
        let session = stream::Session::join(choice, open_bytes)?;
        Ok(Self {
            inner: Inner::Stream(stream::Pictures::of(session)),
        })
    }

    /// Frames per second the device agreed to.
    pub fn fps(&self) -> f64 {
        match &self.inner {
            #[cfg(target_os = "linux")]
            Inner::Camera(camera) => camera.fps(),
            Inner::Repaired(pictures) => pictures.fps(),
            Inner::Stream(_) => stream::FPS,
        }
    }

    /// Waits for the next undamaged frame.
    pub fn next_frame(&mut self) -> io::Result<Frame> {
        self.next_timed_frame().map(|(frame, _)| frame)
    }

    /// The next frame, and when it was captured.
    pub fn next_timed_frame(&mut self) -> io::Result<(Frame, Instant)> {
        match &mut self.inner {
            #[cfg(target_os = "linux")]
            Inner::Camera(camera) => Ok((camera.next_frame()?, Instant::now())),
            Inner::Repaired(pictures) => pictures.next_frame(),
            Inner::Stream(pictures) => pictures.next_frame(),
        }
    }
}

fn open_bytes(choice: &StreamChoice) -> io::Result<stream::Bytes> {
    #[cfg(target_os = "linux")]
    return linux::open_stream(choice);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = choice;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "capturing is only built for Linux so far",
        ))
    }
}

/// Webcams start dark while they adjust exposure, so a still skips the first frames.
const WARM_UP_FRAMES: usize = 15;

/// Captures one frame from a device that was just opened.
pub fn capture_frame(mut source: VideoSource) -> io::Result<Frame> {
    for _ in 0..WARM_UP_FRAMES {
        source.next_frame()?;
    }
    source.next_frame()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_match_by_name_or_path() {
        let device = VideoDevice {
            name: "USB3.0 HD Video Capture".into(),
            path: "/dev/video2".into(),
            stable_path: Some("/dev/v4l/by-id/usb-capture-index0".into()),
            usb: None,
            formats: Vec::new(),
        };
        for wanted in [
            "hd video",
            "/dev/video2",
            "/dev/v4l/by-id/usb-capture-index0",
        ] {
            assert!(device.matches(wanted), "{wanted}");
        }
        assert!(!device.matches("Integrated Camera"));
        assert!(!device.matches("/dev/video"));
    }

    #[test]
    fn full_hd_at_full_speed_beats_everything() {
        let format = |code: &str, modes: &[(u32, u32, f64)]| VideoFormat {
            code: code.into(),
            description: String::new(),
            modes: modes
                .iter()
                .map(|(width, height, fps)| VideoMode {
                    width: *width,
                    height: *height,
                    max_fps: Some(*fps),
                })
                .collect(),
        };
        let best = |formats: &[VideoFormat]| {
            let (code, mode) = best_mode(formats).unwrap();
            (code.to_string(), mode.width, mode.max_fps.unwrap() as u32)
        };
        let webcam = [
            format("MJPG", &[(1280, 720, 30.0), (640, 480, 60.0)]),
            format("YUYV", &[(1280, 720, 10.0)]),
        ];
        assert_eq!(best(&webcam), ("MJPG".into(), 1280, 30));
        let card = [
            format("NV12", &[(3840, 2160, 30.0), (1920, 1080, 60.0)]),
            format("P010", &[(1920, 1080, 60.0)]),
            format("MJPG", &[(1920, 1080, 60.0)]),
        ];
        assert_eq!(best(&card), ("NV12".into(), 1920, 60));
        let only_large = [format("NV12", &[(3840, 2160, 30.0), (2560, 1440, 60.0)])];
        assert_eq!(best(&only_large), ("NV12".into(), 2560, 60));
    }
}
