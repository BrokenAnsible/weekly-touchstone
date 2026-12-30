//! Linux devices, through V4L2.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use v4l::Device;
use v4l::buffer::{Flags as BufferFlags, Type};
use v4l::capability::Flags;
use v4l::context::{self, Node};
use v4l::format::{Colorspace, FieldOrder, Format, FourCC};
use v4l::fraction::Fraction;
use v4l::frameinterval::FrameIntervalEnum;
use v4l::framesize::FrameSizeEnum;
use v4l::io::mmap::Stream;
use v4l::io::traits::CaptureStream;
use v4l::video::Capture;
use v4l::video::capture::Parameters;

use touchstone_core::Input;
use v4l::control::{Control, Value};
use v4l::v4l_sys::{V4L2_CID_MPEG_VIDEO_BITRATE, v4l2_audio, v4l2_format, v4l2_input};
use v4l::v4l2::{self, vidioc};

use crate::best_mode;
use crate::stream::{Bytes, REQUEST, Repair};
use crate::{
    DeviceProblem, DeviceScan, Frame, StreamChoice, VideoDevice, VideoFormat, VideoMode, usb,
};

/// From `v4l2_ycbcr_encoding`.
const V4L2_YCBCR_ENC_DEFAULT: u32 = 0;
const V4L2_YCBCR_ENC_709: u32 = 2;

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
    // Boxes that send finished video follow the console, so they have no list of sizes.
    if fourcc.repr == *b"MPEG" {
        return Ok(modes);
    }
    let sizes = device.enum_framesizes(fourcc).unwrap_or_default();
    if sizes.is_empty() {
        // Drivers for old television signals only know the size they use now.
        let format = device.format()?;
        modes.push(VideoMode {
            width: format.width,
            height: format.height,
            max_fps: device.params().ok().and_then(|params| fps(params.interval)),
        });
    }
    for size in sizes {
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
    hd_colors: bool,
    fps: f64,
}

impl Source {
    pub fn open(choice: &StreamChoice) -> io::Result<Self> {
        let device = Device::with_path(&choice.path)?;
        pick_named_input(&device, choice.input)?;

        let mut formats = Vec::new();
        for format in device.enum_formats()? {
            let code = format.fourcc.to_string();
            if Frame::can_decode(&code) {
                formats.push(VideoFormat {
                    modes: read_modes(&device, format.fourcc)?,
                    description: format.description,
                    code,
                });
            }
        }
        let (code, mode) = best_mode(&formats).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "the device has no format we can read (MJPG, YUYV, UYVY, NV12 or YU12)",
            )
        })?;
        let code = code.as_bytes().first_chunk().expect("codes have 4 letters");

        // The driver may adjust what we ask for, so keep what it says it chose.
        let mut wanted = Format::new(mode.width, mode.height, FourCC::new(code));
        let mut format = device.set_format(&wanted)?;
        if in_halves(format.field_order) {
            wanted.field_order = FieldOrder::Interlaced;
            format = device.set_format(&wanted)?;
            if in_halves(format.field_order) {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the device sends half pictures that this app cannot put together",
                ));
            }
        }
        if let Some(fps) = mode.max_fps {
            // Only a preference: some drivers do not let you set the rate.
            let _ = device.set_params(&Parameters::with_fps(fps.min(60.0).round() as u32));
        }

        let agreed = device.params().ok().and_then(|params| fps(params.interval));
        let fps = agreed.or(mode.max_fps).unwrap_or(30.0);

        // The stream keeps the device open by itself.
        let mut stream = Stream::with_buffers(&device, Type::VideoCapture, 4)?;
        stream.set_timeout(FRAME_TIMEOUT);
        Ok(Self {
            stream,
            format,
            hd_colors: has_hd_colors(&device, &format),
            fps,
        })
    }

    /// What is wrong with its pictures, if anything.
    pub fn repair(&self) -> Option<Repair> {
        repair_for(
            self.format.field_order,
            self.format.width,
            self.format.height,
        )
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
                hd_colors: self.hd_colors,
                data: buffer[..used.min(buffer.len())].to_vec(),
            });
        }
        Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the device only sent damaged frames",
        ))
    }
}

/// The most the HD PVR can do. Twice what it does by itself.
const STREAM_BITS: i64 = 13_500_000;
/// After stopping, the box needs about 4 seconds before it can start again.
const RESTART_TIME: Duration = Duration::from_secs(8);

