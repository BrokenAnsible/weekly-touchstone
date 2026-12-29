//! Records frames and sound to a video file through FFmpeg.

use std::io::{self, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use touchstone_capture::{AudioChunk, Frame};
use touchstone_media::{Encoder, Running, ffmpeg};

use crate::timeline::Timeline;

/// A few seconds of video, to ride out short stalls.
const QUEUE_FRAMES: usize = 180;
const MUSIC_RATE: u32 = 48_000;
/// How far behind to stay before filling a gap with silence. A real input may only be
/// late. Where nothing is expected there is no reason to wait.
const INPUT_PATIENCE: f64 = 1.0;
const NO_INPUT_PATIENCE: f64 = 0.15;

/// Three tracks: what was heard, then the game and the music apart, so that music can
/// still be changed or taken out later.
///
/// The music comes in as four channels: at full level, and at the volume it was heard.
const TRACKS: &str = "[1:a]aresample=48000,asplit=2[game][apart];\
     [2:a]asplit=2[m1][m2];[m1]pan=stereo|c0=c0|c1=c1[full];\
     [m2]pan=stereo|c0=c2|c1=c3[heard];\
     [game][heard]amix=inputs=2:duration=longest:normalize=0,\
     alimiter=limit=0.97:level=0:latency=1[mix]";

enum Message {
    /// A frame, and how long after the start it was captured.
    Frame(Arc<Frame>, Duration),
    Stop(Duration),
}

pub struct Recording {
    started: Instant,
    frames: SyncSender<Message>,
    video: JoinHandle<io::Result<()>>,
    sound: Sound,
    music: Sound,
}

/// One stream of sound on its way to FFmpeg.
struct Sound {
    chunks: Sender<SoundMessage>,
    writer: JoinHandle<io::Result<()>>,
}

enum SoundMessage {
    Chunk(AudioChunk),
    Stop(Instant),
}

impl Recording {
    /// Starts recording frames that look like `sample` to an MKV file, along with sound
    /// at `sound_rate` samples per second if there is any. Music can come and go.
    pub fn start(
        path: &Path,
        started: Instant,
        sample: &Frame,
        fps: f64,
        sound_rate: Option<u32>,
        encoder: &Encoder,
    ) -> io::Result<Self> {
        let size = format!("{}x{}", sample.width, sample.height);
        let rate = fps.to_string();
        let (input, range): (Vec<&str>, _) = match sample.code.as_str() {
            "MJPG" => (vec!["-f", "mjpeg", "-framerate", &rate], "pc"),
            "YUYV" => (
                vec![
                    "-f",
                    "rawvideo",
                    "-pixel_format",
                    "yuyv422",
                    "-video_size",
                    &size,
                    "-framerate",
                    &rate,
                ],
                "tv",
            ),
            other => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("cannot record {other} video yet"),
                ));
            }
        };
        // Webcam colors to the ones HD players expect.
        let filter = format!(
            "scale=in_range={range}:out_range=tv:in_color_matrix=bt601:out_color_matrix=bt709"
        );

        let mut command = ffmpeg();
        command
            .stdin(Stdio::piped())
            .args(encoder.device_args())
            .args(input)
            .args(["-i", "pipe:0"]);

        // FFmpeg has one stdin, which the video uses, so sound goes over connections that
        // never leave this computer.
        let mut listeners = Vec::new();
        let rate = sound_rate.unwrap_or(MUSIC_RATE);
        for (rate, layout) in [(rate, "stereo"), (MUSIC_RATE, "4.0")] {
            let listener = TcpListener::bind("127.0.0.1:0")?;
            command
                .args(["-probesize", "32"])
                .args(["-f", "f32le", "-ar", &rate.to_string()])
                .args(["-ch_layout", layout])
                .args(["-i", &format!("tcp://{}", listener.local_addr()?)]);
            listeners.push(listener);
        }
        command
            .args(["-filter_complex", TRACKS, "-map", "0:v"])
            .args(["-map", "[mix]", "-map", "[apart]", "-map", "[full]"])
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
            .args(["-metadata:s:a:2", "title=Music"]);
        command
            // A keyframe every second makes the recording quick to jump around in.
            .args(encoder.output_args(&filter, fps.round().max(1.0) as u32))
            .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
            .args(["-color_trc", "bt709", "-color_range", "tv"])
            .arg(path);
        let mut running = Running::start(&mut command)?;
        let stdin = running.child.stdin.take().expect("stdin was piped");
        let ended = Arc::new(AtomicBool::new(false));

        let patience = match sound_rate {
            Some(_) => INPUT_PATIENCE,
            None => NO_INPUT_PATIENCE,
        };
        let music_listener = listeners.pop().expect("there are two");
        let sound = listeners.pop().expect("there are two");
        let sound = Sound::start(sound, &ended, started, Timeline::new(rate, 2), patience);
        let music = Timeline::new(MUSIC_RATE, 4);
        let music = Sound::start(music_listener, &ended, started, music, NO_INPUT_PATIENCE);
        let (frames, receiver) = mpsc::sync_channel(QUEUE_FRAMES);
        let video = thread::spawn(move || {
            let written = write_frames(stdin, &receiver, fps);
            let finished = running.wait();
            ended.store(true, Ordering::Relaxed);
            // FFmpeg's own message says more than "broken pipe".
            finished.and(written)
        });
        Ok(Self {
            started,
            frames,
            video,
            sound,
            music,
        })
    }

    pub fn started(&self) -> Instant {
        self.started
    }

    /// Adds a frame. Never waits: if the encoder is far behind, the frame is skipped
    /// and the one before it shown longer.
    pub fn push(&self, frame: Arc<Frame>, captured: Instant) {
        let _ = self
            .frames
            .try_send(Message::Frame(frame, self.since_start(captured)));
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

    /// Whether FFmpeg has given up, for example because the disk is full.
    /// `stop` then says why.
    pub fn is_broken(&self) -> bool {
        self.video.is_finished()
    }

    /// Finishes the file, making it last exactly until `at`.
    pub fn stop(self, at: Instant) -> io::Result<()> {
        let length = self.since_start(at);
        // The sound has to end first, because FFmpeg waits for all of it.
        let writers = [self.sound, self.music].map(|sound| sound.stop(at));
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

impl Sound {
    fn start(
        listener: TcpListener,
        ended: &Arc<AtomicBool>,
        started: Instant,
        timeline: Timeline,
        patience: f64,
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
    patience: f64,
) -> io::Result<()> {
    let mut samples = Vec::new();
    loop {
        samples.clear();
        let message = chunks.recv_timeout(Duration::from_millis(50));
        let done = match message {
            Ok(SoundMessage::Chunk(chunk)) => {
                timeline.place(
                    seconds(started, chunk.captured),
                    &chunk.samples,
                    &mut samples,
                );
                false
            }
            // FFmpeg holds the video back until it has matching sound. If the input was
            // unplugged, silence keeps things moving. Stay behind, in case it is only late.
            Err(RecvTimeoutError::Timeout) => {
                timeline.pad_to(seconds(started, Instant::now()) - patience, &mut samples);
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
fn write_frames(mut out: impl Write, frames: &Receiver<Message>, fps: f64) -> io::Result<()> {
    let slot = |at: Duration| (at.as_secs_f64() * fps).round() as u64;
    let mut current: Option<Arc<Frame>> = None;
    let mut written = 0;
    for message in frames {
        let (until, next) = match message {
            Message::Frame(frame, at) => (slot(at), Some(frame)),
            Message::Stop(at) => (slot(at).max(1), None),
        };
        if let Some(frame) = &current {
            while written < until {
                out.write_all(packed(frame).as_ref())?;
                written += 1;
            }
        }
        match next {
            Some(frame) => current = Some(frame),
            None => break,
        }
    }
    out.flush()
}

/// The frame's bytes without padding at the end of rows, which FFmpeg does not expect.
fn packed(frame: &Frame) -> std::borrow::Cow<'_, [u8]> {
    if frame.code != "YUYV" {
        return frame.data.as_slice().into();
    }
    let row = frame.width as usize * 2;
    let stride = (frame.stride as usize).max(row);
    let mut data = Vec::with_capacity(row * frame.height as usize);
    for line in frame.data.chunks(stride).take(frame.height as usize) {
        data.extend_from_slice(&line[..row.min(line.len())]);
    }
    data.into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use touchstone_media::video_duration_ms;

    fn frame(value: u8) -> Arc<Frame> {
        Arc::new(Frame {
            width: 2,
            height: 1,
            stride: 6,
            code: "YUYV".into(),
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
                data: [luma, 128].repeat(320 * 180),
            })
        };
        let started = Instant::now();
        let ms = |ms| started + Duration::from_millis(ms);
        let rate = with_sound.then_some(48_000);
        let recording =
            Recording::start(&path, started, &picture(16), 30.0, rate, &Encoder::X264).unwrap();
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
            data: [16, 128].repeat(320 * 180),
        });
        let started = Instant::now();
        let ms = |ms| started + Duration::from_millis(ms);
        let recording =
            Recording::start(&path, started, &picture, 30.0, Some(48_000), &Encoder::X264).unwrap();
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
        }
        recording.stop(ms(2000)).unwrap();
        let (mix, game, music) = (levels(&path, 0), levels(&path, 1), levels(&path, 2));
        let length = video_duration_ms(&path).unwrap();
        std::fs::remove_file(&path).unwrap();

        assert!((length - 2000).abs() <= 34, "got {length} ms");
        let near = |a: u32, b: u32| a.abs_diff(b) <= 2;
        assert!(near(mix[1], 20) && near(mix[6], 40), "mix {mix:?}");
        assert!(near(game[1], 20) && near(game[6], 20), "game {game:?}");
        assert!(near(music[1], 0) && near(music[6], 80), "music {music:?}");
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
