//! Uncompressed video. Every layout keeps the brightness of each pixel and shares the
//! color between neighbors. They only differ in where the bytes go.

use std::borrow::Cow;
use std::thread;

use image::RgbaImage;

use crate::{DecodeError, Frame};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Layout {
    /// Two pixels in four bytes. Says where the first brightness, U and V are.
    Packed { y: usize, u: usize, v: usize },
    /// All the brightness, then U and V taking turns, for every other row.
    Nv12,
    /// All the brightness, then all U, then all V, for every other row.
    Planar,
}

impl Layout {
    pub fn of(code: &str) -> Option<Self> {
        match code {
            "YUYV" => Some(Self::Packed { y: 0, u: 1, v: 3 }),
            "UYVY" => Some(Self::Packed { y: 1, u: 0, v: 2 }),
            "NV12" => Some(Self::Nv12),
            "YU12" => Some(Self::Planar),
            _ => None,
        }
    }

    /// Bytes in a row of brightness, without padding.
    fn row(self, width: usize) -> usize {
        match self {
            Self::Packed { .. } => width.div_ceil(2) * 4,
            // An odd width still has whole pairs of color.
            Self::Nv12 | Self::Planar => width.next_multiple_of(2),
        }
    }

    pub fn stride(self, width: u32) -> u32 {
        self.row(width as usize) as u32
    }

    /// The parts of a frame: where each starts, its stride, its row length and its rows.
    fn planes(self, width: usize, height: usize, stride: usize) -> Vec<Plane> {
        let row = self.row(width);
        let mut planes = Vec::new();
        let mut start = 0;
        let mut add = |stride, row, rows| {
            planes.push(Plane {
                start,
                stride,
                row,
                rows,
            });
            start += stride * rows;
        };
        add(stride, row, height);
        match self {
            Self::Packed { .. } => {}
            Self::Nv12 => add(stride, row, height.div_ceil(2)),
            Self::Planar => {
                add(stride / 2, row / 2, height.div_ceil(2));
                add(stride / 2, row / 2, height.div_ceil(2));
            }
        }
        planes
    }
}

struct Plane {
    start: usize,
    stride: usize,
    row: usize,
    rows: usize,
}

impl Plane {
    /// Where the last row ends. It does not need its padding.
    fn end(&self) -> usize {
        match self.rows {
            0 => self.start,
            rows => self.start + self.stride * (rows - 1) + self.row,
        }
    }

    fn line<'a>(&self, data: &'a [u8], n: usize) -> &'a [u8] {
        &data[self.start + n * self.stride..][..self.row]
    }
}

/// How brightness and color become red, green and blue, times 65536. High definition uses
/// other numbers than standard definition does.
struct Mix {
    from: [i32; 4],
    to: [[i32; 3]; 3],
}

const LIGHT: i32 = 76_309;
/// BT.601.
const STANDARD: Mix = Mix {
    from: [104_597, -25_675, -53_279, 132_201],
    to: [
        [16_829, 33_039, 6_416],
        [-9_714, -19_071, 28_784],
        [28_784, -24_103, -4_681],
    ],
};
/// BT.709.
const HIGH: Mix = Mix {
    from: [117_489, -13_975, -34_925, 138_438],
    to: [
        [11_966, 40_254, 4_064],
        [-6_596, -22_189, 28_784],
        [28_784, -26_145, -2_639],
    ],
};

fn mix(hd_colors: bool) -> &'static Mix {
    if hd_colors { &HIGH } else { &STANDARD }
}

fn check(frame: &Frame, layout: Layout) -> Result<Vec<Plane>, DecodeError> {
    let (width, height) = (frame.width as usize, frame.height as usize);
    let stride = (frame.stride as usize).max(layout.row(width));
    let planes = layout.planes(width, height, stride);
    let expected = planes.iter().map(Plane::end).max().unwrap_or(0);
    match frame.data.len() < expected {
        true => Err(DecodeError::TooShort {
            expected,
            actual: frame.data.len(),
        }),
        false => Ok(planes),
    }
}

/// The frame without padding at the end of its rows.
pub fn tight(frame: &Frame, layout: Layout) -> Result<Cow<'_, [u8]>, DecodeError> {
    let planes = check(frame, layout)?;
    if planes.iter().all(|plane| plane.stride == plane.row) {
        let end = planes.iter().map(Plane::end).max().unwrap_or(0);
        return Ok(Cow::Borrowed(&frame.data[..end]));
    }
    let mut data = Vec::with_capacity(planes.iter().map(|plane| plane.row * plane.rows).sum());
    for plane in &planes {
        for n in 0..plane.rows {
            data.extend(plane.line(&frame.data, n));
        }
    }
    Ok(Cow::Owned(data))
}

