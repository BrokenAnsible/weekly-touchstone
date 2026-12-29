//! Turns a changed picture back into a frame like the ones the camera sends.

use std::fmt;
use std::thread;

use image::RgbaImage;
use jpeg_encoder::{ColorType, Encoder, EncodingError, SamplingFactor};

use crate::Frame;

/// High enough that nobody sees the picture was packed twice.
const QUALITY: u8 = 93;

#[derive(Debug)]
pub enum RedrawError {
    UnsupportedFormat(String),
    Jpeg(EncodingError),
    /// The packed picture did not look as expected.
    Malformed,
}

impl fmt::Display for RedrawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(code) => write!(f, "cannot make {code} frames"),
            Self::Jpeg(error) => write!(f, "could not make a JPEG frame: {error}"),
            Self::Malformed => write!(f, "could not make a JPEG frame"),
        }
    }
}

impl std::error::Error for RedrawError {}

impl Frame {
    /// A frame in the same format that shows `picture` instead. Nothing of the old
    /// picture is left in it.
    pub fn redrawn(&self, picture: &RgbaImage) -> Result<Self, RedrawError> {
        let (width, height) = picture.dimensions();
        let (stride, data) = match self.code.as_str() {
            "MJPG" => {
                let threads = thread::available_parallelism().map_or(1, |n| n.get().min(8));
                (0, jpeg(picture, sampling(&self.data), threads)?)
            }
            "YUYV" => (width.div_ceil(2) * 4, yuyv(picture)),
            other => return Err(RedrawError::UnsupportedFormat(other.into())),
        };
        Ok(Self {
            width,
            height,
            stride,
            code: self.code.clone(),
            data,
        })
    }
}

/// How coarse the color is, which should stay the same throughout a recording.
fn sampling(jpeg: &[u8]) -> SamplingFactor {
    let factors = segments(jpeg).find(|(kind, _)| matches!(kind, 0xC0..=0xC2));
    match factors.and_then(|(_, at)| jpeg.get(at + 11)) {
        Some(0x22) => SamplingFactor::F_2_2,
        Some(0x11) => SamplingFactor::F_1_1,
        _ => SamplingFactor::F_2_1,
    }
}

/// Each marker before the picture data, and where its length starts.
fn segments(jpeg: &[u8]) -> impl Iterator<Item = (u8, usize)> {
    let mut at = 2;
    std::iter::from_fn(move || {
        let head = jpeg.get(at..at + 4)?;
        if head[0] != 0xFF {
            return None;
        }
        let found = (head[1], at + 2);
        at += 2 + usize::from(u16::from_be_bytes([head[2], head[3]]));
        Some(found)
    })
}

/// Packs strips of the picture at the same time, then joins them. JPEG allows this: the
/// strips become the stretches between its restart markers.
fn jpeg(
    picture: &RgbaImage,
    sampling: SamplingFactor,
    threads: usize,
) -> Result<Vec<u8>, RedrawError> {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    let (block_width, block_height) = match sampling {
        SamplingFactor::F_1_1 => (8, 8),
        SamplingFactor::F_2_2 => (16, 16),
        _ => (16, 8),
    };
    let blocks = height.div_ceil(block_height).div_ceil(threads);
    let strips: Vec<&[u8]> = picture.chunks(blocks * block_height * width * 4).collect();
    let packed: Vec<_> = thread::scope(|scope| {
        let work: Vec<_> = strips
            .into_iter()
            .map(|strip| {
                scope.spawn(move || {
                    let mut data = Vec::with_capacity(strip.len() / 8);
                    let mut encoder = Encoder::new(&mut data, QUALITY);
                    encoder.set_sampling_factor(sampling);
                    let rows = strip.len() / (width * 4);
                    encoder.encode(strip, width as u16, rows as u16, ColorType::Rgba)?;
                    Ok(data)
                })
            })
            .collect();
        work.into_iter()
            .map(|strip| strip.join().expect("packing does not panic"))
            .collect::<Result<_, _>>()
    })
    .map_err(RedrawError::Jpeg)?;

    let interval = blocks * width.div_ceil(block_width);
    join(&packed, height, interval).ok_or(RedrawError::Malformed)
}

