//! Records frames and sound to a video file through FFmpeg.

use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use touchstone_capture::{AudioChunk, Frame};
use touchstone_media::{Encoder, Running, ffmpeg};

use crate::timeline::Timeline;

/// A few seconds of video, to ride out short stalls.
const QUEUE_FRAMES: usize = 180;
/// For the music and the voice.
const RATE: u32 = 48_000;
/// How far behind to stay before filling a gap with silence. A real input may only be
/// late. Where nothing is expected there is no reason to wait.
const INPUT_PATIENCE: f64 = 1.0;
const NO_INPUT_PATIENCE: f64 = 0.15;

/// Four tracks: what was heard, then the game, the music and the voice apart, so that each
/// can still be changed or taken out later.
///
/// The music comes in as four channels: at full level, and at the volume it was heard.
const TRACKS: &str = "[1:a]aresample=48000,asplit=2[game][apart];\
     [2:a]asplit=2[m1][m2];[m1]pan=stereo|c0=c0|c1=c1[full];\
     [m2]pan=stereo|c0=c2|c1=c3[heard];\
     [3:a]asplit=2[said][voice];\
     [game][heard][said]amix=inputs=3:duration=longest:normalize=0,\
     alimiter=limit=0.97:level=0:latency=1[mix]";

/// How long a stream waits for a device that is silent. After that the last picture stays, so
/// that the service always gets something.
const STREAM_PATIENCE: f64 = 0.8;
const LOOK_EVERY: Duration = Duration::from_millis(20);
/// Only what is heard, for a stream.
const HEARD: &str = "[1:a]aresample=48000[game];[2:a]pan=stereo|c0=c2|c1=c3[heard];\
     [game][heard][3:a]amix=inputs=3:duration=longest:normalize=0,\
     alimiter=limit=0.97:level=0:latency=1[mix]";
/// How long a stream may take to end.
const STREAM_END: Duration = Duration::from_secs(5);

/// What a stream looks like, whichever device it comes from.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quality {
    /// Of the picture, in thousands of bits per second.
    pub kbps: u32,
    pub height: u32,
    pub fps: u32,
}

/// Where it goes.
pub enum Output {
    /// With all the sounds on tracks of their own, in the best quality.
    File(PathBuf),
    /// At this size, to wherever these arguments for FFmpeg say.
    Stream { args: Vec<String>, quality: Quality },
}

enum Message {
    /// A frame, and how long after the start it was captured.
    Frame(Arc<Frame>, Duration),
    Stop(Duration),
    /// Nothing came for a while, so the last picture should stay until this moment. Counts
    /// how many that takes.
    Still(Duration, Arc<AtomicUsize>),
}

pub struct Recording {
    started: Instant,
    frames: SyncSender<Message>,
    waiting: Arc<AtomicUsize>,
    lost: AtomicUsize,
    filled: Arc<AtomicUsize>,
    video: JoinHandle<io::Result<()>>,
    sound: Sound,
    music: Sound,
    voice: Sound,
}

/// How well the encoder keeps up, in pictures.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Behind {
    pub waiting: usize,
    /// Left out, because too many were waiting already.
    pub lost: usize,
    /// How often the last one was sent again because the device was silent. Only in a stream.
    pub filled: usize,
}

/// One stream of sound on its way to FFmpeg.
struct Sound {
    chunks: Sender<SoundMessage>,
    writer: JoinHandle<io::Result<()>>,
}

enum SoundMessage {
    Chunk(AudioChunk),
    /// Nothing more is coming for now.
    Pause,
    Stop(Instant),
}

