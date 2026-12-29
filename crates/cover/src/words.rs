//! Big white capitals with a black outline.

use ab_glyph::{Font, FontRef, Glyph, PxScale, ScaleFont, point};
use image::RgbaImage;

/// Anton, free to use under the license next to it.
const FONT: &[u8] = include_bytes!("Anton-Regular.ttf");
const MOST_LINES: usize = 3;

/// Words ready to draw on pictures of one size.
pub struct Words {
    pub text: String,
    size: (u32, u32),
    /// Where there is something to draw, how white it is and how solid.
    dots: Vec<(usize, u32, u32)>,
}

impl Words {
    pub fn new(text: &str, width: u32, height: u32) -> Self {
        Self {
            text: text.into(),
            size: (width, height),
            dots: dots(&text.to_uppercase(), width, height),
        }
    }

    pub fn is_for(&self, text: &str, width: u32, height: u32) -> bool {
        self.text == text && self.size == (width, height)
    }

    pub fn draw(&self, picture: &mut RgbaImage) {
        let pixels = picture.as_chunks_mut::<4>().0;
        for (at, white, solid) in &self.dots {
            for color in &mut pixels[*at][..3] {
                // The white lies on the black outline, which lies on the picture.
                let below = u32::from(*color) * (255 - solid) / 255;
                *color = (below * (255 - white) / 255 + white) as u8;
            }
        }
    }
}

fn dots(text: &str, width: u32, height: u32) -> Vec<(usize, u32, u32)> {
    let font = FontRef::try_from_slice(FONT).expect("the font is built in");
    let (room, tallest) = (width as f32 * 0.86, height as f32 * 0.17);
    // Smaller and smaller until it fits.
    let sizes = (1..=20).rev().map(|n| tallest * n as f32 / 20.0);
    let fits = |size: f32| {
        let lines = wrap(&font, text, size, room);
        let wide = lines.iter().any(|line| length(&font, line, size) > room);
        (!wide && lines.len() <= MOST_LINES).then_some((size, lines))
    };
    let Some((size, mut lines)) = sizes.into_iter().find_map(fits) else {
        return Vec::new();
    };
    // Then the narrowest shape with as many lines, so no word is left on its own.
    for n in (8..20).rev() {
        let narrower = wrap(&font, text, size, room * n as f32 / 20.0);
        if narrower.len() > lines.len() {
            break;
        }
        lines = narrower;
    }

    let (columns, rows) = (width as usize, height as usize);
    let mut white = vec![0_u8; columns * rows];
    let scaled = font.as_scaled(size);
    let step = size;
    let top = (height as f32 - step * lines.len() as f32) / 2.0;
    for (n, line) in lines.iter().enumerate() {
        let left = (width as f32 - length(&font, line, size)) / 2.0;
        let base = top + step * n as f32 + (step + scaled.ascent() + scaled.descent()) / 2.0;
        for glyph in place(&font, line, size, left, base) {
            let Some(outline) = font.outline_glyph(glyph) else {
                continue;
            };
            let corner = outline.px_bounds().min;
            outline.draw(|x, y, cover| {
                let (x, y) = (corner.x as i64 + x as i64, corner.y as i64 + y as i64);
                if (0..columns as i64).contains(&x) && (0..rows as i64).contains(&y) {
                    let dot = &mut white[y as usize * columns + x as usize];
                    *dot = (*dot).max((cover * 255.0) as u8);
                }
            });
        }
    }

    let reach = (size / 16.0).max(1.0);
    let solid = outline(&white, columns, rows, reach);
    let both = white.into_iter().zip(solid).enumerate();
    both.filter(|(_, (_, solid))| *solid > 0)
        .map(|(at, (white, solid))| (at, white.into(), solid.into()))
        .collect()
}

/// Spreads the letters out by `reach` pixels in every direction.
fn outline(white: &[u8], columns: usize, rows: usize, reach: f32) -> Vec<u8> {
    let far = reach.ceil() as i64;
    let mut ring = Vec::new();
    for y in -far..=far {
        for x in -far..=far {
            let distance = ((x * x + y * y) as f32).sqrt();
            let strength = (reach + 0.5 - distance).clamp(0.0, 1.0);
            // The inside of the ring is reached by its rim, except around a single dot.
            if strength > 0.0 && (distance > reach - 1.5 || distance == 0.0) {
                ring.push((x, y, strength));
            }
        }
    }
    let mut solid = vec![0_u8; white.len()];
    for (at, dot) in white.iter().enumerate().filter(|(_, dot)| **dot > 0) {
        let (x, y) = ((at % columns) as i64, (at / columns) as i64);
        for (dx, dy, strength) in &ring {
            let (x, y) = (x + dx, y + dy);
            if (0..columns as i64).contains(&x) && (0..rows as i64).contains(&y) {
                let spot = &mut solid[y as usize * columns + x as usize];
                *spot = (*spot).max((f32::from(*dot) * strength) as u8);
            }
        }
    }
    solid
}

fn wrap(font: &FontRef, text: &str, size: f32, room: f32) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let longer = lines.last().map(|line| format!("{line} {word}"));
        match (lines.last_mut(), longer) {
            (Some(line), Some(longer)) if length(font, &longer, size) <= room => *line = longer,
            _ => lines.push(word.into()),
        }
    }
    lines
}

fn length(font: &FontRef, line: &str, size: f32) -> f32 {
    let font = font.as_scaled(size);
    line.chars().map(|c| font.h_advance(font.glyph_id(c))).sum()
}

fn place(font: &FontRef, line: &str, size: f32, left: f32, base: f32) -> Vec<Glyph> {
    let scaled = font.as_scaled(size);
    let mut x = left;
    line.chars()
        .map(|c| {
            let id = scaled.glyph_id(c);
            let glyph = id.with_scale_and_position(PxScale::from(size), point(x, base));
            x += scaled.h_advance(id);
            glyph
        })
        .collect()
}
