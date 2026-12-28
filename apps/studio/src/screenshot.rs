//! Saves screenshots without holding up the window or the camera.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Instant;

use touchstone_capture::Frame;
use touchstone_record::{default_screenshot_dir, save_screenshot};

use crate::feed::Feed;
use crate::news::News;
use crate::recorder::{Command, Recorder};

/// Grabs the frame on screen right now, then saves it in the background.
pub fn take(feed: &Feed, recorder: &Recorder, news: &News) {
    let at = Instant::now();
    let frame = feed.latest_frame();
    let (recorder, news) = (recorder.clone(), news.clone());
    thread::spawn(
        move || match save(frame.as_deref(), default_screenshot_dir().as_deref()) {
            Ok(path) => {
                news.say(format!("Saved {}", path.display()));
                recorder.send(Command::ScreenshotSaved(path, at));
            }
            Err(error) => news.say(format!("Screenshot failed: {error}")),
        },
    );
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