pub fn to_rgba(frame: &Frame, layout: Layout) -> Result<RgbaImage, DecodeError> {
    let planes = check(frame, layout)?;
    let width = frame.width as usize;
    let mut picture = RgbaImage::new(frame.width, frame.height);
    if picture.is_empty() {
        return Ok(picture);
    }
    let mix = mix(frame.hd_colors);
    in_parts(&mut picture, width * 4, |first, part| {
        for (n, row) in part.chunks_exact_mut(width * 4).enumerate() {
            let n = first + n;
            let main = planes[0].line(&frame.data, n);
            let color = |plane: usize| planes[plane].line(&frame.data, n / 2);
            match layout {
                Layout::Packed { y, u, v } => {
                    paint::<2, 4>(row, &main[y..], &main[u..], &main[v..], mix);
                }
                Layout::Nv12 => paint::<1, 2>(row, main, color(1), &color(1)[1..], mix),
                Layout::Planar => paint::<1, 1>(row, main, color(1), color(2), mix),
            }
        }
    });
    Ok(picture)
}

/// One row. `Y` and `C` say how far apart the brightness and color bytes are.
fn paint<const Y: usize, const C: usize>(row: &mut [u8], y: &[u8], u: &[u8], v: &[u8], mix: &Mix) {
    let light = y.chunks(Y * 2);
    let color = u.iter().step_by(C).zip(v.iter().step_by(C));
    for ((pixels, y), (u, v)) in row.chunks_mut(8).zip(light).zip(color) {
        let (u, v) = (i32::from(*u) - 128, i32::from(*v) - 128);
        let [rv, gu, gv, bu] = mix.from;
        let (r, g, b) = (rv * v, gu * u + gv * v, bu * u);
        for (n, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let y = (i32::from(y[n * Y]) - 16) * LIGHT + 32_768;
            let byte = |value: i32| (value >> 16).clamp(0, 255) as u8;
            pixel.copy_from_slice(&[byte(y + r), byte(y + g), byte(y + b), 255]);
        }
    }
}

pub fn from_rgba(picture: &RgbaImage, layout: Layout, hd_colors: bool) -> Vec<u8> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let planes = layout.planes(width, height, layout.row(width));
    let mut data = vec![0; planes.iter().map(Plane::end).max().unwrap_or(0)];
    if width == 0 || height == 0 {
        return data;
    }
    let pixels = picture.as_raw().as_slice();
    let line_of = |n: usize| &pixels[n.min(height - 1) * width * 4..][..width * 4];
    let mix = mix(hd_colors);
    let (main, color) = data.split_at_mut(planes[0].stride * height);
    let row = planes[0].row;
    in_parts(main, row, |first, part| {
        for (n, line) in part.chunks_exact_mut(row).enumerate() {
            let from = line_of(first + n);
            match layout {
                Layout::Packed { y, u, v } => {
                    brightness::<2>(&mut line[y..], from, mix);
                    shared_color::<4>(&mut line[u..], from, from, mix.to[1]);
                    shared_color::<4>(&mut line[v..], from, from, mix.to[2]);
                }
                Layout::Nv12 | Layout::Planar => brightness::<1>(line, from, mix),
            }
        }
    });
    let add_color = |plane: &mut [u8], row: usize, only: Option<usize>| {
        in_parts(plane, row, |first, part| {
            for (n, line) in part.chunks_exact_mut(row).enumerate() {
                let (above, below) = (line_of((first + n) * 2), line_of((first + n) * 2 + 1));
                match only {
                    Some(of) => shared_color::<1>(line, above, below, mix.to[of]),
                    None => {
                        shared_color::<2>(line, above, below, mix.to[1]);
                        shared_color::<2>(&mut line[1..], above, below, mix.to[2]);
                    }
                }
            }
        });
    };
    match layout {
        Layout::Packed { .. } => {}
        Layout::Nv12 => add_color(color, row, None),
        Layout::Planar => {
            let (u, v) = color.split_at_mut(planes[1].stride * planes[1].rows);
            add_color(u, row / 2, Some(1));
            add_color(v, row / 2, Some(2));
        }
    }
    data
}

fn weigh(pixel: &[u8; 4], [r, g, b]: [i32; 3]) -> i32 {
    i32::from(pixel[0]) * r + i32::from(pixel[1]) * g + i32::from(pixel[2]) * b
}

/// Writes the brightness of a row of pixels, `STEP` bytes apart.
fn brightness<const STEP: usize>(to: &mut [u8], from: &[u8], mix: &Mix) {
    let from = from.as_chunks::<4>().0;
    // An odd row is filled up with its last pixel.
    let last = from.last().into_iter();
    for (byte, pixel) in to.iter_mut().step_by(STEP).zip(from.iter().chain(last)) {
        *byte = (((weigh(pixel, mix.to[0]) + 32_768) >> 16) + 16) as u8;
    }
}