/// Sets the box up and waits until video arrives.
pub fn open_stream(choice: &StreamChoice) -> io::Result<Bytes> {
    let device = Device::with_path(&choice.path)?;
    let deadline = Instant::now() + RESTART_TIME;
    // It is busy for a moment after it was used.
    while let Err(error) = choose_input(&device, choice.input) {
        if error.kind() != io::ErrorKind::ResourceBusy || Instant::now() > deadline {
            return Err(error);
        }
        thread::sleep(Duration::from_millis(200));
    }
    // Only a preference, since it also works at its usual quality.
    let _ = device.set_control(Control {
        id: V4L2_CID_MPEG_VIDEO_BITRATE,
        value: Value::Integer(STREAM_BITS),
    });
    let no_picture = || {
        let input = choice.input.name();
        io::Error::new(
            io::ErrorKind::NotConnected,
            format!(
                "it is connected, but nothing comes in through its {input} input. Is the console on?"
            ),
        )
    };
    loop {
        // The driver only knows the size of the picture if there is one.
        device.format().map_err(|_| no_picture())?;
        let mut file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&choice.path)?;
        let mut first = vec![0; REQUEST];
        match file.read(&mut first) {
            Ok(length) if length > 0 => {
                first.truncate(length);
                return Ok(Box::new(io::Cursor::new(first).chain(file)));
            }
            _ if Instant::now() > deadline => return Err(no_picture()),
            _ => thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn choose_input(device: &Device, input: Input) -> io::Result<()> {
    // The component sockets have their sound next to them on the back. The others are on
    // the front, and so is theirs.
    let (mut video, sound): (std::ffi::c_int, u32) = match input {
        Input::Component => (0, 0),
        Input::SVideo => (1, 1),
        Input::Composite => (2, 1),
    };
    let fd = device.handle().fd();
    // SAFETY: both requests get a pointer to the type they are defined with, which lives
    // until they return. An all-zero `v4l2_audio` is valid, since it is plain numbers.
    unsafe {
        let mut audio: v4l2_audio = std::mem::zeroed();
        audio.index = sound;
        v4l2::ioctl(fd, vidioc::VIDIOC_S_INPUT, (&raw mut video).cast())?;
        v4l2::ioctl(fd, vidioc::VIDIOC_S_AUDIO, (&raw mut audio).cast())
    }
}

/// Whether each half of a picture arrives by itself.
fn in_halves(order: FieldOrder) -> bool {
    use FieldOrder::{Alternate, SequentialBT, SequentialTB};
    matches!(order, SequentialTB | SequentialBT | Alternate)
}

/// Interlaced pictures need their halves pulled apart, and old television sizes have
/// pixels that are not square.
fn repair_for(order: FieldOrder, width: u32, height: u32) -> Option<Repair> {
    let top_first = match order {
        FieldOrder::InterlacedTB => Some(true),
        FieldOrder::InterlacedBT => Some(false),
        // Which half comes first then depends on the television system.
        FieldOrder::Interlaced => Some(height != 480),
        _ => None,
    };
    match top_first {
        Some(top_first) => Some(Repair::Interlaced { top_first }),
        None if (700..=768).contains(&width) && height <= 576 => Some(Repair::Shape),
        None => None,
    }
}

/// Follows what the driver says, and otherwise the rules it has to go by.
fn has_hd_colors(device: &Device, format: &Format) -> bool {
    // SAFETY: the request gets a pointer to the type it is defined with, which lives until
    // it returns. All its fields are plain numbers, so any bytes in them are valid.
    let encoding = unsafe {
        let mut raw = v4l2_format {
            type_: Type::VideoCapture as u32,
            ..std::mem::zeroed()
        };
        let request = vidioc::VIDIOC_G_FMT;
        match v4l2::ioctl(device.handle().fd(), request, (&raw mut raw).cast()) {
            Ok(()) => raw.fmt.pix.__bindgen_anon_1.ycbcr_enc,
            Err(_) => 0,
        }
    };
    match encoding {
        V4L2_YCBCR_ENC_DEFAULT => matches!(format.colorspace, Colorspace::Rec709),
        encoding => encoding == V4L2_YCBCR_ENC_709,
    }
}

/// Television sticks number their sockets differently, but name them alike. The usual
/// choice leaves the device as it is.
fn pick_named_input(device: &Device, wanted: Input) -> io::Result<()> {
    if wanted == Input::default() {
        return Ok(());
    }
    let plain = |name: &str| name.to_lowercase().replace(['-', ' ', '_'], "");
    let fd = device.handle().fd();
    for index in 0..32 {
        // SAFETY: as in `choose_input`.
        let found = unsafe {
            let mut input: v4l2_input = std::mem::zeroed();
            input.index = index;
            v4l2::ioctl(fd, vidioc::VIDIOC_ENUMINPUT, (&raw mut input).cast()).map(|()| input)
        };
        let Ok(input) = found else { break };
        let name: Vec<u8> = input.name.iter().copied().take_while(|c| *c != 0).collect();
        if plain(&String::from_utf8_lossy(&name)).contains(&plain(wanted.name())) {
            let mut index = index as std::ffi::c_int;
            // SAFETY: as in `choose_input`.
            return unsafe { v4l2::ioctl(fd, vidioc::VIDIOC_S_INPUT, (&raw mut index).cast()) };
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        format!("the device has no {} input", wanted.name()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_television_pictures_are_put_right() {
        use FieldOrder::{Interlaced, InterlacedTB, Progressive};
        let interlaced = |top_first| Some(Repair::Interlaced { top_first });
        assert_eq!(repair_for(Interlaced, 720, 480), interlaced(false));
        assert_eq!(repair_for(Interlaced, 720, 576), interlaced(true));
        assert_eq!(repair_for(InterlacedTB, 1920, 1080), interlaced(true));
        assert_eq!(repair_for(Progressive, 720, 480), Some(Repair::Shape));
        assert_eq!(repair_for(Progressive, 640, 480), None);
        assert_eq!(repair_for(Progressive, 1280, 720), None);
        assert!(in_halves(FieldOrder::Alternate) && !in_halves(Interlaced));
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
