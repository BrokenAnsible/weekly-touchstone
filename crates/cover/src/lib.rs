//! Covers parts of the picture so that nobody can read them. It changes the picture
//! itself, before anything else sees it, and cannot be undone.

mod blur;
mod words;

use std::sync::{Arc, Mutex};

pub use image::RgbaImage;

use blur::Area;
use words::Words;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Part {
    Top,
    Bottom,
    Right,
    Left,
    /// The whole picture, with some words on it.
    Everything,
}

impl Part {
    pub const ALL: [Self; 5] = [
        Self::Top,
        Self::Bottom,
        Self::Right,
        Self::Left,
        Self::Everything,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
            Self::Right => "right",
            Self::Left => "left",
            Self::Everything => "everything",
        }
    }
}

/// What is covered now.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Showing {
    pub parts: Vec<Part>,
    /// The words on the picture while everything is covered. May be empty.
    pub words: Option<String>,
    /// Everything is covered because a webcam was turned on, not because of a key.
    pub is_cap: bool,
}

/// Clones share the same state, so a key in the window reaches the camera at once.
#[derive(Clone)]
pub struct Cover(Arc<Mutex<State>>);

struct State {
    /// How far each strip reaches in, in percent.
    edge: u32,
    lines: Vec<String>,
    showing: Showing,
    /// The words shown last time, so they are not picked twice in a row.
    last: Option<String>,
    drawn: Option<Words>,
}

impl Cover {
    pub fn new(edge: u32, lines: Vec<String>) -> Self {
        Self(Arc::new(Mutex::new(State {
            edge,
            lines,
            showing: Showing::default(),
            last: None,
            drawn: None,
        })))
    }

    pub fn showing(&self) -> Showing {
        self.0.lock().unwrap().showing.clone()
    }

    /// Covers a part, or uncovers it if it already is.
    pub fn toggle(&self, part: Part) -> Showing {
        let mut state = self.0.lock().unwrap();
        let on = !state.showing.parts.contains(&part);
        match on {
            true => state.showing.parts.push(part),
            false => state.showing.parts.retain(|other| *other != part),
        }
        if part == Part::Everything {
            state.showing.is_cap = false;
            state.showing.words = on.then(|| pick(&state.lines, state.last.as_deref()));
            if on {
                state.last = state.showing.words.clone();
            }
        }
        state.showing.clone()
    }

    /// Covers everything, like the cap on a lens, until someone uncovers it.
    pub fn put_cap_on(&self) {
        if !self.showing().parts.contains(&Part::Everything) {
            self.toggle(Part::Everything);
            self.0.lock().unwrap().showing.is_cap = true;
        }
    }

    /// Does nothing if everything is covered for another reason.
    pub fn take_cap_off(&self) {
        if self.showing().is_cap {
            self.toggle(Part::Everything);
        }
    }

    /// Covers what should be covered. Returns whether the picture changed.
    pub fn draw(&self, picture: &mut RgbaImage) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.showing.parts.is_empty() {
            return false;
        }
        let (width, height) = picture.dimensions();
        let areas = state.showing.parts.iter();
        let areas: Vec<Area> = areas
            .map(|part| area(*part, width, height, state.edge))
            .collect();
        blur::blur(picture, &areas);
        if let Some(text) = state.showing.words.clone() {
            let fits = |words: &Words| words.is_for(&text, width, height);
            if !state.drawn.as_ref().is_some_and(fits) {
                state.drawn = Some(Words::new(&text, width, height));
            }
            if let Some(words) = &state.drawn {
                words.draw(picture);
            }
        }
        true
    }
}

fn area(part: Part, width: u32, height: u32, percent: u32) -> Area {
    let across = (width * percent).div_ceil(100).min(width);
    let down = (height * percent).div_ceil(100).min(height);
    let (x, y) = match part {
        Part::Top => (0..width, 0..down),
        Part::Bottom => (0..width, height - down..height),
        Part::Right => (width - across..width, 0..height),
        Part::Left => (0..across, 0..height),
        Part::Everything => (0..width, 0..height),
    };
    Area { x, y }
}

