//! Linux devices, through V4L2.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use v4l::Device;
use v4l::buffer::{Flags as BufferFlags, Type};
use v4l::capability::Flags;
use v4l::context::{self, Node};
use v4l::format::{Format, FourCC};
use v4l::fraction::Fraction;
use v4l::frameinterval::FrameIntervalEnum;
use v4l::framesize::FrameSizeEnum;
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;
use v4l::video::capture::Parameters;

use crate::{DeviceProblem, DeviceScan, Frame, VideoDevice, VideoFormat, VideoMode, usb};

const STABLE_DIR: &str = "/dev/v4l/by-id";

/// How many damaged frames in a row to put up with.
const MAX_BAD_FRAMES: usize = 30;
const FRAME_TIMEOUT: Duration = Duration::from_secs(5);

pub fn scan_video_devices() -> io::Result<DeviceScan> {
    let mut nodes = context::enum_devices();
    nodes.sort_by_key(Node::index);

    let mut scan = DeviceScan::default();
    for node in nodes {
        match read_device(&node) {
            Ok(Some(device)) => scan.devices.push(device),
            Ok(None) => {} // A metadata or output node: nothing to capture.
            Err(error) => scan.problems.push(DeviceProblem {
                path: node.path().to_path_buf(),
                error,
            }),
        }
    }
    Ok(scan)
}

fn read_device(node: &Node) -> io::Result<Option<VideoDevice>> {
    let device = Device::with_path(node.path())?;
    let caps = device.query_caps()?;
    if !caps.capabilities.contains(Flags::VIDEO_CAPTURE) {
        return Ok(None);
    }

    let mut formats = Vec::new();
    for format in device.enum_formats()? {
        formats.push(VideoFormat {
            code: format.fourcc.to_string(),
            description: format.description,
            modes: read_modes(&device, format.fourcc)?,
        });
    }

    Ok(Some(VideoDevice {
        name: caps.card,
        path: node.path().to_path_buf(),
        stable_path: find_stable_path(Path::new(STABLE_DIR), node.path()),
        usb: usb::of_video(node.path()),
        formats,
    }))
}

fn read_modes(device: &Device, fourcc: FourCC) -> io::Result<Vec<VideoMode>> {
    let mut modes = Vec::new();
    for size in device.enum_framesizes(fourcc)? {
        // Some drivers give a range instead of a list. Report its largest size.
        let (width, height) = match size.size {
            FrameSizeEnum::Discrete(s) => (s.width, s.height),
            FrameSizeEnum::Stepwise(s) => (s.max_width, s.max_height),
        };
        // Not every driver reports frame rates, so a failure here is not fatal.
        let max_fps = device
            .enum_frameintervals(fourcc, width, height)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| match i.interval {
                FrameIntervalEnum::Discrete(interval) => fps(interval),
                FrameIntervalEnum::Stepwise(range) => fps(range.min),
            })
            .max_by(f64::total_cmp);
        modes.push(VideoMode {
            width,
            height,
            max_fps,
        });
    }
    Ok(modes)
}

/// V4L2 reports seconds per frame, so frames per second is the inverse.
fn fps(interval: Fraction) -> Option<f64> {
    (interval.numerator != 0)
        .then(|| f64::from(interval.denominator) / f64::from(interval.numerator))
}

/// Finds the link in `dir` that points at `device`.
fn find_stable_path(dir: &Path, device: &Path) -> Option<PathBuf> {
    let target = fs::canonicalize(device).ok()?;
    let mut links: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|link| fs::canonicalize(link).is_ok_and(|t| t == target))
        .collect();
    links.sort();
    links.into_iter().next()
}

pub struct Source {
    stream: Stream<'static>,
    format: Format,
    fps: f64,
}