impl Recording {
    /// Starts recording frames that look like `sample` to an MKV file, along with sound
    /// at `sound_rate` samples per second if there is any. Music and a voice can come and
    /// go.
    pub fn start(
        output: Output,
        started: Instant,
        sample: &Frame,
        fps: f64,
        sound_rate: Option<u32>,
        encoder: &Encoder,
    ) -> io::Result<Self> {
        let (input, range, matrix) = sample.ffmpeg_input().map_err(io::Error::other)?;
        // The colors to the ones HD players expect.
        let filter = format!(
            "scale=in_range={range}:out_range=tv:in_color_matrix={matrix}:out_color_matrix=bt709"
        );

        let mut command = ffmpeg();
        command
            .stdin(Stdio::piped())
            .args(encoder.device_args())
            .args(input)
            .args(["-framerate", &fps.to_string()])
            .args(["-i", "pipe:0"]);

        // FFmpeg has one stdin, which the video uses, so sound goes over connections that
        // never leave this computer.
        let mut listeners = Vec::new();
        let rate = sound_rate.unwrap_or(RATE);
        for (rate, layout) in [(rate, "stereo"), (RATE, "4.0"), (RATE, "stereo")] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            command
                .args(["-probesize", "32"])
                .args(["-f", "f32le", "-ar", &rate.to_string()])
                .args(["-ch_layout", layout])
                .args(["-i", &format!("tcp://{}", listener.local_addr()?)]);
            listeners.push(listener);
        }
        match &output {
            Output::File(path) => {
                command
                    .args(["-filter_complex", TRACKS, "-map", "0:v"])
                    .args(["-map", "[mix]", "-map", "[apart]", "-map", "[full]"])
                    .args(["-map", "[voice]"])
                    // Lossless, and unlike AAC it adds no silence at the start, which would put
                    // clip marks slightly off.
                    .args([
                        "-c:a",
                        "flac",
                        "-disposition:a",
                        "0",
                        "-disposition:a:0",
                        "default",
                    ])
                    .args(["-metadata:s:a:0", "title=Everything"])
                    .args(["-metadata:s:a:1", "title=Game"])
                    .args(["-metadata:s:a:2", "title=Music"])
                    .args(["-metadata:s:a:3", "title=Voice"]);
                command
                    // A keyframe every second makes the recording quick to jump around in.
                    .args(encoder.output_args(&filter, fps.round().max(1.0) as u32))
                    .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
                    .args(["-color_trc", "bt709", "-color_range", "tv"])
                    .arg(path);
            }
            Output::Stream { args, quality } => {
                // Always the same shape. Services do not like it when that changes.
                let Quality { kbps, height, fps } = *quality;
                let width = height * 16 / 9 / 2 * 2;
                let filter = format!(
                    "{filter},scale={width}:{height}:force_original_aspect_ratio=decrease,\
                     pad={width}:{height}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps}"
                );
                command
                    .args(["-filter_complex", HEARD, "-map", "0:v", "-map", "[mix]"])
                    .args(["-c:a", "aac", "-b:a", "160k"])
                    // They ask for a keyframe every two seconds.
                    .args(encoder.live_args(&filter, fps * 2, kbps))
                    .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
                    .args(["-color_trc", "bt709", "-color_range", "tv"])
                    .args(["-flags", "+global_header"])
                    .args(args);
            }
        }
        let is_stream = matches!(output, Output::Stream { .. });
        let mut running = Running::start(&mut command)?;
        let stdin = running.child.stdin.take().expect("stdin was piped");
        let ended = Arc::new(AtomicBool::new(false));

