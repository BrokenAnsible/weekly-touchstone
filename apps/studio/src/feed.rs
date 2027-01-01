//! Reads the camera on its own thread, so the window never waits for it.

use std::error::Error;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rune::{Pixels, Waker};
use touchstone_capture::{Frame, RgbaImage, Source};
use touchstone_core::Kind;
use touchstone_cover::{Cover, Part};
use touchstone_curtain::Curtain;
use touchstone_overlay::{Anchor, Moving, Overlay, Placement};

use crate::cast::Cast;
use crate::mic::Mic;
use crate::playlist::Playlist;
use crate::recorder::Tape;
use crate::selector::Selector;

const RETRY_EVERY: Duration = Duration::from_secs(2);
const ROOM_SIZE: (u32, u32) = (1920, 1080);
const ROOM_COLOR: [u8; 4] = [38, 34, 48, 255];
const ROOM_EVERY: Duration = Duration::from_millis(33);
/// Without a new picture for this long, the curtain has to manage alone.
const QUIET: Duration = Duration::from_millis(250);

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

/// A frame before anything was put on top.
#[derive(Clone)]
pub struct CleanFrame {
    pub frame: Arc<Frame>,
    /// Part of the picture was covered, and here it is not.
    pub uncovered: bool,
}

/// The newest picture and how the camera is doing. Clones share everything.
#[derive(Clone)]
pub struct Feed {
    pub picture: Pixels,
    status: Arc<Mutex<Status>>,
    latest: Arc<Mutex<Option<Latest>>>,
    clean: Arc<Mutex<Option<(usize, CleanFrame)>>>,
    /// Frames per second the camera promised.
    fps: Arc<Mutex<Option<f64>>>,
    pub tape: Tape,
    /// Applied before anyone else sees a frame.
    pub cover: Cover,
    /// On top of what is covered, and part of the picture just the same.
    pub overlay: Overlay,
    pub cast: Cast,
    pub mic: Mic,
    /// Whether a webcam starts covered.
    pub caps: bool,
    /// The Green Room: in front of what is covered, but behind the overlay.
    pub curtain: Curtain,
    pub playlist: Playlist,
    /// When the last picture came from a device.
    lively: Arc<Mutex<Instant>>,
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
            clean: Arc::default(),
            fps: Arc::default(),
            tape: Tape::default(),
            cover,
            overlay: Overlay::default(),
            cast: Cast::default(),
            mic: Mic::default(),
            caps: true,
            curtain: Curtain::default(),
            playlist: Playlist::default(),
            lively: Arc::new(Mutex::new(Instant::now())),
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

    /// Like `latest_frame`, but only the game. There is none while the whole picture is hidden,
    /// because then you do not want it seen.
    pub fn clean_frame(&self, place: usize) -> Option<CleanFrame> {
        let clean = self.clean.lock().unwrap();
        let (from, clean) = clean.as_ref()?;
        (*from == place).then(|| clean.clone())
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
        if frame.is_none() {
            *self.clean.lock().unwrap() = None;
        }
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
    /// Empties the dressing room.
    pub fn undress(&self) {
        self.room.hide();
    }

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

    /// Keeps the curtain moving while a device is still starting, or is not even on.
    fn keep_curtain_moving(&self) {
        let feed = self.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(ROOM_EVERY);
                let is_quiet = feed.lively.lock().unwrap().elapsed() > QUIET;
                if !is_quiet || feed.hidden.load(Ordering::Relaxed) || feed.curtain.level() == 0.0 {
                    continue;
                }
                let alone = feed.curtain.alone(ROOM_SIZE);
                let mut image = alone.unwrap_or_else(|| {
                    let mut image = RgbaImage::new(ROOM_SIZE.0, ROOM_SIZE.1);
                    feed.curtain.draw(&mut image);
                    image
                });
                feed.overlay.draw(&mut image);
                feed.picture.set(ROOM_SIZE.0, ROOM_SIZE.1, image.into_raw());
            }
        });
    }

    /// Whether your microphone should be open. Nobody should hear you getting ready behind
    /// the curtain.
    pub fn is_on_air(&self, place: usize) -> bool {
        self.mic.is_on(place) && !self.curtain.is_down()
    }

    /// Reads whichever source is on. One that fails or is unplugged is tried again.
    pub fn start(&self, selector: Selector, waker: Waker) {
        self.keep_curtain_moving();
        let feed = self.clone();
        thread::spawn(move || {
            let mut before = None;
            loop {
                let place = selector.current();
                let source = selector.source();
                if before != Some(place) {
                    before = Some(place);
                    let webcam = |source: &Source| source.kind == Kind::Webcam;
                    match feed.caps && source.as_ref().is_some_and(webcam) {
                        true => feed.cover.put_cap_on(),
                        false => feed.cover.take_cap_off(),
                    }
                }
                let result = match source {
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
            let alone = self.curtain.alone((frame.width, frame.height));
            let mut clean = None;
            let (mut image, changed) = match alone {
                Some(image) => (image, true),
                None => {
                    // One damaged frame is not worth stopping for.
                    let Ok(mut image) = frame.to_rgba() else {
                        continue;
                    };
                    let covered = self.cover.draw(&mut image);
                    let curtained = self.curtain.draw(&mut image);
                    if !curtained && !self.cover.showing().parts.contains(&Part::Everything) {
                        clean = Some(CleanFrame {
                            frame: frame.clone(),
                            uncovered: covered,
                        });
                    }
                    (image, covered || curtained)
                }
            };
            *self.lively.lock().unwrap() = Instant::now();
            self.curtain.arrived(place);
            if self.overlay.draw(&mut image) || changed {
                // Better to miss a frame than to show what should be covered.
                let Ok(redrawn) = frame.redrawn(&image) else {
                    continue;
                };
                frame = Arc::new(redrawn);
            }
            let (width, height) = image.dimensions();
            self.set_latest(Some((place, frame.clone())));
            *self.clean.lock().unwrap() = clean.map(|clean| (place, clean));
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
