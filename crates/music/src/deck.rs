//! Plays songs one after another, to the speakers and to whoever else is listening.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_capture::Monitor;
use touchstone_core::MusicMode;
use touchstone_media::{Decoder, music_gain, samples, song_decoder};

use crate::{next_song, songs, step_volume};

const RATE: u32 = 48_000;
const PIECE: Duration = Duration::from_millis(10);
const PIECE_BYTES: usize = RATE as usize / 100 * 2 * 4;
/// Later than this, do not try to catch up.
const TOO_LATE: Duration = Duration::from_millis(200);

/// A piece of music as it is played: 48 kHz stereo at full level, and how much it was
/// turned down for the speakers.
pub struct Heard<'a> {
    pub at: Instant,
    pub samples: &'a [f32],
    pub gain: f32,
}

/// What is worth writing down.
#[derive(Debug, Clone, PartialEq)]
pub enum Happened {
    Started { song: PathBuf, volume: u8 },
    Stopped,
    Volume(u8),
    Mode(MusicMode),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Playing {
    /// `None` when nothing is on.
    pub song: Option<PathBuf>,
    pub volume: u8,
    pub mode: MusicMode,
}

enum Command {
    Play(PathBuf),
    Stop,
    Next,
    Step { louder: bool },
    NextMode,
    Hush(bool),
}

/// Clones control the same deck.
#[derive(Clone)]
pub struct Deck {
    commands: Sender<Command>,
    state: Arc<Mutex<Playing>>,
}

impl Deck {
    /// `heard` gets every piece as it plays. `happened` is told about each change, with
    /// the moment it took effect.
    pub fn new(
        folder: Option<PathBuf>,
        mode: MusicMode,
        volume: u8,
        heard: impl Fn(Heard<'_>) + Send + 'static,
        happened: impl Fn(Happened, Instant) + Send + 'static,
    ) -> Self {
        let (commands, receiver) = mpsc::channel();
        let state = Arc::new(Mutex::new(Playing {
            song: None,
            volume,
            mode,
        }));
        let player = Player {
            folder,
            state: state.clone(),
            reel: None,
            next_due: Instant::now(),
            speakers: None,
            hushed: false,
            heard,
            happened,
        };
        thread::spawn(move || player.run(&receiver));
        Self { commands, state }
    }

    pub fn play(&self, song: PathBuf) {
        self.send(Command::Play(song));
    }

    pub fn stop(&self) {
        self.send(Command::Stop);
    }

    /// Skips to another song. In repeat mode that is the next one in the folder.
    pub fn next(&self) {
        self.send(Command::Next);
    }

    pub fn step_volume(&self, louder: bool) {
        self.send(Command::Step { louder });
    }

    pub fn next_mode(&self) {
        self.send(Command::NextMode);
    }

    /// Silences the speakers while the music goes on.
    pub fn hush(&self, hushed: bool) {
        self.send(Command::Hush(hushed));
    }

    pub fn playing(&self) -> Playing {
        self.state.lock().unwrap().clone()
    }

    fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

struct Reel {
    song: PathBuf,
    decoder: Decoder<Vec<f32>>,
    started: bool,
}

struct Player<H, W> {
    folder: Option<PathBuf>,
    state: Arc<Mutex<Playing>>,
    reel: Option<Reel>,
    next_due: Instant,
    speakers: Option<Monitor>,
    hushed: bool,
    heard: H,
    happened: W,
}

impl<H: Fn(Heard<'_>), W: Fn(Happened, Instant)> Player<H, W> {
    fn run(mut self, commands: &Receiver<Command>) {
        loop {
            let wait = match self.reel {
                Some(_) => Duration::from_millis(4),
                None => Duration::from_secs(3600),
            };
            match commands.recv_timeout(wait) {
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.play_what_is_due();
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Play(song) => self.open(song),
            Command::Stop => self.stop(),
            Command::Next => {
                let mode = match self.state.lock().unwrap().mode {
                    // Asking for the next song means not this one.
                    MusicMode::Repeat => MusicMode::Playlist,
                    mode => mode,
                };
                self.go_on(mode);
            }
            Command::Step { louder } => {
                let (before, after) = {
                    let mut state = self.state.lock().unwrap();
                    let before = state.volume;
                    state.volume = step_volume(before, louder);
                    (before, state.volume)
                };
                if before != after {
                    (self.happened)(Happened::Volume(after), Instant::now());
                }
            }
            Command::NextMode => {
                let mode = {
                    let mut state = self.state.lock().unwrap();
                    state.mode = state.mode.next();
                    state.mode
                };
                (self.happened)(Happened::Mode(mode), Instant::now());
            }
            Command::Hush(hushed) => self.hushed = hushed,
        }
    }

    fn open(&mut self, song: PathBuf) {
        self.reel = None;
        let decoder = song_decoder(&song)
            .and_then(|command| Decoder::start(command, PIECE_BYTES, 50, samples));
        match decoder {
            Ok(decoder) => {
                self.state.lock().unwrap().song = Some(song.clone());
                self.reel = Some(Reel {
                    song,
                    decoder,
                    started: false,
                });
            }
            Err(error) => {
                (self.happened)(Happened::Failed(error.to_string()), Instant::now());
                self.stop();
            }
        }
    }

    fn stop(&mut self) {
        self.reel = None;
        self.speakers = None;
        // Said even if nothing had started, since the last song may just have ended.
        if self.state.lock().unwrap().song.take().is_some() {
            (self.happened)(Happened::Stopped, Instant::now());
        }
    }

    /// Moves on from the song that is playing.
    fn go_on(&mut self, mode: MusicMode) {
        let Some(reel) = &self.reel else { return };
        let found = self.folder.as_deref().and_then(|folder| songs(folder).ok());
        let next = next_song(mode, &found.unwrap_or_default(), &reel.song, fastrand_below);
        match next {
            Some(song) => self.open(song),
            None => self.stop(),
        }
    }

    fn play_what_is_due(&mut self) {
        let now = Instant::now();
        while let Some(reel) = &mut self.reel {
            if reel.started && self.next_due > now {
                return;
            }
            let piece = match reel.decoder.items.try_recv() {
                Ok(piece) => piece,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) if reel.started => {
                    let mode = self.state.lock().unwrap().mode;
                    self.go_on(mode);
                    continue;
                }
                Err(TryRecvError::Disconnected) => {
                    let problem = format!("cannot play {}", reel.song.display());
                    (self.happened)(Happened::Failed(problem), now);
                    self.stop();
                    return;
                }
            };
            // Carry straight on from the last song, unless that is long past.
            if self.next_due + TOO_LATE < now {
                self.next_due = now;
            }
            let volume = self.state.lock().unwrap().volume;
            if !reel.started {
                reel.started = true;
                let song = reel.song.clone();
                (self.happened)(Happened::Started { song, volume }, self.next_due);
            }
            let gain = music_gain(volume);
            (self.heard)(Heard {
                at: self.next_due,
                samples: &piece,
                gain,
            });
            self.next_due += PIECE;
            if self.hushed {
                self.speakers = None;
            } else {
                if self.speakers.is_none() {
                    // Without speakers it can still be recorded.
                    self.speakers = Monitor::steady(RATE).ok();
                }
                if let Some(speakers) = &self.speakers {
                    let quieter: Vec<f32> = piece.iter().map(|sample| sample * gain).collect();
                    speakers.play(&quieter);
                }
            }
        }
    }
}

fn fastrand_below(count: usize) -> usize {
    fastrand::usize(..count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use touchstone_media::{Running, ffmpeg};

    #[test]
    fn plays_a_playlist_in_real_time() {
        let dir = std::env::temp_dir().join(format!("touchstone-deck-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, pitch) in [("a.wav", 300), ("b.wav", 600)] {
            let mut make = ffmpeg();
            make.stdin(Stdio::null())
                .args(["-f", "lavfi", "-i"])
                .arg(format!("sine=frequency={pitch}:duration=0.6"))
                .arg(dir.join(name));
            Running::start(&mut make).unwrap().wait().unwrap();
        }
        let events = Arc::new(Mutex::new(Vec::new()));
        let pieces = Arc::new(Mutex::new(Vec::new()));
        let (log, played) = (events.clone(), pieces.clone());
        let deck = Deck::new(
            Some(dir.clone()),
            MusicMode::Playlist,
            25,
            move |heard| played.lock().unwrap().push((heard.at, heard.gain)),
            move |what, _| log.lock().unwrap().push(what),
        );
        deck.hush(true);
        deck.play(dir.join("a.wav"));
        thread::sleep(Duration::from_millis(1000));
        deck.step_volume(true);
        thread::sleep(Duration::from_millis(1000));
        deck.stop();
        thread::sleep(Duration::from_millis(100));
        std::fs::remove_dir_all(&dir).unwrap();

        let songs: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .map(|event| match event {
                Happened::Started { song, volume } => format!("{} {volume}", crate::title(song)),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(songs[..2], ["a 25", "b 25"], "{songs:?}");
        assert!(songs.contains(&"Volume(50)".into()), "{songs:?}");
        assert_eq!(songs.last().unwrap(), "Stopped");
        assert_eq!(deck.playing().song, None);

        // Time only ever moves forward, about as fast as the clock.
        let pieces = pieces.lock().unwrap();
        assert!(pieces.windows(2).all(|p| p[1].0 >= p[0].0 + PIECE / 2));
        assert!(
            (100..=205).contains(&pieces.len()),
            "{} pieces",
            pieces.len()
        );
    }

    #[test]
    fn a_file_that_is_not_a_song_stops_with_a_reason() {
        let path = std::env::temp_dir().join(format!("touchstone-bad-{}.mp3", std::process::id()));
        std::fs::write(&path, "not music").unwrap();
        let events = Arc::new(Mutex::new(Vec::new()));
        let log = events.clone();
        let deck = Deck::new(
            None,
            MusicMode::Repeat,
            25,
            |_| {},
            move |what, _| {
                log.lock().unwrap().push(what);
            },
        );
        deck.play(path.clone());
        thread::sleep(Duration::from_millis(700));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(events.lock().unwrap()[0], Happened::Failed(_)));
        assert_eq!(deck.playing().song, None);
    }
}
