//! Finds capture devices and reads video and sound from them.

use std::io;
use std::path::{Path, PathBuf};
use std::time::Instant;

mod audio;
mod frame;
#[cfg(target_os = "linux")]
mod linux;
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
    /// The largest size it offers in a format we can read, with its highest frame rate.
    pub fn best_mode(&self) -> Option<&VideoMode> {
        let readable = self.formats.iter().filter(|f| Frame::can_decode(&f.code));
        readable.flat_map(|format| &format.modes).max_by(|a, b| {
            let area = |m: &VideoMode| u64::from(m.width) * u64::from(m.height);
            let fps = |m: &VideoMode| m.max_fps.unwrap_or(0.0);
            area(a).cmp(&area(b)).then(fps(a).total_cmp(&fps(b)))
        })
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
    Stream(stream::Pictures),
}

impl VideoSource {
    /// Opens the device at its largest supported size and starts it.
    pub fn open(device: &Path) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self {
            inner: Inner::Camera(Box::new(linux::Source::open(device)?)),
        });
        #[cfg(not(target_os = "linux"))]
        {
            let _ = device;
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
}
