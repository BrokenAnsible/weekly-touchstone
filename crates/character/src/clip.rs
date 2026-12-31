//! One clip, held in memory. The colors are kept as JPEG and the see-through part packed
//! without loss, or a dozen clips would take gigabytes. All of a clip is in two large
//! pieces, because the memory of many small ones is not given back to the system.

use std::io::{self, Read};
use std::ops::Range;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use image::RgbaImage;
use touchstone_capture::Frame;
use touchstone_media::{ffmpeg, tool};

/// Tall enough to fill a good part of the screen.
const TALLEST: u32 = 720;
/// More pictures per second than this only cost memory.
const FASTEST: f64 = 30.0;
const LONGEST_SECONDS: &str = "20";
/// Fainter than this counts as empty.
const FAINT: u8 = 8;

/// Left, top, right, bottom.
pub type Edges = [u32; 4];

pub struct Clip {
    pictures: Vec<Place>,
    colors: Vec<u8>,
    /// How solid each pixel is, as a value and how often it repeats.
    solid: Vec<(u8, u8)>,
    size: (u32, u32),
    fps: f64,
    /// Around everything that can be seen at any time.
    pub edges: Edges,
}

/// Where one picture is in the two pieces.
struct Place {
    colors: Range<usize>,
    solid: Range<usize>,
}

/// What FFprobe says about a clip.
struct Facts {
    codec: String,
    width: u32,
    height: u32,
    fps: f64,
}

fn facts(path: &Path) -> io::Result<Facts> {
    let output = Command::new(tool("ffprobe"))
        .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
        .args(["stream=codec_name,width,height,avg_frame_rate", "-of"])
        .args(["default=noprint_wrappers=1"])
        .arg(path)
        .output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let field = |name: &str| {
        let mut lines = text.lines().filter_map(|line| line.split_once('='));
        lines.find(|(key, _)| *key == name).map(|(_, value)| value)
    };
    let number = |name: &str| field(name).and_then(|value| value.parse::<u32>().ok());
    let sizes = number("width").zip(number("height"));
    let (width, height) = sizes
        .filter(|(width, height)| *width > 0 && *height > 0)
        .ok_or_else(|| io::Error::other("this is not a picture or a clip"))?;
    let fps = field("avg_frame_rate").and_then(|rate| {
        let (count, seconds) = rate.split_once('/')?;
        Some(count.parse::<f64>().ok()? / seconds.parse::<f64>().ok()?)
    });
    Ok(Facts {
        codec: field("codec_name").unwrap_or_default().into(),
        width,
        height,
        fps: fps
            .filter(|fps| fps.is_finite() && *fps > 0.0)
            .unwrap_or(FASTEST),
    })
}

/// The size to bring all clips to.
pub fn size_of(path: &Path) -> io::Result<(u32, u32)> {
    let facts = facts(path)?;
    let height = facts.height.min(TALLEST);
    let width = f64::from(facts.width) * f64::from(height) / f64::from(facts.height);
    Ok(((width.round() as u32).max(1), height))
}

impl Clip {
    pub fn read(path: &Path, (width, height): (u32, u32)) -> io::Result<Self> {
        let facts = facts(path)?;
        let fps = facts.fps.min(FASTEST);
        let mut command = ffmpeg();
        // FFmpeg's own decoders ignore the see-through part of these.
        match facts.codec.as_str() {
            "vp9" => drop(command.args(["-c:v", "libvpx-vp9"])),
            "vp8" => drop(command.args(["-c:v", "libvpx"])),
            _ => {}
        }
        // Another shape keeps standing on the same floor.
        let filter = format!(
            "fps={fps},format=rgba,\
             scale={width}:{height}:force_original_aspect_ratio=decrease:flags=lanczos,\
             pad={width}:{height}:(ow-iw)/2:oh-ih:color=black@0"
        );
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .args(["-t", LONGEST_SECONDS, "-i"])
            .arg(path)
            .args(["-map", "0:v:0", "-vf", &filter])
            .args(["-pix_fmt", "rgba", "-f", "rawvideo", "-"]);
        let mut child = command.spawn()?;
        let mut from = child.stdout.take().expect("it was asked for");
        let mut clip = Self {
            pictures: Vec::new(),
            colors: Vec::new(),
            solid: Vec::new(),
            size: (width, height),
            fps,
            edges: [width, height, 0, 0],
        };
        let mut picture = RgbaImage::new(width, height);
        while from.read_exact(&mut picture).is_ok() {
            clip.pack(&mut picture)?;
        }
        let _ = child.kill();
        child.wait()?;
        if clip.pictures.is_empty() {
            return Err(io::Error::other("FFmpeg could not read it"));
        }
        // They were made larger than needed while they grew.
        clip.colors.shrink_to_fit();
        clip.solid.shrink_to_fit();
        Ok(clip)
    }

    /// Which picture belongs `after` this long, going round and round.
    pub fn place(&self, after: Duration) -> usize {
        (after.as_secs_f64() * self.fps) as usize % self.pictures.len()
    }

    /// The part inside `edges`, with colors multiplied by how solid they are.
    pub fn picture(&self, place: usize, edges: Edges) -> RgbaImage {
        self.unpack(&self.pictures[place], edges)
    }

    /// Adds a picture to the end.
    fn pack(&mut self, picture: &mut RgbaImage) -> io::Result<()> {
        let width = picture.width();
        let [left, top, right, bottom] = &mut self.edges;
        let begin = self.solid.len();
        for (n, pixel) in picture.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let alpha = pixel[3];
            if alpha > FAINT {
                let (x, y) = (n as u32 % width, n as u32 / width);
                (*left, *top) = ((*left).min(x), (*top).min(y));
                (*right, *bottom) = ((*right).max(x + 1), (*bottom).max(y + 1));
            }
            for color in &mut pixel[..3] {
                *color = ((u32::from(*color) * u32::from(alpha) + 127) / 255) as u8;
            }
            match self.solid[begin..].last_mut() {
                Some((value, times)) if *value == alpha && *times < u8::MAX => *times += 1,
                _ => self.solid.push((alpha, 1)),
            }
        }
        let colors = self.frame(Vec::new()).redrawn(picture);
        let from = self.colors.len();
        self.colors.extend(colors.map_err(io::Error::other)?.data);
        self.pictures.push(Place {
            colors: from..self.colors.len(),
            solid: begin..self.solid.len(),
        });
        Ok(())
    }

    fn frame(&self, data: Vec<u8>) -> Frame {
        Frame {
            width: self.size.0,
            height: self.size.1,
            stride: 0,
            code: "MJPG".into(),
            hd_colors: false,
            data,
        }
    }

    fn unpack(&self, place: &Place, [left, top, right, bottom]: Edges) -> RgbaImage {
        let colors = self.frame(self.colors[place.colors.clone()].to_vec());
        let mut picture = colors.to_rgba().unwrap_or_default();
        let repeated = self.solid[place.solid.clone()].iter();
        let solid =
            repeated.flat_map(|(value, times)| std::iter::repeat_n(*value, (*times).into()));
        for (pixel, alpha) in picture.as_chunks_mut::<4>().0.iter_mut().zip(solid) {
            // JPEG is not exact, and nothing can be brighter than it is solid.
            pixel[..3]
                .iter_mut()
                .for_each(|color| *color = (*color).min(alpha));
            pixel[3] = alpha;
        }
        let (width, height) = (right.saturating_sub(left), bottom.saturating_sub(top));
        image::imageops::crop_imm(&picture, left, top, width, height).to_image()
    }
}
