//! Reads the camera on its own thread, so the window never waits for it.

use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rune::{Pixels, Waker};
use touchstone_capture::{Frame, RgbaImage, Source};
use touchstone_cover::Cover;
use touchstone_overlay::{Anchor, Moving, Overlay, Placement};

use crate::cast::Cast;
use crate::recorder::Tape;
use crate::selector::Selector;

const RETRY_EVERY: Duration = Duration::from_secs(2);
const ROOM_SIZE: (u32, u32) = (1920, 1080);
const ROOM_COLOR: [u8; 4] = [38, 34, 48, 255];
const ROOM_EVERY: Duration = Duration::from_millis(33);

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Starting,
    DressingRoom,
    Live {
        device: String,
        width: u32,
        height: u32,
        code: String,
        fps: f64,
    },
    Failed(String),
}

/// The newest frame as it may be shown, and the place of its source.
type Latest = (usize, Arc<Frame>);

/// The newest picture and how the camera is doing. Clones share everything.
#[derive(Clone)]
pub struct Feed {
    pub picture: Pixels,
    status: Arc<Mutex<Status>>,
    latest: Arc<Mutex<Option<Latest>>>,
    /// Frames per second the camera promised.
    fps: Arc<Mutex<Option<f64>>>,
    pub tape: Tape,
    /// Applied before anyone else sees a frame.
    pub cover: Cover,
    /// On top of what is covered, and part of the picture just the same.
    pub overlay: Overlay,
    pub cast: Cast,
    /// The character in the dressing room.
    room: Overlay,
    hidden: Arc<AtomicBool>,
}

impl Feed {
    pub fn new(cover: Cover) -> Self {
        Self {
            picture: Pixels::new(),
            status: Arc::new(Mutex::new(Status::Starting)),
            latest: Arc::default(),
            fps: Arc::default(),
            tape: Tape::default(),
            cover,
            overlay: Overlay::default(),
            cast: Cast::default(),
            room: Overlay::default(),
            hidden: Arc::default(),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// The newest frame from the source at `place`, or `None` when it is not running. A
    /// late frame from the source before it does not count.
    pub fn latest_frame(&self, place: usize) -> Option<Arc<Frame>> {
        let latest = self.latest.lock().unwrap();
        let (from, frame) = latest.as_ref()?;
        (*from == place).then(|| frame.clone())
    }

    /// Stops preparing pictures that nobody can see. The camera keeps running, so the
    /// preview is back at once.
    pub fn hide(&self, hidden: bool) {
        self.hidden.store(hidden, Ordering::Relaxed);
    }

    pub fn fps(&self) -> Option<f64> {
        *self.fps.lock().unwrap()
    }

    fn set_latest(&self, frame: Option<Latest>) {
        *self.latest.lock().unwrap() = frame;
    }

    fn set_status(&self, status: Status) {
        *self.status.lock().unwrap() = status;
    }

    /// Lets a character into the dressing room, large and in the middle.
    pub fn dress(&self, name: &str, moving: Arc<dyn Moving>) {
        self.room.show_moving(name, moving);
        self.room.place(Placement {
            anchor: Anchor::Bottom,
            size: 94.0,
            ..Placement::first(false)
        });
    }

    /// Shows only the character. No camera is on, and nothing here can be captured.
    fn run_room(&self, place: usize, selector: &Selector, waker: &Waker) {
        self.set_status(Status::DressingRoom);
        waker();
        let empty = {
            let pixels = ROOM_COLOR.repeat((ROOM_SIZE.0 * ROOM_SIZE.1) as usize);
            RgbaImage::from_raw(ROOM_SIZE.0, ROOM_SIZE.1, pixels).expect("it has this size")
        };
        while selector.current() == place {
            if !self.hidden.load(Ordering::Relaxed) {
                let mut image = empty.clone();
                self.room.draw(&mut image);
                self.picture.set(ROOM_SIZE.0, ROOM_SIZE.1, image.into_raw());
            }
            selector.wait_for_change(place, ROOM_EVERY);
        }
    }

    /// Forgets the source that was on, so nothing can be captured from it any more.
    pub fn clear(&self) {
        self.set_latest(None);
        *self.fps.lock().unwrap() = None;
        self.set_status(Status::Starting);
    }

    /// Reads whichever source is on. One that fails or is unplugged is tried again.
    pub fn start(&self, selector: Selector, waker: Waker) {
        let feed = self.clone();
        thread::spawn(move || {
            loop {
                let place = selector.current();
                let result = match selector.source() {
                    Some(source) if source.is_dressing_room() => {
                        feed.run_room(place, &selector, &waker);
                        Ok(())
                    }
                    Some(source) => feed.run(&source, place, &selector, &waker),
                    None => Err("no video device found. Run `touchstone setup` for help".into()),
                };
                if let Err(error) = result
                    && selector.current() == place
                {
                    feed.clear();
                    feed.set_status(Status::Failed(error.to_string()));
                    waker();
                    selector.wait_for_change(place, RETRY_EVERY);
                }
            }
        });
    }

    /// Returns when another source is chosen.
    fn run(
        &self,
        chosen: &Source,
        place: usize,
        selector: &Selector,
        waker: &Waker,
    ) -> Result<(), Box<dyn Error>> {
        let device = chosen.video_device()?;
        let mut source = chosen.open_video()?;

        *self.fps.lock().unwrap() = Some(source.fps());

        let mut frames = 0;
        let mut since = Instant::now();
        loop {
            let (frame, captured) = source.next_timed_frame()?;
            let mut frame = Arc::new(frame);
            if selector.current() != place {
                return Ok(());
            }
            if self.hidden.load(Ordering::Relaxed) {
                frames = 0;
                since = captured;
                continue;
            }
            // One damaged frame is not worth stopping for.
            let Ok(mut image) = frame.to_rgba() else {
                continue;
            };
            let covered = self.cover.draw(&mut image);
            if self.overlay.draw(&mut image) || covered {
                // Better to miss a frame than to show what should be covered.
                let Ok(redrawn) = frame.redrawn(&image) else {
                    continue;
                };
                frame = Arc::new(redrawn);
            }
            let (width, height) = image.dimensions();
            self.set_latest(Some((place, frame.clone())));
            self.tape.push(&frame, captured);
            // Rune redraws by itself when the picture changes.
            self.picture.set(width, height, image.into_raw());

            frames += 1;
            let elapsed = since.elapsed();
            if elapsed >= Duration::from_secs(1) {
                self.set_status(Status::Live {
                    device: device.short_name(),
                    width,
                    height,
                    // What the device sends, not what we turn it into.
                    code: match device.sends_stream() {
                        true => "H.264".into(),
                        false => frame.code.clone(),
                    },
                    fps: f64::from(frames) / elapsed.as_secs_f64(),
                });
                waker();
                frames = 0;
                since = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_late_frame_from_another_source_does_not_count() {
        let feed = Feed::new(Cover::new(15, Vec::new()));
        let frame = Frame {
            width: 2,
            height: 1,
            stride: 4,
            code: "YUYV".into(),
            hd_colors: false,
            data: vec![0; 4],
        };
        feed.set_latest(Some((0, Arc::new(frame))));
        assert!(feed.latest_frame(0).is_some());
        assert!(feed.latest_frame(1).is_none());
    }
}
