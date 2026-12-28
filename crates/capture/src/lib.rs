//! Finds video capture devices and reads frames from them.

use std::io;
use std::path::{Path, PathBuf};

mod frame;
#[cfg(target_os = "linux")]
mod linux;

pub use frame::{DecodeError, Frame, RgbImage};

/// One device that can deliver video, such as a webcam or a capture card.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoDevice {
    pub name: String,
    /// Where the device is right now. This can change between reboots.
    pub path: PathBuf,
    /// A path that stays the same, so it is safe to save in the config.
    pub stable_path: Option<PathBuf>,
    pub formats: Vec<VideoFormat>,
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

/// Captures one frame at the device's largest supported size.
#[cfg(target_os = "linux")]
pub fn capture_frame(device: &Path) -> io::Result<Frame> {
    linux::capture_frame(device)
}

/// Captures one frame at the device's largest supported size.
#[cfg(not(target_os = "linux"))]
pub fn capture_frame(_device: &Path) -> io::Result<Frame> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "capturing is only built for Linux so far",
    ))
}
