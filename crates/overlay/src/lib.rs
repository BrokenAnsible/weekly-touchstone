//! A picture on top of the picture, such as a character in the corner. Like everything
//! viewers see, it becomes part of what is recorded.

mod art;
mod placement;

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;

pub use image::RgbaImage;
pub use placement::{Anchor, Change, Placement};

use art::Art;

/// Every picture that can be used, by name. Makes the folder if it is not there, so there
/// is somewhere to put them.
pub fn pictures(folder: &Path) -> io::Result<Vec<PathBuf>> {
    fs::create_dir_all(folder)?;
    let mut pictures: Vec<PathBuf> = fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && (art::is(path, "png") || art::is(path, "svg")))
        .collect();
    pictures.sort_by_key(|path| name(path).to_lowercase());
    Ok(pictures)
}

/// The file's name, which is what its place is remembered by.
pub fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into()
}

/// Something that looks different from one moment to the next, such as a character.
pub trait Moving: Send + Sync {
    /// Its width divided by its height.
    fn shape(&self) -> f32;

    /// How it looks now, with colors multiplied by how solid they are. Never waits, so this
    /// may still have the size that was wanted before. Anything taller than asked for
    /// belongs above it.
    fn picture(&self, size: (u32, u32), flipped: bool) -> Arc<RgbaImage>;
}

/// What is on the picture now.
#[derive(Debug, Clone, PartialEq)]
pub struct Showing {
    pub name: String,
    pub placement: Placement,
    pub is_moving: bool,
}

/// Clones share the same state, so a key in the window reaches the camera at once.
#[derive(Clone, Default)]
pub struct Overlay(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    shown: Option<Shown>,
    /// Where each one was last left.
    places: HashMap<String, Placement>,
    /// The size of the picture underneath, once there has been one.
    under: Option<(u32, u32)>,
}

#[derive(Clone)]
struct Shown {
    name: String,
    placement: Placement,
    art: Look,
    /// The art at the size it is needed.
    drawn: Arc<RgbaImage>,
    drawn_flipped: bool,
}

#[derive(Clone)]
enum Look {
    Still(Arc<Art>),
    Moving(Arc<dyn Moving>),
}

impl Look {
    fn shape(&self) -> f32 {
        match self {
            Self::Still(art) => art.shape(),
            Self::Moving(moving) => moving.shape(),
        }
    }
}

impl Shown {
    /// Draws the art again if its size or direction is no longer right.
    fn refresh(&mut self, under: (u32, u32)) {
        let size = self.placement.pixels(self.art.shape(), under.1);
        let flipped = self.placement.flipped;
        match &self.art {
            Look::Moving(moving) => self.drawn = moving.picture(size, flipped),
            Look::Still(art) => {
                if self.drawn.dimensions() != size || flipped != self.drawn_flipped {
                    self.drawn = Arc::new(art.draw(size.0, size.1, flipped));
                    self.drawn_flipped = flipped;
                }
            }
        }
    }
}

impl Overlay {
    /// Takes over the places from last time.
    pub fn remember(&self, places: HashMap<String, Placement>) {
        self.0.lock().unwrap().places = places;
    }

    pub fn showing(&self) -> Option<Showing> {
        let state = self.0.lock().unwrap();
        state.shown.as_ref().map(|shown| Showing {
            name: shown.name.clone(),
            placement: shown.placement,
            is_moving: matches!(shown.art, Look::Moving(_)),
        })
    }

    /// Puts a picture where it was last left. Returns whether it has been placed before.
    pub fn show(&self, path: &Path) -> io::Result<bool> {
        let art = Art::load(path)?;
        let full_frame = art.full_frame;
        Ok(self.put_on(name(path), full_frame, Look::Still(Arc::new(art))))
    }

    /// The same for something that moves.
    pub fn show_moving(&self, name: &str, moving: Arc<dyn Moving>) -> bool {
        self.put_on(name.into(), false, Look::Moving(moving))
    }

    fn put_on(&self, name: String, full_frame: bool, art: Look) -> bool {
        let known = self.0.lock().unwrap().places.get(&name).copied();
        let placement = known.unwrap_or_else(|| Placement::first(full_frame));
        self.swap(Shown {
            name,
            placement,
            art,
            drawn: Arc::default(),
            drawn_flipped: false,
        });
        known.is_some()
    }

