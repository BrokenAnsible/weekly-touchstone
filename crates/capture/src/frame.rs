//! A captured frame, and how to turn it into plain RGB.

use std::fmt;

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
        matches!(code, "MJPG" | "YUYV")
    }

    pub fn to_rgb(&self) -> Result<RgbImage, DecodeError> {
        match self.code.as_str() {
            "MJPG" => image::load_from_memory_with_format(&self.data, image::ImageFormat::Jpeg)
                .map(|image| image.to_rgb8())
                .map_err(DecodeError::Jpeg),
            "YUYV" => self.yuyv_to_rgb(),
            other => Err(DecodeError::UnsupportedFormat(other.to_string())),
        }
    }

    /// The same picture with an opaque alpha channel, which is what the window draws.
    pub fn to_rgba(&self) -> Result<RgbaImage, DecodeError> {
        self.to_rgb()
            .map(|image| image::DynamicImage::ImageRgb8(image).into_rgba8())
    }

    /// YUYV packs two pixels into four bytes: Y0 U Y1 V.
    fn yuyv_to_rgb(&self) -> Result<RgbImage, DecodeError> {
        let (width, height) = (self.width as usize, self.height as usize);
        let row_bytes = width.div_ceil(2) * 4;
        let stride = (self.stride as usize).max(row_bytes);
        // The last row does not need its padding.
        let expected = match height {
            0 => 0,
            rows => stride * (rows - 1) + row_bytes,
        };
        if self.data.len() < expected {
            return Err(DecodeError::TooShort {
                expected,
                actual: self.data.len(),
            });
        }

        Ok(RgbImage::from_fn(self.width, self.height, |x, y| {
            let pair = y as usize * stride + (x as usize / 2) * 4;
            let luma = self.data[pair + (x as usize % 2) * 2];
            image::Rgb(yuv_to_rgb(luma, self.data[pair + 1], self.data[pair + 3]))
        }))
    }
}

/// BT.601 limited range, the usual choice for webcams.
fn yuv_to_rgb(y: u8, u: u8, v: u8) -> [u8; 3] {
    let y = 1.164 * (f32::from(y) - 16.0);
    let u = f32::from(u) - 128.0;
    let v = f32::from(v) - 128.0;
    // Float to u8 casts clamp to 0..=255.
    [
        (y + 1.596 * v).round() as u8,
        (y - 0.392 * u - 0.813 * v).round() as u8,
        (y + 2.017 * u).round() as u8,
    ]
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
            data,
        };
        assert_red(&frame.to_rgb().unwrap());
    }
}