        let input_patience = if is_stream {
            STREAM_PATIENCE
        } else {
            INPUT_PATIENCE
        };
        let patience = match sound_rate {
            Some(_) => input_patience,
            None => NO_INPUT_PATIENCE,
        };
        let mut listeners = listeners.into_iter();
        let mut open = |timeline: Timeline, patience: Patience| {
            let listener = listeners.next().expect("there is one for each");
            Sound::start(listener, &ended, started, timeline, patience)
        };
        let sound = open(Timeline::new(rate, 2), Patience::same(patience));
        let music = open(Timeline::new(RATE, 4), Patience::same(NO_INPUT_PATIENCE));
        let voice = Patience {
            before: NO_INPUT_PATIENCE,
            after: input_patience,
        };
        let voice = open(Timeline::new(RATE, 2), voice);
        let (frames, receiver) = mpsc::sync_channel(QUEUE_FRAMES);
        let waiting = Arc::new(AtomicUsize::new(0));
        let taken = waiting.clone();
        let filled = Arc::new(AtomicUsize::new(0));
        let filling = filled.clone();
        let video = thread::spawn(move || {
            let next = || {
                if !is_stream {
                    return receiver.recv().ok();
                }
                match receiver.recv_timeout(LOOK_EVERY) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Disconnected) => None,
                    Err(RecvTimeoutError::Timeout) => {
                        let late = Duration::from_secs_f64(STREAM_PATIENCE);
                        let until = started.elapsed().saturating_sub(late);
                        Some(Message::Still(until, filling.clone()))
                    }
                }
            };
            let messages = std::iter::from_fn(next).inspect(|message| {
                if matches!(message, Message::Frame(..)) {
                    taken.fetch_sub(1, Ordering::Relaxed);
                }
            });
            let written = write_frames(stdin, messages, fps);
            if is_stream {
                // It keeps trying to reach a service that is gone.
                let end = Instant::now() + STREAM_END;
                while !running.has_ended()? && Instant::now() < end {
                    thread::sleep(Duration::from_millis(20));
                }
                let _ = running.child.kill();
            }
            let finished = running.wait();
            ended.store(true, Ordering::Relaxed);
            // FFmpeg's own message says more than "broken pipe".
            finished.and(written)
        });
        Ok(Self {
            started,
            frames,
            waiting,
            lost: AtomicUsize::new(0),
            filled,
            video,
            sound,
            music,
            voice,
        })
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    /// Adds a frame. Never waits: if the encoder is far behind, the frame is skipped
    /// and the one before it shown longer.
    pub fn push(&self, frame: Arc<Frame>, captured: Instant) {
        let message = Message::Frame(frame, self.since_start(captured));
        // Counted before, so that it never seems to be taken before it is there.
        self.waiting.fetch_add(1, Ordering::Relaxed);
        if let Err(error) = self.frames.try_send(message) {
            self.waiting.fetch_sub(1, Ordering::Relaxed);
            if matches!(error, TrySendError::Full(_)) {
                self.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    pub fn behind(&self) -> Behind {
        Behind {
            waiting: self.waiting.load(Ordering::Relaxed),
            lost: self.lost.load(Ordering::Relaxed),
            filled: self.filled.load(Ordering::Relaxed),
        }
    }

    /// Adds sound from the input.
    pub fn push_sound(&self, chunk: AudioChunk) {
        self.sound.push(chunk);
    }

    /// Adds music, at full level in 48 kHz stereo, that was heard at `gain`.
    pub fn push_music(&self, captured: Instant, samples: &[f32], gain: f32) {
        let pairs = samples.as_chunks::<2>().0.iter();
        let samples = pairs.flat_map(|[l, r]| [*l, *r, l * gain, r * gain]);
        self.music.push(AudioChunk {
            captured,
            samples: samples.collect(),
        });
    }

    /// Adds a voice, in 48 kHz stereo.
    pub fn push_voice(&self, chunk: AudioChunk) {
        self.voice.push(chunk);
    }

    /// The voice was turned off, so there is no reason to wait for more of it. The next
    /// `push_voice` turns it on again.
    pub fn pause_voice(&self) {
        let _ = self.voice.chunks.send(SoundMessage::Pause);
    }

    /// Whether FFmpeg has given up, for example because the disk is full.
    /// `stop` then says why.
    pub fn is_broken(&self) -> bool {
        self.video.is_finished()
    }

    /// Finishes the file, making it last exactly until `at`.
    pub fn stop(self, at: Instant) -> io::Result<()> {
        let length = self.since_start(at);
        // The sound has to end first, because FFmpeg waits for all of it.
        let writers = [self.sound, self.music, self.voice].map(|sound| sound.stop(at));
        // If this fails the writer has already ended, and says why below.
        let _ = self.frames.send(Message::Stop(length));
        drop(self.frames);
        let mut result = join(self.video);
        // A video problem explains a sound problem, so it goes first.
        for writer in writers {
            result = result.and(join(writer));
        }
        result
    }

    fn since_start(&self, at: Instant) -> Duration {
        at.saturating_duration_since(self.started)
    }
}

/// How long to wait for sound: as long as there is none, and once it is on.
struct Patience {
    before: f64,
    after: f64,
}

impl Patience {
    fn same(patience: f64) -> Self {
        Self {
            before: patience,
            after: patience,
        }
    }
}

impl Sound {
    fn start(
        listener: TcpListener,
        ended: &Arc<AtomicBool>,
        started: Instant,
        timeline: Timeline,
        patience: Patience,
    ) -> Self {
        let (chunks, receiver) = mpsc::channel();
        let ended = ended.clone();
        let writer = thread::spawn(move || {
            let connection = accept(&listener, &ended)?;
            write_sound(connection, &receiver, started, timeline, patience)
        });
        Self { chunks, writer }
    }

    fn push(&self, chunk: AudioChunk) {
        let _ = self.chunks.send(SoundMessage::Chunk(chunk));
    }

    fn stop(self, at: Instant) -> JoinHandle<io::Result<()>> {
        let _ = self.chunks.send(SoundMessage::Stop(at));
        self.writer
    }
}

fn join(thread: JoinHandle<io::Result<()>>) -> io::Result<()> {
    thread
        .join()
        .unwrap_or_else(|_| Err(io::Error::other("the recorder crashed")))
}

/// Waits for FFmpeg to connect, unless it ends first.
fn accept(listener: &TcpListener, ended: &AtomicBool) -> io::Result<TcpStream> {
    listener.set_nonblocking(true)?;
    while !ended.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((connection, _)) => {
                connection.set_nonblocking(false)?;
                return Ok(connection);
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("FFmpeg ended before taking any sound"))
}

fn write_sound(
    mut out: impl Write,
    chunks: &Receiver<SoundMessage>,
    started: Instant,
    mut timeline: Timeline,
    patience: Patience,
) -> io::Result<()> {
    let mut samples = Vec::new();
    let mut wait = patience.before;
    loop {
        samples.clear();
        let message = chunks.recv_timeout(Duration::from_millis(50));
        let done = match message {
            Ok(SoundMessage::Chunk(chunk)) => {
                wait = patience.after;
                timeline.place(
                    seconds(started, chunk.captured),
                    &chunk.samples,
                    &mut samples,
                );
                false
            }
            Ok(SoundMessage::Pause) => {
                wait = patience.before;
                false
            }
            // FFmpeg holds the video back until it has matching sound. If the input was
            // unplugged, silence keeps things moving. Stay behind, in case it is only late.
            Err(RecvTimeoutError::Timeout) => {
                timeline.pad_to(seconds(started, Instant::now()) - wait, &mut samples);
                false
            }
            Ok(SoundMessage::Stop(at)) => {
                timeline.pad_to(seconds(started, at), &mut samples);
                true
            }
            Err(RecvTimeoutError::Disconnected) => true,
        };
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        out.write_all(&bytes)?;
        if done {
            return out.flush();
        }
    }
}

/// Seconds from `start` to `at`, negative if `at` came first.
fn seconds(start: Instant, at: Instant) -> f64 {
    match at.checked_duration_since(start) {
        Some(after) => after.as_secs_f64(),
        None => -start.duration_since(at).as_secs_f64(),
    }
}

/// Cameras do not keep perfect time, but the video needs evenly spaced frames. So each
/// slot gets the newest frame captured by then, repeating or skipping as needed. That
/// keeps clip marks, which are clock times, lined up with the picture.
fn write_frames(
    mut out: impl Write,
    frames: impl IntoIterator<Item = Message>,
    fps: f64,
) -> io::Result<()> {
    let slot = |at: Duration| (at.as_secs_f64() * fps).round() as u64;
    let mut current: Option<Arc<Frame>> = None;
    let mut written = 0;
    for message in frames {
        let is_end = matches!(message, Message::Stop(_));
        let (until, next) = match message {
            Message::Frame(frame, at) => (slot(at), Some(frame)),
            Message::Stop(at) => (slot(at).max(1), None),
            Message::Still(at, filled) => {
                let more = slot(at).saturating_sub(written);
                if current.is_some() {
                    filled.fetch_add(more as usize, Ordering::Relaxed);
                }
                (slot(at), current.clone())
            }
        };
        if let Some(frame) = &current {
            while written < until {
                out.write_all(&frame.tight().map_err(io::Error::other)?)?;
                written += 1;
            }
        }
        match next {
            Some(frame) => current = Some(frame),
            // Nothing has come yet.
            None if !is_end => {}
            None => break,
        }
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use touchstone_media::video_duration_ms;

    fn frame(value: u8) -> Arc<Frame> {
        Arc::new(Frame {
            width: 2,
            height: 1,
            stride: 6,
            code: "YUYV".into(),
            hd_colors: false,
            data: vec![value, value, value, value, 99, 99],
        })
    }

    fn slots(messages: Vec<Message>) -> Vec<u8> {
        let (sender, receiver) = mpsc::channel();
        messages.into_iter().for_each(|m| sender.send(m).unwrap());
        drop(sender);
        let mut out = Vec::new();
        write_frames(&mut out, &receiver, 10.0).unwrap();
        out.chunks(4).map(|frame| frame[0]).collect()
    }

    #[test]
    fn uneven_frames_become_evenly_spaced() {
        let ms = Duration::from_millis;
        let out = slots(vec![
            Message::Frame(frame(1), ms(0)),
            Message::Frame(frame(2), ms(100)),
            // Two frames in one slot: the later one wins.
            Message::Frame(frame(3), ms(190)),
            Message::Frame(frame(4), ms(210)),
            // Then a gap, which the last frame fills.
            Message::Frame(frame(5), ms(500)),
            Message::Stop(ms(700)),
        ]);
        assert_eq!(out, [1, 2, 4, 4, 4, 5, 5]);
    }

    /// Records two seconds: a flash and a beep, both at one second.
    fn record_flash_and_beep(name: &str, with_sound: bool) -> std::path::PathBuf {
        let name = format!("touchstone-{name}-{}.mkv", std::process::id());
        let path = std::env::temp_dir().join(name);
        let picture = |luma| {
            Arc::new(Frame {
                width: 320,
                height: 180,
                stride: 640,
                code: "YUYV".into(),
                hd_colors: false,
                data: [luma, 128].repeat(320 * 180),
            })
        };
        let started = Instant::now();
        let ms = |ms| started + Duration::from_millis(ms);
        let rate = with_sound.then_some(48_000);
        let recording = Recording::start(
            Output::File(path.clone()),
            started,
            &picture(16),
            30.0,
            rate,
            &Encoder::X264,
        )
        .unwrap();
        // An uneven camera: a frame every 47 ms.
        for at in (0..2000).step_by(47) {
            let luma = if (1000..1200).contains(&at) { 235 } else { 16 };
            recording.push(picture(luma), ms(at));
        }
        // Sound in 10 ms pieces.
        for at in (0..2000).step_by(10) {
            let on = (1000..1200).contains(&at);
            let samples = (0..480)
                .flat_map(|n| [if on && n / 24 % 2 == 0 { 0.8 } else { 0.0 }; 2])
                .collect();
            recording.push_sound(AudioChunk {
                captured: ms(at),
                samples,
            });
        }
        recording.stop(ms(2000)).unwrap();
        path
    }

    #[test]
    fn the_video_lasts_as_long_as_the_recording() {
        let path = record_flash_and_beep("silent", false);
        let length = video_duration_ms(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!((length - 2000).abs() <= 34, "got {length} ms");
    }

    /// The loudest sample of one track, in hundredths, for each quarter second.
    fn levels(path: &Path, track: usize) -> Vec<u32> {
        let output = std::process::Command::new(touchstone_media::tool("ffmpeg"))
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", &format!("0:a:{track}"), "-f", "f32le", "-ac", "2"])
            .args(["-ar", "48000", "-"])
            .output()
            .unwrap();
        touchstone_media::samples(output.stdout)
            .as_chunks::<24_000>()
            .0
            .iter()
            .map(|part| (part.iter().fold(0.0_f32, |m, s| m.max(s.abs())) * 100.0).round() as u32)
            .collect()
    }

    #[test]
    fn music_is_heard_but_kept_apart() {
        let path = std::env::temp_dir().join(format!("touchstone-bgm-{}.mkv", std::process::id()));
        let picture = Arc::new(Frame {
            width: 320,
            height: 180,
            stride: 640,
            code: "YUYV".into(),
            hd_colors: false,
            data: [16, 128].repeat(320 * 180),
        });
        let started = Instant::now();
        let ms = |ms| started + Duration::from_millis(ms);
        let recording = Recording::start(
            Output::File(path.clone()),
            started,
            &picture,
            30.0,
            Some(48_000),
            &Encoder::X264,
        )
        .unwrap();
        for at in (0..2000).step_by(33) {
            recording.push(picture.clone(), ms(at));
        }
        let tone = |level: f32| -> Vec<f32> {
            (0..480)
                .flat_map(|n| [if n / 24 % 2 == 0 { level } else { -level }; 2])
                .collect()
        };
        for at in (0..2000).step_by(10) {
            recording.push_sound(AudioChunk {
                captured: ms(at),
                samples: tone(0.2).into(),
            });
            // Music only plays in the second half, at a quarter of its level.
            if at >= 1000 {
                recording.push_music(ms(at), &tone(0.8), 0.25);
            }
            // And someone says something in the third quarter.
            if (1000..1500).contains(&at) {
                recording.push_voice(AudioChunk {
                    captured: ms(at),
                    samples: tone(0.3).into(),
                });
            }
        }
        recording.stop(ms(2000)).unwrap();
        let (mix, game, music) = (levels(&path, 0), levels(&path, 1), levels(&path, 2));
        let voice = levels(&path, 3);
        let length = video_duration_ms(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        assert!((length - 2000).abs() <= 34, "got {length} ms");
        let near = |a: u32, b: u32| a.abs_diff(b) <= 2;
        assert!(near(mix[1], 20) && near(mix[6], 40), "mix {mix:?}");
        assert!(near(game[1], 20) && near(game[6], 20), "game {game:?}");
        assert!(near(music[1], 0) && near(music[6], 80), "music {music:?}");
        assert!(near(mix[4], 70), "mix {mix:?}");
        assert!(near(voice[4], 30) && near(voice[6], 0), "voice {voice:?}");
    }

    /// How many pictures wait a while after someone stopped talking.
    fn waiting_after_a_voice(pause: bool) -> usize {
        let name = format!("touchstone-voice-{pause}-{}.mkv", std::process::id());
        let path = std::env::temp_dir().join(name);
        let picture = Arc::new(Frame {
            width: 320,
            height: 180,
            stride: 640,
            code: "YUYV".into(),
            hd_colors: false,
            data: [16, 128].repeat(320 * 180),
        });
        let started = Instant::now();
        let recording = Recording::start(
            Output::File(path.clone()),
            started,
            &picture,
            60.0,
            Some(48_000),
            &Encoder::X264,
        )
        .unwrap();
        let mut most = 0;
        for n in 0..300 {
            let at = started + Duration::from_secs(n) / 60;
            thread::sleep(at.saturating_duration_since(Instant::now()));
            let sound = || AudioChunk {
                captured: at,
                samples: vec![0.1; 1600].into(),
            };
            recording.push(picture.clone(), at);
            recording.push_sound(sound());
            match n {
                0..90 => recording.push_voice(sound()),
                90 if pause => recording.pause_voice(),
                240.. => most = most.max(recording.behind().waiting),
                _ => {}
            }
        }
        recording.stop(Instant::now()).unwrap();
        std::fs::remove_file(&path).unwrap();
        most
    }

    #[test]
    fn nothing_waits_for_a_voice_that_was_turned_off() {
        let (late, off) = (waiting_after_a_voice(false), waiting_after_a_voice(true));
        println!("waiting: {late} if it may only be late, {off} if it is off");
        assert!(off + 15 < late, "{off} and {late}");
    }

    #[test]
    fn sound_lands_with_the_picture() {
        let path = record_flash_and_beep("sound", true);
        let length = video_duration_ms(&path).unwrap();
        let output = std::process::Command::new(touchstone_media::tool("ffmpeg"))
            .args(["-v", "error", "-i"])
            .arg(&path)
            .args(["-f", "f32le", "-ac", "1", "-ar", "48000", "-"])
            .output()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!((length - 2000).abs() <= 34, "got {length} ms");

        let sound: Vec<f32> = output
            .stdout
            .as_chunks()
            .0
            .iter()
            .map(|bytes| f32::from_le_bytes(*bytes))
            .collect();
        let beep = sound.iter().position(|s| s.abs() > 0.3).unwrap() / 48;
        assert!((980..=1020).contains(&beep), "beep at {beep} ms");
        let length = sound.len() / 48;
        assert!((1980..=2060).contains(&length), "sound lasts {length} ms");
    }
}
