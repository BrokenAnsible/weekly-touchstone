//! Reads the camera on its own thread, so the window never waits for it.

use std::error::Error;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rune::{Pixels, Waker};
use touchstone_capture::{Frame, VideoSource, scan_video_devices};

use crate::recorder::Tape;

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Starting,
    Live {
        device: String,
        width: u32,
        height: u32,
        code: String,
        fps: f64,
    },
    Failed(String),
}

/// The newest picture and how the camera is doing. Clones share everything.
#[derive(Clone)]
pub struct Feed {
    pub picture: Pixels,
    status: Arc<Mutex<Status>>,
    /// The newest frame exactly as the camera sent it, for screenshots.
    latest: Arc<Mutex<Option<Arc<Frame>>>>,
    /// Frames per second the camera promised.
    fps: Arc<Mutex<Option<f64>>>,
    pub tape: Tape,
}

impl Feed {
    pub fn new() -> Self {
        Self {
            picture: Pixels::new(),
            status: Arc::new(Mutex::new(Status::Starting)),
            latest: Arc::default(),
            fps: Arc::default(),
            tape: Tape::default(),
        }
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    /// The newest frame, or `None` when the camera is not running.
    pub fn latest_frame(&self) -> Option<Arc<Frame>> {
        self.latest.lock().unwrap().clone()
    }

    pub fn fps(&self) -> Option<f64> {
        *self.fps.lock().unwrap()
    }

    fn set_latest(&self, frame: Option<Arc<Frame>>) {
        *self.latest.lock().unwrap() = frame;
    }

    fn set_status(&self, status: Status) {
        *self.status.lock().unwrap() = status;
    }

    /// Starts reading the first device found.
    pub fn start(&self, waker: Waker) {
        let feed = self.clone();
        thread::spawn(move || {
            if let Err(error) = feed.run(&waker) {
                feed.set_latest(None);
                feed.set_status(Status::Failed(error.to_string()));
                waker();
            }
        });
    }

    fn run(&self, waker: &Waker) -> Result<(), Box<dyn Error>> {
        let scan = scan_video_devices()?;
        let device = scan.devices.first().ok_or("No video device found")?;
        let mut source = VideoSource::open(&device.path)?;

        *self.fps.lock().unwrap() = Some(source.fps());

        let mut frames = 0;
        let mut since = Instant::now();
        loop {
            let frame = Arc::new(source.next_frame()?);
            let captured = Instant::now();
            // One damaged frame is not worth stopping for.
            let Ok(image) = frame.to_rgba() else { continue };
            let (width, height) = image.dimensions();
            self.set_latest(Some(frame.clone()));
            self.tape.push(&frame, captured);
            // Rune redraws by itself when the picture changes.
            self.picture.set(width, height, image.into_raw());

            frames += 1;
            let elapsed = since.elapsed();
            if elapsed >= Duration::from_secs(1) {
                self.set_status(Status::Live {
                    device: device.name.clone(),
                    width,
                    height,
                    code: frame.code.clone(),
                    fps: f64::from(frames) / elapsed.as_secs_f64(),
                });
                waker();
                frames = 0;
                since = Instant::now();
            }
        }
    }
}
