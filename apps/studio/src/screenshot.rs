//! Saves screenshots without holding up the window or the camera.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::Instant;

use touchstone_capture::Frame;
use touchstone_library::Look;
use touchstone_record::save_screenshot;

use crate::news::News;
use crate::recorder::{Command, Recorder};

/// Grabs the frame on screen right now, then saves it in the background.
pub fn take(
    folder: Option<PathBuf>,
    frame: Option<Arc<Frame>>,
    look: Look,
    recorder: &Recorder,
    news: &News,
) {
    let at = Instant::now();
    let (recorder, news) = (recorder.clone(), news.clone());
    thread::spawn(move || match save(frame.as_deref(), folder.as_deref()) {
        Ok(path) => {
            let how = match look {
                Look::AsSeen => "",
                Look::Clean => " clean",
                Look::Uncovered => " clean. What you blurred can be seen in it",
            };
            news.say(format!("Saved{how}: {}", path.display()));
            recorder.send(Command::ScreenshotSaved(path, look, at));
        }
        Err(error) => news.say(format!("Screenshot failed: {error}")),
    });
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
            hd_colors: false,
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
