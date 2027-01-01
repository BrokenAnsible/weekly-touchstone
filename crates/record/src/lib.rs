//! Saves what the capture library reads, as screenshots and video.

mod timeline;
mod video;

pub use video::{Behind, Output, Quality, Recording};

use std::fs::{self, File};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use image::ImageEncoder;
use image::codecs::png::PngEncoder;
use jiff::ZonedDateTime;
use touchstone_capture::{RgbImage, RgbaImage};

/// Saves `image` as a PNG in `dir`, named after the current local time.
/// Reads a screenshot back.
pub fn open_screenshot(path: &Path) -> io::Result<RgbaImage> {
    let image = image::open(path).map_err(io::Error::other)?;
    Ok(image.into_rgba8())
}

pub fn save_screenshot(image: &RgbImage, dir: &Path) -> io::Result<PathBuf> {
    let name = ZonedDateTime::now()
        .strftime("%Y-%m-%d_%H-%M-%S-%3f")
        .to_string();
    save_png(image, dir, &name)
}

fn save_png(image: &RgbImage, dir: &Path, name: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{name}.png"));
    // `create_new` fails if the file exists, so nothing is ever overwritten.
    let mut file = BufWriter::new(File::create_new(&path)?);
    PngEncoder::new(&mut file)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgb8,
        )
        .map_err(io::Error::other)?;
    file.flush()?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_a_png_and_never_overwrites() {
        let dir = std::env::temp_dir().join(format!("touchstone-shot-{}", std::process::id()));
        let image = RgbImage::from_fn(5, 3, |x, y| image::Rgb([x as u8, y as u8, 7]));

        let path = save_png(&image, &dir, "shot").unwrap();
        let saved = image::open(&path).unwrap().to_rgb8();
        let again = save_png(&image, &dir, "shot");
        fs::remove_dir_all(&dir).unwrap();

        assert_eq!(saved, image);
        assert_eq!(again.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    }
}
