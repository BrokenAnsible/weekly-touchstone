//! A captured frame, and how to turn it into plain RGB.

use std::borrow::Cow;
use std::fmt;

use crate::raw::{self, Layout};

pub use image::{RgbImage, RgbaImage};

/// One frame exactly as the device sent it.
#[derive(Debug, Clone)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// Bytes per row. Only meaningful for uncompressed formats.
    pub stride: u32,
    /// Four-letter code, such as `MJPG` or `YUYV`.
    pub code: String,
    /// Whether raw colors follow the rules for high definition (BT.709) or the older ones
    /// (BT.601). JPEG always uses the older ones.
    pub hd_colors: bool,
    pub data: Vec<u8>,
}

#[derive(Debug)]
pub enum DecodeError {
    UnsupportedFormat(String),
    TooShort { expected: usize, actual: usize },
    Jpeg(image::ImageError),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsupportedFormat(code) => write!(f, "cannot decode {code} frames yet"),
            Self::TooShort { expected, actual } => {
                write!(f, "frame is cut short: {actual} of {expected} bytes")
            }
            Self::Jpeg(error) => write!(f, "bad JPEG frame: {error}"),
        }
    }
}

impl std::error::Error for DecodeError {}

impl Frame {
    /// Whether `to_rgb` understands this four-letter format code.
    pub fn can_decode(code: &str) -> bool {
        code == "MJPG" || Layout::of(code).is_some()
    }

    pub fn to_rgb(&self) -> Result<RgbImage, DecodeError> {
        self.to_rgba()
            .map(|image| image::DynamicImage::ImageRgba8(image).into_rgb8())
    }

    /// The same picture with an opaque alpha channel, which is what the window draws.
    pub fn to_rgba(&self) -> Result<RgbaImage, DecodeError> {
        if let Some(layout) = Layout::of(&self.code) {
            return raw::to_rgba(self, layout);
        }
        if self.code != "MJPG" {
            return Err(DecodeError::UnsupportedFormat(self.code.clone()));
        }
        image::load_from_memory_with_format(&self.data, image::ImageFormat::Jpeg)
            .map(image::DynamicImage::into_rgba8)
            .map_err(DecodeError::Jpeg)
    }

    /// The data without any padding between its rows.
    pub fn tight(&self) -> Result<Cow<'_, [u8]>, DecodeError> {
        match Layout::of(&self.code) {
            Some(layout) => raw::tight(self, layout),
            None => Ok(Cow::Borrowed(&self.data)),
        }
    }

    /// How to tell FFmpeg what `tight` holds: arguments for the input, and the color range
    /// and matrix.
    pub fn ffmpeg_input(&self) -> Result<(Vec<String>, &'static str, &'static str), DecodeError> {
        let format = match self.code.as_str() {
            "MJPG" => return Ok((vec!["-f".into(), "mjpeg".into()], "pc", "bt601")),
            "YUYV" => "yuyv422",
            "UYVY" => "uyvy422",
            "NV12" => "nv12",
            "YU12" => "yuv420p",
            other => return Err(DecodeError::UnsupportedFormat(other.into())),
        };
        let size = format!("{}x{}", self.width, self.height);
        let input = [
            "-f",
            "rawvideo",
            "-pixel_format",
            format,
            "-video_size",
            &size,
        ];
        let matrix = if self.hd_colors { "bt709" } else { "bt601" };
        Ok((input.map(String::from).into(), "tv", matrix))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn yuyv(width: u32, height: u32, stride: u32, data: Vec<u8>) -> Frame {
        Frame {
            width,
            height,
            stride,
            code: "YUYV".into(),
            hd_colors: false,
            data,
        }
    }

    fn red_jpeg() -> Vec<u8> {
        let mut data = Vec::new();
        let image = RgbImage::from_pixel(32, 16, image::Rgb([200, 30, 30]));
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 95)
            .encode_image(&image)
            .unwrap();
        data
    }

    fn assert_red(image: &RgbImage) {
        assert_eq!(image.dimensions(), (32, 16));
        let [r, g, b] = image.get_pixel(10, 10).0;
        assert!(r > 180 && g < 50 && b < 50, "got {r},{g},{b}");
    }

    #[test]
    fn yuyv_black_white_and_red() {
        let frame = yuyv(2, 2, 4, vec![16, 128, 235, 128, 81, 90, 81, 240]);
        let image = frame.to_rgb().unwrap();
        assert_eq!(image.get_pixel(0, 0).0, [0, 0, 0]);
        assert_eq!(image.get_pixel(1, 0).0, [255, 255, 255]);
        let [r, g, b] = image.get_pixel(0, 1).0;
        assert!(r > 250 && g < 5 && b < 5, "got {r},{g},{b}");
    }

    #[test]
    fn rgba_is_opaque() {
        let image = yuyv(2, 1, 4, vec![235, 128, 16, 128]).to_rgba().unwrap();
        assert_eq!(image.into_raw(), [255, 255, 255, 255, 0, 0, 0, 255]);
    }

    #[test]
    fn yuyv_skips_row_padding() {
        let mut data = vec![16, 128, 16, 128, 99, 99, 99, 99];
        data.extend([235, 128, 235, 128]);
        let image = yuyv(2, 2, 8, data).to_rgb().unwrap();
        assert_eq!(image.get_pixel(0, 1).0, [255, 255, 255]);
    }

    #[test]
    fn short_yuyv_is_an_error() {
        let result = yuyv(2, 2, 4, vec![0; 7]).to_rgb();
        assert!(matches!(result, Err(DecodeError::TooShort { .. })));
    }

    #[test]
    fn decodes_mjpeg() {
        let frame = Frame {
            width: 32,
            height: 16,
            stride: 0,
            code: "MJPG".into(),
            hd_colors: false,
            data: red_jpeg(),
        };
        assert_red(&frame.to_rgb().unwrap());
    }

    /// Many cameras leave out the Huffman tables and expect the standard ones.
    #[test]
    fn decodes_mjpeg_without_huffman_tables() {
        let full = red_jpeg();
        let mut data = full[..2].to_vec();
        let mut at = 2;
        while full[at + 1] != 0xDA {
            let end = at + 2 + usize::from(u16::from_be_bytes([full[at + 2], full[at + 3]]));
            if full[at + 1] != 0xC4 {
                data.extend(&full[at..end]);
            }
            at = end;
        }
        data.extend(&full[at..]);
        assert!(data.len() < full.len());

        let frame = Frame {
            width: 32,
            height: 16,
            stride: 0,
            code: "MJPG".into(),
            hd_colors: false,
            data,
        };
        assert_red(&frame.to_rgb().unwrap());
    }
}