impl Source {
    pub fn open(path: &Path) -> io::Result<Self> {
        let device = Device::with_path(path)?;

        let mut formats = Vec::new();
        for format in device.enum_formats()? {
            if Frame::can_decode(&format.fourcc.to_string()) {
                formats.push((format.fourcc, read_modes(&device, format.fourcc)?));
            }
        }
        let (fourcc, mode) = best_mode(&formats).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "the device has no format we can read yet (MJPG or YUYV)",
            )
        })?;

        // The driver may adjust what we ask for, so keep what it says it chose.
        let format = device.set_format(&Format::new(mode.width, mode.height, fourcc))?;
        if let Some(fps) = mode.max_fps {
            // Only a preference: some drivers do not let you set the rate.
            let _ = device.set_params(&Parameters::with_fps(fps.round() as u32));
        }

        let agreed = device.params().ok().and_then(|params| fps(params.interval));
        let fps = agreed.or(mode.max_fps).unwrap_or(30.0);

        // The stream keeps the device open by itself.
        let mut stream = Stream::with_buffers(&device, Type::VideoCapture, 4)?;
        stream.set_timeout(FRAME_TIMEOUT);
        Ok(Self {
            stream,
            format,
            fps,
        })
    }

    pub fn fps(&self) -> f64 {
        self.fps
    }

    pub fn next_frame(&mut self) -> io::Result<Frame> {
        for _ in 0..MAX_BAD_FRAMES {
            let (buffer, meta) = self.stream.next()?;
            let used = meta.bytesused as usize;
            if meta.flags.contains(BufferFlags::ERROR) || used == 0 {
                continue;
            }
            return Ok(Frame {
                width: self.format.width,
                height: self.format.height,
                stride: self.format.stride,
                code: self.format.fourcc.to_string(),
                data: buffer[..used.min(buffer.len())].to_vec(),
            });
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the device only sent damaged frames",
        ))
    }
}

/// Picks the largest size, then the highest frame rate at that size.
fn best_mode(formats: &[(FourCC, Vec<VideoMode>)]) -> Option<(FourCC, &VideoMode)> {
    formats
        .iter()
        .flat_map(|(fourcc, modes)| modes.iter().map(move |mode| (*fourcc, mode)))
        .max_by(|(_, a), (_, b)| {
            let area = |m: &VideoMode| u64::from(m.width) * u64::from(m.height);
            let fps = |m: &VideoMode| m.max_fps.unwrap_or(0.0);
            area(a).cmp(&area(b)).then(fps(a).total_cmp(&fps(b)))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_mode_prefers_size_then_speed() {
        let mode = |width, height, fps| VideoMode {
            width,
            height,
            max_fps: Some(fps),
        };
        let formats = [
            (
                FourCC::new(b"MJPG"),
                vec![mode(1280, 720, 30.0), mode(640, 480, 60.0)],
            ),
            (FourCC::new(b"YUYV"), vec![mode(1280, 720, 10.0)]),
        ];
        let (fourcc, best) = best_mode(&formats).unwrap();
        assert_eq!(fourcc, FourCC::new(b"MJPG"));
        assert_eq!((best.width, best.height), (1280, 720));
    }
    use std::os::unix::fs::symlink;

    #[test]
    fn fps_is_the_inverse_of_the_interval() {
        assert_eq!(fps(Fraction::new(1, 30)), Some(30.0));
        assert_eq!(fps(Fraction::new(1001, 60000)).unwrap().round(), 60.0);
    }

    #[test]
    fn fps_ignores_a_zero_interval() {
        assert_eq!(fps(Fraction::new(0, 30)), None);
    }

    #[test]
    fn stable_path_matches_the_right_device() {
        let dir = std::env::temp_dir().join(format!("touchstone-{}", std::process::id()));
        let by_id = dir.join("by-id");
        fs::create_dir_all(&by_id).unwrap();
        for n in 0..3 {
            fs::write(dir.join(format!("video{n}")), "").unwrap();
        }
        symlink("../video0", by_id.join("camera-index0")).unwrap();
        symlink("../video1", by_id.join("camera-index1")).unwrap();

        let found = find_stable_path(&by_id, &dir.join("video1"));
        let missing = find_stable_path(&by_id, &dir.join("video2"));
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(found, Some(by_id.join("camera-index1")));
        assert_eq!(missing, None);
    }
}
