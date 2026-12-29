//! A blur too strong to read through. The picture is averaged into a coarse grid, and
//! only the grid is drawn, so the detail is really gone.

use std::ops::Range;
use std::thread;

use image::RgbaImage;

/// Patches from top to bottom. Text would have to be taller than one to survive.
const PATCHES: usize = 22;
const SMALLEST_PATCH: usize = 8;
/// How much light gets through, out of 256. Slightly dark, so it reads as frosted glass.
const LIGHT: u32 = 210;

#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub x: Range<u32>,
    pub y: Range<u32>,
}

pub fn blur(picture: &mut RgbaImage, areas: &[Area]) {
    let (width, height) = (picture.width() as usize, picture.height() as usize);
    if width == 0 || height == 0 {
        return;
    }
    let patch = (height / PATCHES).max(SMALLEST_PATCH);
    let grid = Grid::of(picture, patch);
    let across = Steps::new(width, patch, grid.columns);
    let down = Steps::new(height, patch, grid.rows);

    let threads = threads();
    let rows = height.div_ceil(threads);
    thread::scope(|scope| {
        for (n, part) in picture.chunks_mut(rows * width * 4).enumerate() {
            let (grid, across, down) = (&grid, &across, &down);
            scope.spawn(move || {
                let mut colors = vec![[0; 3]; grid.columns];
                for (row, pixels) in part.chunks_exact_mut(width * 4).enumerate() {
                    let y = n * rows + row;
                    let inside = |area: &&Area| area.y.contains(&(y as u32));
                    let mut inside = areas.iter().filter(inside).peekable();
                    if inside.peek().is_none() {
                        continue;
                    }
                    grid.mix_rows(down.0[y], &mut colors);
                    for area in inside {
                        let (from, to) = (area.x.start as usize, area.x.end as usize);
                        let pixels = pixels[from * 4..to * 4].as_chunks_mut::<4>().0;
                        for (pixel, step) in pixels.iter_mut().zip(&across.0[from..to]) {
                            let (a, b) = (colors[step.first], colors[step.second]);
                            for c in 0..3 {
                                let mixed = a[c] * (256 - step.share) + b[c] * step.share;
                                pixel[c] = (((mixed >> 8) * LIGHT) >> 16) as u8;
                            }
                        }
                    }
                }
            });
        }
    });
}

pub fn threads() -> usize {
    thread::available_parallelism().map_or(1, |count| count.get().min(8))
}

/// The average color of each patch.
struct Grid {
    columns: usize,
    rows: usize,
    colors: Vec<[u32; 3]>,
}

impl Grid {
    fn of(picture: &RgbaImage, patch: usize) -> Self {
        let (width, height) = (picture.width() as usize, picture.height() as usize);
        let (columns, rows) = (width.div_ceil(patch), height.div_ceil(patch));
        let mut colors = vec![[0; 3]; columns * rows];
        let per_thread = rows.div_ceil(threads());
        thread::scope(|scope| {
            let parts = colors.chunks_mut(per_thread * columns);
            let pixels = picture.chunks(per_thread * patch * width * 4);
            for (colors, pixels) in parts.zip(pixels) {
                scope.spawn(move || {
                    let bands = pixels.chunks(patch * width * 4);
                    for (colors, band) in colors.chunks_mut(columns).zip(bands) {
                        average(colors, band, width, patch);
                    }
                });
            }
        });
        Self {
            columns,
            rows,
            colors,
        }
    }

    /// The colors along one row of the picture.
    fn mix_rows(&self, step: Step, colors: &mut [[u32; 3]]) {
        let row = |n: usize| &self.colors[n * self.columns..][..self.columns];
        let pairs = row(step.first).iter().zip(row(step.second));
        for (color, (a, b)) in colors.iter_mut().zip(pairs) {
            for c in 0..3 {
                color[c] = a[c] * (256 - step.share) + b[c] * step.share;
            }
        }
    }
}

fn average(colors: &mut [[u32; 3]], band: &[u8], width: usize, patch: usize) {
    let lines = (band.len() / (width * 4)) as u32;
    for line in band.chunks_exact(width * 4) {
        for (color, pixels) in colors.iter_mut().zip(line.chunks(patch * 4)) {
            for pixel in pixels.as_chunks::<4>().0 {
                for c in 0..3 {
                    color[c] += u32::from(pixel[c]);
                }
            }
        }
    }
    for (n, color) in colors.iter_mut().enumerate() {
        let across = patch.min(width - n * patch) as u32;
        *color = color.map(|sum| sum / (lines * across).max(1));
    }
}

/// Where a pixel lies between the middles of two patches.
#[derive(Clone, Copy)]
struct Step {
    first: usize,
    second: usize,
    /// How much of the second one, out of 256.
    share: u32,
}

struct Steps(Vec<Step>);

impl Steps {
    fn new(length: usize, patch: usize, count: usize) -> Self {
        let step = |at: usize| {
            let from_middle = (at * 2 + 1).saturating_sub(patch);
            let first = (from_middle / (patch * 2)).min(count - 1);
            Step {
                first,
                second: (first + 1).min(count - 1),
                share: (from_middle % (patch * 2) * 256 / (patch * 2)) as u32,
            }
        };
        Self((0..length).map(step).collect())
    }
}
