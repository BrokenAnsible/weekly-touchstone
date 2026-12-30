//! The picture in the file: pixels from a PNG, or shapes from an SVG.

use std::fs;
use std::io;
use std::path::Path;

use image::RgbaImage;
use image::imageops::{self, FilterType};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

/// Fainter than this counts as empty when looking for the edges.
const FAINT: u8 = 8;
/// How tall a drawing is made to look for its edges.
const ROUGH: f32 = 600.0;

pub struct Art {
    drawing: Drawing,
    /// Whether it was made to cover the whole picture, such as a frame.
    pub full_frame: bool,
}

enum Drawing {
    /// Without its empty border, and with colors multiplied by how solid they are.
    Pixels(RgbaImage),
    /// The part of the drawing that is not empty: left, top, width, height.
    Shapes(Box<Tree>, [f32; 4]),
}

pub fn is(path: &Path, kind: &str) -> bool {
    path.extension()
        .is_some_and(|found| found.eq_ignore_ascii_case(kind))
}

impl Art {
    pub fn load(path: &Path) -> io::Result<Self> {
        match is(path, "svg") {
            true => Self::shapes(path),
            false => Self::pixels(path),
        }
    }

    fn pixels(path: &Path) -> io::Result<Self> {
        let mut image = image::ImageReader::open(path)?
            .with_guessed_format()?
            .decode()
            .map_err(io::Error::other)?
            .into_rgba8();
        for pixel in image.as_chunks_mut::<4>().0 {
            let solid = u32::from(pixel[3]);
            for color in &mut pixel[..3] {
                *color = ((u32::from(*color) * solid + 127) / 255) as u8;
            }
        }
        if fills_a_screen(image.width() as f32, image.height() as f32) {
            return Ok(Self {
                drawing: Drawing::Pixels(image),
                full_frame: true,
            });
        }
        let [left, top, width, height] = edges(&image).ok_or_else(empty)?;
        let cut = imageops::crop_imm(&image, left, top, width, height).to_image();
        Ok(Self {
            drawing: Drawing::Pixels(cut),
            full_frame: false,
        })
    }

    fn shapes(path: &Path) -> io::Result<Self> {
        let tree = Tree::from_data(&fs::read(path)?, &Options::default(), &Resolvers::default());
        let tree = tree.map_err(io::Error::other)?;
        let (width, height) = (tree.size().width(), tree.size().height());
        let whole = [0.0, 0.0, width, height];
        if fills_a_screen(width, height) {
            return Ok(Self {
                drawing: Drawing::Shapes(Box::new(tree), whole),
                full_frame: true,
            });
        }
        let scale = ROUGH / height;
        let wide = (width * scale).ceil().clamp(1.0, ROUGH * 8.0) as u32;
        let rough = draw_shapes(&tree, whole, wide, ROUGH as u32);
        let found = edges(&rough).ok_or_else(empty)?;
        let part = found.map(|length| length as f32 / scale);
        Ok(Self {
            drawing: Drawing::Shapes(Box::new(tree), part),
            full_frame: false,
        })
    }

    /// Its width divided by its height.
    pub fn shape(&self) -> f32 {
        match &self.drawing {
            Drawing::Pixels(image) => image.width() as f32 / image.height() as f32,
            Drawing::Shapes(_, [_, _, width, height]) => width / height,
        }
    }

    pub fn draw(&self, width: u32, height: u32, flipped: bool) -> RgbaImage {
        let mut drawn = match &self.drawing {
            Drawing::Pixels(image) => {
                let mut sized = imageops::resize(image, width, height, FilterType::CatmullRom);
                // Sharpening can make a color brighter than its own solidness allows.
                for pixel in sized.as_chunks_mut::<4>().0 {
                    let solid = pixel[3];
                    pixel[..3].iter_mut().for_each(|c| *c = (*c).min(solid));
                }
                sized
            }
            Drawing::Shapes(tree, part) => draw_shapes(tree, *part, width, height),
        };
        if flipped {
            imageops::flip_horizontal_in_place(&mut drawn);
        }
        drawn
    }
}

fn draw_shapes(
    tree: &Tree,
    [left, top, wide, tall]: [f32; 4],
    width: u32,
    height: u32,
) -> RgbaImage {
    let Some(mut canvas) = Pixmap::new(width, height) else {
        return RgbaImage::new(width, height);
    };
    let fit = Transform::from_translate(-left, -top)
        .post_scale(width as f32 / wide, height as f32 / tall);
    resvg::render(tree, fit, &mut canvas.as_mut());
    RgbaImage::from_raw(width, height, canvas.take()).expect("the canvas has this size")
}

fn fills_a_screen(width: f32, height: f32) -> bool {
    (width / height - 16.0 / 9.0).abs() < 0.01
}

/// The smallest box around everything that can be seen: left, top, width, height.
fn edges(image: &RgbaImage) -> Option<[u32; 4]> {
    let mut found: Option<[u32; 4]> = None;
    for (x, y, pixel) in image.enumerate_pixels() {
        if pixel.0[3] > FAINT {
            let [l, t, r, b] = found.unwrap_or([x, y, x, y]);
            found = Some([l.min(x), t.min(y), r.max(x), b.max(y)]);
        }
    }
    found.map(|[l, t, r, b]| [l, t, r - l + 1, b - t + 1])
}

fn empty() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "the picture is empty")
}