    pub fn hide(&self) {
        self.0.lock().unwrap().shown = None;
    }

    pub fn change(&self, change: Change) {
        let (shown, under) = {
            let state = self.0.lock().unwrap();
            (state.shown.clone(), state.under)
        };
        if let Some(mut shown) = shown {
            shown.placement.change(change);
            if let Some(under) = under {
                shown.placement.keep_in_sight(shown.art.shape(), under);
            }
            self.swap(shown);
        }
    }

    /// Puts it back where it was.
    pub fn place(&self, placement: Placement) {
        let shown = self.0.lock().unwrap().shown.clone();
        if let Some(shown) = shown {
            self.swap(Shown { placement, ..shown });
        }
    }

    /// Remembers where it is now.
    pub fn keep(&self) -> Option<Showing> {
        let showing = self.showing()?;
        let mut state = self.0.lock().unwrap();
        state.places.insert(showing.name.clone(), showing.placement);
        Some(showing)
    }

    /// Drawing the art can take a moment, so it happens before the camera has to wait.
    fn swap(&self, mut shown: Shown) {
        let under = self.0.lock().unwrap().under;
        if let Some(under) = under {
            shown.refresh(under);
        }
        self.0.lock().unwrap().shown = Some(shown);
    }

    /// Adds it to the picture. Returns whether anything changed.
    pub fn draw(&self, picture: &mut RgbaImage) -> bool {
        let under = picture.dimensions();
        let (drawn, corner) = {
            let mut state = self.0.lock().unwrap();
            state.under = Some(under);
            let Some(shown) = &mut state.shown else {
                return false;
            };
            // It moved, or another source with another size was chosen.
            shown.refresh(under);
            let size = shown.placement.pixels(shown.art.shape(), under.1);
            let (left, top) = shown.placement.corner(size, under);
            let above = i64::from(shown.drawn.height()) - i64::from(size.1);
            (shown.drawn.clone(), (left, top - above))
        };
        blend(picture, &drawn, corner)
    }
}