/// Any line but the last one, if there is a choice.
fn pick(lines: &[String], last: Option<&str>) -> String {
    let others: Vec<_> = lines
        .iter()
        .filter(|line| Some(line.as_str()) != last)
        .collect();
    match others.is_empty() {
        true => lines.first().cloned().unwrap_or_default(),
        false => others[fastrand::usize(..others.len())].clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Fine black and white stripes, which stand in for small text.
    fn stripes() -> RgbaImage {
        RgbaImage::from_fn(640, 360, |x, _| match x / 3 % 2 {
            0 => Rgba([255, 255, 255, 255]),
            _ => Rgba([0, 0, 0, 255]),
        })
    }

    /// The biggest step between neighbors, from 0 to 255.
    fn detail(picture: &RgbaImage, area: &Area) -> u8 {
        let mut most = 0;
        for y in area.y.clone() {
            for x in area.x.start + 1..area.x.end {
                let [a, b] = [x - 1, x].map(|x| picture.get_pixel(x, y).0[0]);
                most = most.max(a.abs_diff(b));
            }
        }
        most
    }

    #[test]
    fn a_cap_stays_until_it_is_taken_off() {
        let cover = Cover::new(15, vec!["Soon".into()]);
        cover.toggle(Part::Top);
        cover.put_cap_on();
        assert!(cover.showing().is_cap);
        assert_eq!(cover.showing().words.as_deref(), Some("Soon"));
        // The key takes it off, and the rest stays.
        cover.toggle(Part::Everything);
        assert_eq!(cover.showing().parts, [Part::Top]);
        assert!(!cover.showing().is_cap);
        cover.put_cap_on();
        cover.take_cap_off();
        assert_eq!(cover.showing().parts, [Part::Top]);
        // What someone covered on purpose is not uncovered.
        cover.toggle(Part::Everything);
        cover.put_cap_on();
        cover.take_cap_off();
        assert!(cover.showing().parts.contains(&Part::Everything));
    }

    #[test]
    fn a_covered_edge_has_no_detail_and_the_rest_is_untouched() {
        let before = stripes();
        for part in [Part::Top, Part::Bottom, Part::Right, Part::Left] {
            let cover = Cover::new(15, Vec::new());
            let mut picture = before.clone();
            assert!(!cover.draw(&mut picture));
            assert_eq!(picture, before);

            cover.toggle(part);
            assert!(cover.draw(&mut picture));
            let covered = area(part, 640, 360, 15);
            assert!(detail(&picture, &covered) < 12, "{part:?}");
            for (x, y, pixel) in picture.enumerate_pixels() {
                if !(covered.x.contains(&x) && covered.y.contains(&y)) {
                    assert_eq!(pixel, before.get_pixel(x, y));
                }
            }
            assert_eq!(cover.toggle(part), Showing::default());
        }
    }

    #[test]
    fn edges_can_be_combined() {
        let cover = Cover::new(20, Vec::new());
        cover.toggle(Part::Bottom);
        cover.toggle(Part::Left);
        let mut picture = stripes();
        cover.draw(&mut picture);
        assert!(detail(&picture, &area(Part::Bottom, 640, 360, 20)) < 12);
        assert!(detail(&picture, &area(Part::Left, 640, 360, 20)) < 12);
    }

    #[test]
    fn everything_comes_with_words_that_change() {
        let cover = Cover::new(15, vec!["one".into(), "two".into()]);
        let first = cover.toggle(Part::Everything).words.unwrap();
        let mut picture = stripes();
        cover.draw(&mut picture);
        let white = picture.pixels().filter(|p| p.0[0] == 255).count();
        assert!(white > 500, "{white} white pixels");
        assert!(
            detail(
                &picture,
                &Area {
                    x: 0..640,
                    y: 0..60
                }
            ) < 12
        );

        assert_eq!(cover.toggle(Part::Everything).words, None);
        assert_ne!(cover.toggle(Part::Everything).words.unwrap(), first);
    }

    #[test]
    fn no_words_is_fine() {
        let cover = Cover::new(15, Vec::new());
        assert_eq!(cover.toggle(Part::Everything).words.as_deref(), Some(""));
        assert!(cover.draw(&mut stripes()));
        assert!(cover.draw(&mut RgbaImage::new(2, 1)));
    }
}
