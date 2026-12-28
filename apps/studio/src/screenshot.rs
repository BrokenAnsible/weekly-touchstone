//! Saves screenshots without holding up the window or the camera.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use rune::Waker;
use touchstone_capture::Frame;
use touchstone_record::{default_screenshot_dir, save_screenshot};

use crate::feed::Feed;

/// Takes screenshots and collects a message about how each one went.
pub struct Screenshots {
    sender: Sender<String>,
    receiver: Receiver<String>,
    waker: Option<Waker>,
}

impl Screenshots {
    pub fn new() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            sender,
            receiver,
            waker: None,
        }
    }

    /// The waker tells the window that a message is ready.
    pub fn set_waker(&mut self, waker: Waker) {
        self.waker = Some(waker);
    }

    /// Grabs the frame on screen right now, then saves it in the background.
    pub fn take(&self, feed: &Feed) {
        let frame = feed.latest_frame();
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        thread::spawn(move || {
            let message = match save(frame.as_deref(), default_screenshot_dir().as_deref()) {
                Ok(path) => format!("Saved {}", path.display()),
                Err(error) => format!("Screenshot failed: {error}"),
            };
            // This only fails while the window is closing.
            let _ = sender.send(message);
            if let Some(waker) = waker {
                waker();
            }
        });
    }

    /// The newest message since the last call, if any.
    pub fn newest_message(&self) -> Option<String> {
        self.receiver.try_iter().last()
    }
}

fn save(frame: Option<&Frame>, dir: Option<&Path>) -> Result<PathBuf, Box<dyn Error>> {
    let frame = frame.ok_or("the camera is not running")?;
    let dir = dir.ok_or("could not find your Pictures folder")?;
    Ok(save_screenshot(&frame.to_rgb()?, dir)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_the_frame_at_full_size() {
        let dir = std::env::temp_dir().join(format!("touchstone-key-{}", std::process::id()));
        let frame = Frame {
            width: 4,
            height: 2,
            stride: 8,
            code: "YUYV".into(),
            data: vec![128; 16],
        };
        let saved = save(Some(&frame), Some(&dir)).unwrap();
        let exists = saved.is_file();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(exists);
    }

    #[test]
    fn no_camera_is_a_clear_error() {
        let error = save(None, Some(Path::new("unused"))).unwrap_err();
        assert_eq!(error.to_string(), "the camera is not running");
    }
}
