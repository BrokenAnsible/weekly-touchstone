//! Where an overlay sits and how big it is.

use serde::{Deserialize, Serialize};

const SMALLEST: f32 = 5.0;
const LARGEST: f32 = 200.0;
/// How much of it always stays in the picture, so it cannot get lost.
const IN_SIGHT: f32 = 0.15;

/// The point that stays put when the size changes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Anchor {
    BottomRight,
    BottomLeft,
    TopLeft,
    TopRight,
    Bottom,
    Left,
    Top,
    Right,
    Center,
}

impl Anchor {
    const ALL: [Self; 9] = [
        Self::BottomRight,
        Self::BottomLeft,
        Self::TopLeft,
        Self::TopRight,
        Self::Bottom,
        Self::Left,
        Self::Top,
        Self::Right,
        Self::Center,
    ];

    fn next(self) -> Self {
        let place = Self::ALL.iter().position(|anchor| *anchor == self);
        Self::ALL[(place.unwrap_or(0) + 1) % Self::ALL.len()]
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::BottomRight => "bottom right",
            Self::BottomLeft => "bottom left",
            Self::TopLeft => "top left",
            Self::TopRight => "top right",
            Self::Bottom => "bottom",
            Self::Left => "left",
            Self::Top => "top",
            Self::Right => "right",
            Self::Center => "center",
        }
    }

    /// How far across and down it is, from 0 to 1.
    fn share(self) -> (f32, f32) {
        let across = match self {
            Self::TopLeft | Self::Left | Self::BottomLeft => 0.0,
            Self::Top | Self::Center | Self::Bottom => 0.5,
            Self::TopRight | Self::Right | Self::BottomRight => 1.0,
        };
        let down = match self {
            Self::TopLeft | Self::Top | Self::TopRight => 0.0,
            Self::Left | Self::Center | Self::Right => 0.5,
            Self::BottomLeft | Self::Bottom | Self::BottomRight => 1.0,
        };
        (across, down)
    }
}

/// Every length is a percentage of the picture's height, so it looks the same whatever
/// size the picture has.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub anchor: Anchor,
    /// How tall it is.
    pub size: f32,
    /// How far it was moved away from its anchor.
    pub x: f32,
    pub y: f32,
    pub flipped: bool,
}

#[derive(Debug, Clone, Copy)]
pub enum Change {
    Move(f32, f32),
    Size(f32),
    NextAnchor,
    Flip,
}

impl Placement {
    /// Where something goes that has never been placed.
    pub fn first(full_frame: bool) -> Self {
        let (anchor, size) = match full_frame {
            true => (Anchor::Center, 100.0),
            false => (Anchor::BottomRight, 45.0),
        };
        Self {
            anchor,
            size,
            x: 0.0,
            y: 0.0,
            flipped: false,
        }
    }

    pub fn change(&mut self, change: Change) {
        match change {
            Change::Move(x, y) => {
                self.x += x;
                self.y += y;
            }
            Change::Size(by) => self.size = (self.size + by).clamp(SMALLEST, LARGEST),
            Change::NextAnchor => {
                (self.x, self.y) = (0.0, 0.0);
                self.anchor = self.anchor.next();
            }
            Change::Flip => self.flipped = !self.flipped,
        }
    }

    /// Its size in pixels. `shape` is its width divided by its height.
    pub fn pixels(&self, shape: f32, height: u32) -> (u32, u32) {
        let tall = height as f32 * self.size / 100.0;
        let whole = |length: f32| (length.round() as u32).max(1);
        (whole(tall * shape), whole(tall))
    }

    /// Its top left corner in the picture, which may lie outside it.
    pub fn corner(&self, size: (u32, u32), under: (u32, u32)) -> (i64, i64) {
        let (across, down) = self.anchor.share();
        let unit = under.1 as f32 / 100.0;
        let left = (under.0 as f32 - size.0 as f32) * across + self.x * unit;
        let top = (under.1 as f32 - size.1 as f32) * down + self.y * unit;
        (left.round() as i64, top.round() as i64)
    }

    pub fn keep_in_sight(&mut self, shape: f32, under: (u32, u32)) {
        let size = self.pixels(shape, under.1);
        let corner = self.corner(size, under);
        let fix = |corner: i64, size: u32, under: u32| {
            let visible = (size as f32 * IN_SIGHT) as i64;
            let nearest = corner.clamp(visible - i64::from(size), i64::from(under) - visible);
            (nearest - corner) as f32
        };
        let unit = under.1 as f32 / 100.0;
        self.x += fix(corner.0, size.0, under.0) / unit;
        self.y += fix(corner.1, size.1, under.1) / unit;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HD: (u32, u32) = (1920, 1080);

    #[test]
    fn growing_leaves_the_anchor_where_it_is() {
        for anchor in Anchor::ALL {
            let mut placement = Placement {
                anchor,
                ..Placement::first(false)
            };
            placement.change(Change::Move(-3.0, 4.0));
            let (across, down) = anchor.share();
            let spot = |placement: &Placement| {
                let size = placement.pixels(0.8, HD.1);
                let (left, top) = placement.corner(size, HD);
                let x = left as f32 + size.0 as f32 * across;
                (x, top as f32 + size.1 as f32 * down)
            };
            let before = spot(&placement);
            placement.change(Change::Size(30.0));
            let after = spot(&placement);
            assert!((before.0 - after.0).abs() <= 1.0, "{anchor:?}");
            assert!((before.1 - after.1).abs() <= 1.0, "{anchor:?}");
        }
    }

    #[test]
    fn it_can_hang_over_the_edge_but_not_get_lost() {
        let mut placement = Placement::first(false);
        for _ in 0..100 {
            placement.change(Change::Move(2.0, 2.0));
            placement.keep_in_sight(1.0, HD);
        }
        let size = placement.pixels(1.0, HD.1);
        let (left, top) = placement.corner(size, HD);
        assert!(left < 1920 && top < 1080, "{left} {top}");
        assert!(left > 1800 && top > 980, "{left} {top}");
        // The way back starts at once.
        placement.change(Change::Move(-2.0, 0.0));
        assert!(placement.corner(size, HD).0 < left);
    }

    #[test]
    fn it_survives_being_written_down() {
        let mut placement = Placement::first(false);
        placement.change(Change::Move(-2.0, 0.2));
        let text = serde_json::to_string(&placement).unwrap();
        assert!(text.contains("bottom_right"), "{text}");
        assert_eq!(serde_json::from_str::<Placement>(&text).unwrap(), placement);
    }
}