fn join(strips: &[Vec<u8>], height: usize, interval: usize) -> Option<Vec<u8>> {
    let first = strips.first()?;
    let (_, frame) = segments(first).find(|(kind, _)| *kind == 0xC0)?;
    let (_, scan) = segments(first).find(|(kind, _)| *kind == 0xDA)?;

    let mut joined = Vec::with_capacity(strips.iter().map(Vec::len).sum());
    joined.extend(&first[..scan - 2]);
    let height = u16::try_from(height).ok()?.to_be_bytes();
    joined[frame + 3..frame + 5].copy_from_slice(&height);
    let [high, low] = u16::try_from(interval).ok()?.to_be_bytes();
    joined.extend([0xFF, 0xDD, 0, 4, high, low]);
    for (n, strip) in strips.iter().enumerate() {
        let (_, at) = segments(strip).find(|(kind, _)| *kind == 0xDA)?;
        let length = usize::from(u16::from_be_bytes([strip[at], strip[at + 1]]));
        match n {
            0 => joined.extend(&strip[at - 2..at + length]),
            _ => joined.extend([0xFF, 0xD0 + ((n - 1) % 8) as u8]),
        }
        joined.extend(strip[at + length..].strip_suffix(&[0xFF, 0xD9])?);
    }
    joined.extend([0xFF, 0xD9]);
    Some(joined)
}

/// BT.601 limited range, like the frames it replaces.
fn yuyv(picture: &RgbaImage) -> Vec<u8> {
    let width = picture.width() as usize;
    let mut data = Vec::with_capacity(width.div_ceil(2) * 4 * picture.height() as usize);
    for row in picture.chunks_exact(width * 4) {
        for pair in row.chunks(8) {
            let one = |at: usize| [0, 1, 2].map(|c| f32::from(pair[at + c]));
            let left = one(0);
            let right = if pair.len() == 8 { one(4) } else { left };
            let light = |[r, g, b]: [f32; 3]| 16.0 + 0.257 * r + 0.504 * g + 0.098 * b;
            let [r, g, b] = [0, 1, 2].map(|c| (left[c] + right[c]) / 2.0);
            let u = 128.0 - 0.148 * r - 0.291 * g + 0.439 * b;
            let v = 128.0 + 0.439 * r - 0.368 * g - 0.071 * b;
            data.extend([light(left), u, light(right), v].map(|value| value.round() as u8));
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn picture(width: u32, height: u32) -> RgbaImage {
        RgbaImage::from_fn(width, height, |x, y| {
            let (across, down) = (x * 255 / width, y * 255 / height);
            Rgba([across as u8, down as u8, 90, 255])
        })
    }

    fn frame(code: &str, data: Vec<u8>) -> Frame {
        Frame {
            width: 200,
            height: 150,
            stride: 400,
            code: code.into(),
            data,
        }
    }

    fn assert_same(frame: &Frame, expected: &RgbaImage) {
        let back = frame.to_rgba().unwrap();
        assert_eq!(back.dimensions(), expected.dimensions());
        for (a, b) in back.pixels().zip(expected.pixels()) {
            let far = a.0.iter().zip(b.0).any(|(a, b)| a.abs_diff(b) > 12);
            assert!(!far, "{a:?} is not {b:?}");
        }
    }

    #[test]
    fn jpeg_frames_survive_however_they_are_split() {
        // Neither side is a whole number of blocks.
        let picture = picture(1001, 541);
        for sampling in [
            SamplingFactor::F_1_1,
            SamplingFactor::F_2_1,
            SamplingFactor::F_2_2,
        ] {
            for threads in [1, 3, 8, 16] {
                let data = jpeg(&picture, sampling, threads).unwrap();
                let made = frame("MJPG", data);
                assert_same(&made, &picture);
                // The color stays as coarse as it was.
                let again = made.redrawn(&picture).unwrap();
                let kind = |data: &[u8]| segments(data).find(|s| s.0 == 0xC0).map(|s| s.1);
                let factor = |data: &[u8]| data[kind(data).unwrap() + 11];
                assert_eq!(factor(&again.data), factor(&made.data));
            }
        }
    }

    #[test]
    fn yuyv_frames_survive() {
        let picture = picture(201, 40);
        let made = frame("YUYV", Vec::new()).redrawn(&picture).unwrap();
        assert_same(&made, &picture);
    }
}
