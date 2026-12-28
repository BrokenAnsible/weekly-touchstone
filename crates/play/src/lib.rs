//! Plays part of a video on a loop, with sound.

mod reel;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use touchstone_capture::Monitor;

use reel::{Reel, SOUND_RATE};

/// Every picture comes out this size, with black bars if the shape differs.
pub const WIDTH: u32 = 960;
pub const HEIGHT: u32 = 540;

/// What to play. It runs from `from_ms` to `end_ms`, then loops back to `start_ms`.
#[derive(Debug, Clone, PartialEq)]
pub struct Loop {
    pub video: PathBuf,
    pub fps: f64,
    pub from_ms: i64,
    pub start_ms: i64,
    pub end_ms: i64,
}

enum Command {
    Play(Loop),
    Pause,
    Resume,
    Stop,
}

/// Plays on a thread of its own. Pictures go to the function given to `new`.
pub struct Player {
    commands: Sender<Command>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    position_ms: AtomicI64,
    playing: AtomicBool,
}

impl Player {
    /// `show` gets each picture as RGBA. `failed` gets the reason if playing fails.
    pub fn new(
        show: impl Fn(Vec<u8>) + Send + 'static,
        failed: impl Fn(String) + Send + 'static,
    ) -> Self {
        let (commands, receiver) = mpsc::channel();
        let shared = Arc::new(Shared::default());
        let theirs = shared.clone();
        thread::spawn(move || run(&receiver, &theirs, &show, &failed));
        Self { commands, shared }
    }

    pub fn play(&self, what: Loop) {
        self.shared
            .position_ms
            .store(what.from_ms, Ordering::Relaxed);
        self.shared.playing.store(true, Ordering::Relaxed);
        self.send(Command::Play(what));
    }

    pub fn toggle_pause(&self) {
        let was_playing = self.shared.playing.fetch_xor(true, Ordering::Relaxed);
        self.send(match was_playing {
            true => Command::Pause,
            false => Command::Resume,
        });
    }

    /// Stops and lets go of the video and the speakers.
    pub fn stop(&self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        self.send(Command::Stop);
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Relaxed)
    }

    /// Where in the video the picture is from.
    pub fn position_ms(&self) -> i64 {
        self.shared.position_ms.load(Ordering::Relaxed)
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

fn run(
    commands: &Receiver<Command>,
    shared: &Shared,
    show: &impl Fn(Vec<u8>),
    failed: &impl Fn(String),
) {
    let mut current: Option<Loop> = None;
    let mut reel: Option<Reel> = None;
    let mut speakers: Option<Monitor> = None;
    loop {
        // Check often enough for smooth video, or just wait if there is none.
        let wait = match reel {
            Some(_) => Duration::from_millis(4),
            None => Duration::from_secs(3600),
        };
        let mut start_from = None;
        match commands.recv_timeout(wait) {
            Ok(first) => {
                // While a key is held down, only the newest request matters.
                for command in std::iter::once(first).chain(commands.try_iter()) {
                    match command {
                        Command::Play(what) => {
                            start_from = Some(what.from_ms);
                            current = Some(what);
                        }
                        Command::Pause => {
                            start_from = None;
                            reel = None;
                        }
                        Command::Resume => {
                            start_from = Some(shared.position_ms.load(Ordering::Relaxed));
                        }
                        Command::Stop => {
                            start_from = None;
                            reel = None;
                            current = None;
                            speakers = None;
                        }
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }

        if let Some(reel) = &mut reel
            && start_from.is_none()
        {
            let tick = reel.tick();
            if let Some(speakers) = &speakers {
                speakers.play(&tick.sound);
            }
            if let Some(picture) = tick.picture {
                shared
                    .position_ms
                    .store(reel.position_ms(), Ordering::Relaxed);
                show(picture);
            }
            if tick.ended {
                if !reel.has_shown_anything() {
                    // Going round again would fail the same way, forever.
                    shared.playing.store(false, Ordering::Relaxed);
                    failed("could not play this video".into());
                } else {
                    start_from = current.as_ref().map(|what| what.start_ms);
                }
            }
            if tick.ended && start_from.is_none() {
                current = None;
            }
        }
        if current.is_none() {
            reel = None;
        }

        if let (Some(from_ms), Some(what)) = (start_from, &current) {
            // Close the old one first, so two never run at once.
            drop(reel.take());
            // Playing silently is better than not playing.
            speakers = speakers.or_else(|| Monitor::open(SOUND_RATE).ok());
            let from_ms = match from_ms < what.end_ms {
                true => from_ms,
                false => what.start_ms,
            };
            match Reel::open(what, from_ms) {
                Ok(opened) => reel = Some(opened),
                Err(error) => {
                    shared.playing.store(false, Ordering::Relaxed);
                    failed(error.to_string());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::sync::Mutex;
    use std::time::Instant;
    use touchstone_media::{Encoder, Running, ffmpeg};

    fn make_video(name: &str) -> PathBuf {
        let name = format!("touchstone-{name}-{}.mkv", std::process::id());
        let path = std::env::temp_dir().join(name);
        let mut make = ffmpeg();
        make.stdin(Stdio::null())
            .args(["-f", "lavfi", "-i"])
            .arg("testsrc2=size=320x180:rate=30:duration=3")
            .args(["-f", "lavfi", "-i", "sine=duration=3", "-c:a", "flac"])
            .args(Encoder::X264.output_args("null", 30))
            .arg(&path);
        Running::start(&mut make).unwrap().wait().unwrap();
        path
    }

    #[test]
    fn plays_the_span_in_real_time_and_loops() {
        let path = make_video("play");
        let pictures = Arc::new(Mutex::new(Vec::new()));
        let seen = pictures.clone();
        let player = Player::new(
            move |picture| seen.lock().unwrap().push((Instant::now(), picture.len())),
            |error| panic!("{error}"),
        );
        player.play(Loop {
            video: path.clone(),
            fps: 30.0,
            from_ms: 1500,
            start_ms: 1000,
            end_ms: 2000,
        });
        let mut positions = Vec::new();
        for _ in 0..300 {
            thread::sleep(Duration::from_millis(10));
            positions.push(player.position_ms());
        }
        player.toggle_pause();
        thread::sleep(Duration::from_millis(50));
        let count = pictures.lock().unwrap().len();
        thread::sleep(Duration::from_millis(200));
        assert_eq!(
            pictures.lock().unwrap().len(),
            count,
            "still playing after a pause"
        );
        player.stop();
        std::fs::remove_file(&path).unwrap();

        assert!(
            positions.iter().all(|p| (1000..2000).contains(p)),
            "{positions:?}"
        );
        assert!(positions.windows(2).any(|p| p[1] < p[0]), "never looped");
        assert!((40..=95).contains(&count), "{count} pictures in 3 seconds");
        let size = (WIDTH * HEIGHT * 4) as usize;
        assert!(pictures.lock().unwrap().iter().all(|(_, len)| *len == size));
    }

    #[test]
    fn a_missing_video_is_reported_once() {
        let errors = Arc::new(Mutex::new(Vec::new()));
        let seen = errors.clone();
        let player = Player::new(|_| {}, move |error| seen.lock().unwrap().push(error));
        player.play(Loop {
            video: "does-not-exist.mkv".into(),
            fps: 30.0,
            from_ms: 0,
            start_ms: 0,
            end_ms: 1000,
        });
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(errors.lock().unwrap().len(), 1);
        assert!(!player.is_playing());
    }
}
