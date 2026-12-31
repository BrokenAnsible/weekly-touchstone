//! Plays songs one after another, to the speakers and to whoever else is listening.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_capture::Monitor;
use touchstone_core::MusicMode;
use touchstone_media::{Decoder, intro_decoder, music_gain, samples, song_decoder};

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
    PlayIntro(PathBuf, f64),
    Stop,
    Next,
    Step { louder: bool },
    NextMode,
    Hush(bool),
    UseList(List),
    Follow(Share),
}

/// Gives the songs of a playlist, in order.
type List = Box<dyn Fn() -> Vec<PathBuf> + Send>;
/// Says how much of the music should be heard now, from 0 to 1.
type Share = Box<dyn Fn() -> f32 + Send>;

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
            list: None,
            share: Box::new(|| 1.0),
            heard,
            happened,
        };
        thread::spawn(move || player.run(&receiver));
        Self { commands, state }
    }

    pub fn play(&self, song: PathBuf) {
        self.send(Command::Play(song));
    }

    /// Plays the first seconds of a video's sound, just as loud as it is, and then the
    /// playlist from the top.
    pub fn play_intro(&self, video: PathBuf, seconds: f64) {
        self.send(Command::PlayIntro(video, seconds));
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

    /// Goes through these songs instead of the ones in the folder.
    pub fn use_list(&self, list: impl Fn() -> Vec<PathBuf> + Send + 'static) {
        self.send(Command::UseList(Box::new(list)));
    }

    /// Lets something else fade the music, for the speakers and for recordings. While
    /// nothing should be heard the song waits where it is.
    pub fn follow(&self, share: impl Fn() -> f32 + Send + 'static) {
        self.send(Command::Follow(Box::new(share)));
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
    /// Its volume is not for us to change.
    is_intro: bool,
}

struct Player<H, W> {
    folder: Option<PathBuf>,
    state: Arc<Mutex<Playing>>,
    reel: Option<Reel>,
    next_due: Instant,
    speakers: Option<Monitor>,
    hushed: bool,
    list: Option<List>,
    share: Share,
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
            Command::Play(song) => self.open(song, None),
            Command::PlayIntro(video, seconds) => {
                // Judging how loud a song is takes a moment, so do that ahead of time.
                if let Some(first) = self
                    .list
                    .as_ref()
                    .and_then(|list| list().into_iter().next())
                {
                    thread::spawn(move || drop(song_decoder(&first)));
                }
                self.open(video, Some(seconds));
            }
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
            Command::UseList(list) => self.list = Some(list),
            Command::Follow(share) => self.share = share,
        }
    }

    fn open(&mut self, song: PathBuf, intro: Option<f64>) {
        self.reel = None;
        let command = match intro {
            Some(seconds) => Ok(intro_decoder(&song, seconds)),
            None => song_decoder(&song),
        };
        let decoder = command.and_then(|command| Decoder::start(command, PIECE_BYTES, 50, samples));
        match decoder {
            Ok(decoder) => {
                self.state.lock().unwrap().song = Some(song.clone());
                self.reel = Some(Reel {
                    song,
                    decoder,
                    started: false,
                    is_intro: intro.is_some(),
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
        let found = match &self.list {
            Some(list) => list(),
            None => {
                let found = self.folder.as_deref().map(songs);
                found.and_then(Result::ok).unwrap_or_default()
            }
        };
        let next = next_song(mode, &found, &reel.song, fastrand_below);
        match next {
            Some(song) => self.open(song, None),
            None => self.stop(),
        }
    }

    fn play_what_is_due(&mut self) {
        let now = Instant::now();
        let share = (self.share)().clamp(0.0, 1.0);
        if share == 0.0 && self.reel.is_some() {
            self.speakers = None;
            self.next_due = now;
            return;
        }
        while let Some(reel) = &mut self.reel {
            if reel.started && self.next_due > now {
                return;
            }
            let mut piece = match reel.decoder.items.try_recv() {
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
            let gain = match reel.is_intro {
                true => 1.0,
                false => music_gain(volume),
            };
            if share < 1.0 {
                piece.iter_mut().for_each(|sample| *sample *= share);
            }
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

    #[test]
    fn it_waits_where_it_is_while_nothing_should_be_heard() {
        let song = std::env::temp_dir().join(format!("touchstone-wait-{}.wav", std::process::id()));
        let mut make = ffmpeg();
        make.stdin(Stdio::null())
            .args(["-f", "lavfi", "-i", "sine=frequency=300:duration=1.5"])
            .arg(&song);
        Running::start(&mut make).unwrap().wait().unwrap();
        let share = Arc::new(Mutex::new(1.0_f32));
        let played = Arc::new(Mutex::new(Vec::new()));
        let pieces = played.clone();
        let deck = Deck::new(
            None,
            MusicMode::Playlist,
            100,
            move |heard| {
                let peak = heard.samples.iter().fold(0.0_f32, |m, s| m.max(s.abs()));
                pieces.lock().unwrap().push(peak);
            },
            |_, _| {},
        );
        let (level, only) = (share.clone(), song.clone());
        deck.follow(move || *level.lock().unwrap());
        deck.use_list(move || vec![only.clone()]);
        deck.play(song.clone());
        let count = || played.lock().unwrap().len();
        thread::sleep(Duration::from_millis(700));
        *share.lock().unwrap() = 0.0;
        thread::sleep(Duration::from_millis(100));
        let before = count();
        thread::sleep(Duration::from_millis(1500));
        assert_eq!(count(), before);
        assert_eq!(deck.playing().song.as_ref(), Some(&song));
        // Goes on from there, and round again.
        *share.lock().unwrap() = 0.25;
        thread::sleep(Duration::from_millis(1800));
        deck.stop();
        std::fs::remove_file(&song).unwrap();
        let pieces = played.lock().unwrap();
        assert!(
            (130..200).contains(&(pieces.len() - before)),
            "{}",
            pieces.len()
        );
        let ratio = pieces[before + 20] / pieces[before - 20];
        assert!((ratio - 0.25).abs() < 0.05, "{ratio}");
    }

    #[test]
    fn an_intro_leads_into_the_playlist() {
        let make = |name: &str, pitch: u32| {
            let file = format!("touchstone-intro-{}-{name}.wav", std::process::id());
            let path = std::env::temp_dir().join(file);
            let mut make = ffmpeg();
            make.stdin(Stdio::null())
                .args(["-f", "lavfi", "-i"])
                .arg(format!("sine=frequency={pitch}:duration=3"))
                .arg(&path);
            Running::start(&mut make).unwrap().wait().unwrap();
            path
        };
        let (intro, song) = (make("a", 300), make("b", 600));
        let events = Arc::new(Mutex::new(Vec::new()));
        let gains = Arc::new(Mutex::new(Vec::new()));
        let (log, played) = (events.clone(), gains.clone());
        let deck = Deck::new(
            None,
            MusicMode::Playlist,
            25,
            move |heard| played.lock().unwrap().push(heard.gain),
            move |what, at| {
                if let Happened::Started { song, .. } = what {
                    log.lock().unwrap().push((song, at));
                }
            },
        );
        let only = song.clone();
        deck.use_list(move || vec![only.clone()]);
        deck.play_intro(intro.clone(), 1.0);
        thread::sleep(Duration::from_millis(2200));
        deck.stop();
        thread::sleep(Duration::from_millis(50));
        std::fs::remove_file(&intro).unwrap();
        std::fs::remove_file(&song).unwrap();
        let events = events.lock().unwrap();
        assert_eq!((&events[0].0, &events[1].0), (&intro, &song));
        let after = events[1].1.duration_since(events[0].1).as_millis();
        assert!((950..1300).contains(&after), "{after} ms");
        let gains = gains.lock().unwrap();
        assert_eq!(
            gains[..100].iter().filter(|gain| **gain == 1.0).count(),
            100
        );
        assert_eq!(gains.last(), Some(&music_gain(25)));
    }
}