/// Lays `top`, whose colors are already multiplied by how solid they are, on the picture.
fn blend(picture: &mut RgbaImage, top: &RgbaImage, (left, up): (i64, i64)) -> bool {
    let (width, height) = (i64::from(picture.width()), i64::from(picture.height()));
    let (wide, tall) = (i64::from(top.width()), i64::from(top.height()));
    let (from, to) = (left.max(0), (left + wide).min(width));
    let (first, last) = (up.max(0), (up + tall).min(height));
    if from >= to || first >= last {
        return false;
    }
    let line = width as usize * 4;
    let rows =
        &mut picture.as_flat_samples_mut().samples[first as usize * line..last as usize * line];
    let threads = thread::available_parallelism().map_or(1, |count| count.get().min(8));
    let share = ((last - first) as usize).div_ceil(threads);
    thread::scope(|scope| {
        for (n, part) in rows.chunks_mut(share * line).enumerate() {
            scope.spawn(move || {
                for (row, below) in part.chunks_exact_mut(line).enumerate() {
                    let y = first - up + (n * share + row) as i64;
                    let start = ((y * wide + from - left) * 4) as usize;
                    let above = &top.as_raw()[start..][..(to - from) as usize * 4];
                    let below = &mut below[from as usize * 4..to as usize * 4];
                    let above = above.as_chunks::<4>().0;
                    for (below, above) in below.as_chunks_mut::<4>().0.iter_mut().zip(above) {
                        let rest = 255 - u32::from(above[3]);
                        for c in 0..3 {
                            let under = (u32::from(below[c]) * rest + 127) / 255;
                            below[c] = (under + u32::from(above[c])).min(255) as u8;
                        }
                    }
                }
            });
        }
    });
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const RED: Rgba<u8> = Rgba([255, 0, 0, 255]);
    const GRAY: Rgba<u8> = Rgba([100, 100, 100, 255]);
    const CLEAR: Rgba<u8> = Rgba([0, 0, 0, 0]);

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("touchstone-{name}-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        folder
    }

    fn under() -> RgbaImage {
        RgbaImage::from_pixel(1600, 900, GRAY)
    }

    /// The part of the picture that is not gray any more: left, top, right, bottom.
    fn changed(picture: &RgbaImage) -> (u32, u32, u32, u32) {
        let spots = picture.enumerate_pixels().filter(|(_, _, p)| **p != GRAY);
        spots.fold((9999, 9999, 0, 0), |(l, t, r, b), (x, y, _)| {
            (l.min(x), t.min(y), r.max(x + 1), b.max(y + 1))
        })
    }

    #[test]
    fn a_character_sits_in_the_corner_and_is_remembered() {
        let folder = folder("overlay");
        let path = folder.join("me.png");
        // Red on the left and half red on the right, with a clear border around it.
        let art = RgbaImage::from_fn(140, 240, |x, y| {
            match (20..120).contains(&x) && (20..220).contains(&y) {
                false => CLEAR,
                true if x < 70 => RED,
                true => Rgba([255, 0, 0, 128]),
            }
        });
        art.save(&path).unwrap();
        fs::write(folder.join("notes.txt"), "").unwrap();
        assert_eq!(pictures(&folder).unwrap(), std::slice::from_ref(&path));

        let overlay = Overlay::default();
        assert!(!overlay.draw(&mut under()));
        assert!(!overlay.show(&path).unwrap());
        let mut picture = under();
        assert!(overlay.draw(&mut picture));
        // 45% of the height, right in the corner, without its clear border.
        let (left, top, right, bottom) = changed(&picture);
        assert_eq!((right, bottom), (1600, 900));
        assert!(
            top.abs_diff(495) <= 2 && left.abs_diff(1398) <= 2,
            "{left} {top}"
        );
        assert_eq!(*picture.get_pixel(1430, 700), RED);
        let mixed = picture.get_pixel(1570, 700).0;
        assert!(
            mixed[0].abs_diff(178) <= 2 && mixed[1].abs_diff(50) <= 2,
            "{mixed:?}"
        );

        overlay.change(Change::Flip);
        overlay.change(Change::NextAnchor);
        let kept = overlay.keep().unwrap();
        assert_eq!(kept.placement.anchor, Anchor::BottomLeft);
        overlay.hide();
        assert!(!overlay.draw(&mut under()));

        assert!(overlay.show(&path).unwrap());
        let mut picture = under();
        overlay.draw(&mut picture);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(changed(&picture).0, 0);
        assert_eq!(*picture.get_pixel(170, 700), RED);
        assert_ne!(*picture.get_pixel(30, 700), RED);
    }

    #[test]
    fn a_drawing_is_sharp_at_any_size() {
        let folder = folder("overlay-svg");
        let path = folder.join("me.svg");
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 30 40">
            <rect x="10" y="10" width="10" height="20" fill="#f00"/></svg>"##;
        fs::write(&path, svg).unwrap();
        let overlay = Overlay::default();
        overlay.draw(&mut under());
        overlay.show(&path).unwrap();
        for _ in 0..11 {
            overlay.change(Change::Size(5.0));
        }
        let mut picture = under();
        overlay.draw(&mut picture);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(overlay.showing().unwrap().placement.size, 100.0);
        let (left, top, right, _) = changed(&picture);
        assert!(
            left.abs_diff(1150) <= 3 && top <= 2 && right == 1600,
            "{left} {top}"
        );
        assert_eq!(*picture.get_pixel(1160, 450), RED);
    }

    #[test]
    fn a_frame_covers_everything_exactly_as_drawn() {
        let folder = folder("overlay-frame");
        let path = folder.join("frame.png");
        let art = RgbaImage::from_fn(1920, 1080, |x, _| if x < 192 { RED } else { CLEAR });
        art.save(&path).unwrap();
        let overlay = Overlay::default();
        overlay.show(&path).unwrap();
        let mut picture = under();
        overlay.draw(&mut picture);
        fs::remove_dir_all(&folder).unwrap();
        let (left, top, right, bottom) = changed(&picture);
        assert_eq!((left, top, bottom), (0, 0, 900));
        assert!(right.abs_diff(160) <= 2, "{right}");
    }

    #[test]
    fn a_broken_file_says_so() {
        let folder = folder("overlay-broken");
        for name in ["me.png", "me.svg"] {
            let path = folder.join(name);
            fs::write(&path, "nothing").unwrap();
            assert!(Overlay::default().show(&path).is_err());
        }
        fs::remove_dir_all(&folder).unwrap();
    }
}