/// Writes the average U or V of every two pixels in two rows, `STEP` bytes apart.
fn shared_color<const STEP: usize>(to: &mut [u8], above: &[u8], below: &[u8], parts: [i32; 3]) {
    let pairs = above.chunks(8).zip(below.chunks(8));
    for (byte, (above, below)) in to.iter_mut().step_by(STEP).zip(pairs) {
        let sum = |pair: &[u8]| {
            let pixels = pair.as_chunks::<4>().0;
            weigh(&pixels[0], parts) + weigh(&pixels[pixels.len() - 1], parts)
        };
        let average = (sum(above) + sum(below) + (2 << 16)) >> 18;
        *byte = (average + 128).clamp(0, 255) as u8;
    }
}

/// Splits rows between the processor's cores. `work` gets the number of its first row.
fn in_parts(data: &mut [u8], row: usize, work: impl Fn(usize, &mut [u8]) + Sync) {
    let threads = thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let rows = (data.len() / row).div_ceil(threads).max(1);
    let work = &work;
    thread::scope(|scope| {
        for (n, part) in data.chunks_mut(rows * row).enumerate() {
            scope.spawn(move || work(n * rows, part));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const ALL: [&str; 4] = ["YUYV", "UYVY", "NV12", "YU12"];

    fn made(code: &str, picture: &RgbaImage, hd_colors: bool) -> Frame {
        let layout = Layout::of(code).unwrap();
        Frame {
            width: picture.width(),
            height: picture.height(),
            stride: layout.stride(picture.width()),
            code: code.into(),
            hd_colors,
            data: from_rgba(picture, layout, hd_colors),
        }
    }

    #[test]
    fn every_layout_survives_both_ways() {
        for (width, height) in [(64, 48), (33, 7), (2, 1), (1, 1)] {
            let picture = RgbaImage::from_fn(width, height, |x, y| {
                Rgba([(x * 255 / width) as u8, (y * 255 / height) as u8, 90, 255])
            });
            for (code, hd) in ALL
                .into_iter()
                .flat_map(|code| [(code, false), (code, true)])
            {
                let back = made(code, &picture, hd).to_rgba().unwrap();
                assert_eq!(back.dimensions(), picture.dimensions());
                for (a, b) in back.pixels().zip(picture.pixels()) {
                    // Neighbors share their color, so small pictures are less exact.
                    let allowed = if width == 64 { 8 } else { 50 };
                    let off = a.0.iter().zip(b.0).map(|(a, b)| a.abs_diff(b)).max();
                    assert!(off <= Some(allowed), "{code} {width}: {a:?} is not {b:?}");
                }
            }
        }
    }

    #[test]
    fn each_byte_is_where_the_standard_says() {
        let red = RgbaImage::from_pixel(2, 2, Rgba([255, 0, 0, 255]));
        let bytes = |code| made(code, &red, false).data;
        assert_eq!(bytes("YUYV"), [81, 90, 81, 240, 81, 90, 81, 240]);
        assert_eq!(bytes("UYVY"), [90, 81, 240, 81, 90, 81, 240, 81]);
        assert_eq!(bytes("NV12"), [81, 81, 81, 81, 90, 240]);
        assert_eq!(bytes("YU12"), [81, 81, 81, 81, 90, 240]);
    }

    #[test]
    fn padding_is_left_out() {
        let picture = RgbaImage::from_fn(6, 4, |x, _| Rgba([x as u8 * 40, 0, 200, 255]));
        for code in ALL {
            let layout = Layout::of(code).unwrap();
            let plain = made(code, &picture, false);
            let stride = plain.stride as usize + 4;
            let mut padded = Vec::new();
            for (plane, wide) in layout
                .planes(6, 4, plain.stride as usize)
                .iter()
                .zip(layout.planes(6, 4, stride))
            {
                for n in 0..plane.rows {
                    padded.extend(plane.line(&plain.data, n));
                    padded.resize(padded.len() + wide.stride - plane.row, 77);
                }
            }
            let padded = Frame {
                stride: stride as u32,
                data: padded,
                ..plain.clone()
            };
            assert_eq!(tight(&padded, layout).unwrap(), plain.data, "{code}");
            assert_eq!(
                padded.to_rgba().unwrap(),
                plain.to_rgba().unwrap(),
                "{code}"
            );
            let short = Frame {
                data: vec![0; 10],
                ..padded
            };
            assert!(short.to_rgba().is_err());
        }
    }
}
