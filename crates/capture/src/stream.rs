//! Devices that send finished video with the sound inside, such as the Hauppauge HD PVR.
//! FFmpeg turns that back into frames and sound, both with the time the device gave them,
//! so they match however long each takes. The picture and the sound come from one open
//! device, so whichever is asked for first opens it and the other joins in.

use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_core::Input;
use touchstone_media::ffmpeg;

use crate::{AudioChunk, Frame};

/// Every picture gets this size, so a console can change its resolution without ending a
/// recording.
const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
/// Interlaced video has this many half pictures per second, and each becomes a whole one.
pub const FPS: f64 = 60.0;
pub const SOUND_RATE: u32 = 48_000;
/// Frames that may wait before new ones are dropped.
const WAITING_FRAMES: usize = 4;
/// The same for finished video. A still picture takes so little data
/// that many of them arrive at once.
const WAITING_FINISHED: usize = 12;
/// The driver only answers once it can fill the whole request, so ask for one of its own
/// blocks. With more, a still picture arrives in jumps.
pub const REQUEST: usize = 8 * 1024;
/// The box restarts by itself when the picture changes, which takes it a few seconds.
const PATIENCE: Duration = Duration::from_secs(12);
/// Makes whole pictures out of interlaced ones and leaves the others alone.
const HALVES: &str = "bwdif=mode=send_field:deint=interlaced,";
const LARGEST_PIECE: u64 = 32 * 1024 * 1024;

/// Which device, and how to use it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StreamChoice {
    pub path: PathBuf,
    pub input: Input,
    /// Whether standard definition is meant for a wide screen.
    pub wide: bool,
}

/// Finished video as it comes out of the device.
pub type Bytes = Box<dyn Read + Send>;

/// Everything that is open now.
static OPEN: LazyLock<Mutex<HashMap<StreamChoice, Weak<Session>>>> = LazyLock::new(Mutex::default);

/// A frame and when it was captured.
type Timed = (Frame, Instant);
type SoundSender = mpsc::Sender<Result<AudioChunk, String>>;

pub struct Session {
    shared: Arc<Shared>,
    decoder: Mutex<Child>,
}

#[derive(Default)]
struct Shared {
    video: Mutex<Option<SyncSender<Timed>>>,
    sound: Mutex<Option<SoundSender>>,
    closing: AtomicBool,
    ended: AtomicBool,
}

impl Shared {
    fn end(&self) {
        self.ended.store(true, Ordering::Relaxed);
        // Whoever is waiting finds out at once.
        *self.video.lock().unwrap() = None;
        *self.sound.lock().unwrap() = None;
    }
}

impl Session {
    /// Joins the device if it is open already, or opens it.
    pub fn join(
        choice: &StreamChoice,
        open: impl FnOnce(&StreamChoice) -> io::Result<Bytes>,
    ) -> io::Result<Arc<Self>> {
        let mut all = OPEN.lock().unwrap();
        let running = all.get(choice).and_then(Weak::upgrade);
        if let Some(session) = running.filter(|session| !session.has_ended()) {
            return Ok(session);
        }
        let session = Arc::new(Self::start(open(choice)?, choice.wide)?);
        all.retain(|_, session| session.strong_count() > 0);
        all.insert(choice.clone(), Arc::downgrade(&session));
        Ok(session)
    }

    fn has_ended(&self) -> bool {
        self.shared.ended.load(Ordering::Relaxed)
    }

    fn start(mut bytes: Bytes, wide: bool) -> io::Result<Self> {
        let mut decoder = ffmpeg()
            .args(["-fflags", "+nobuffer+discardcorrupt", "-flags", "low_delay"])
            .args(["-probesize", "1000000", "-analyzeduration", "1500000"])
            .args(["-f", "mpegts", "-i", "pipe:0"])
            .args(["-map", "0:v:0", "-vf", &format!("{HALVES}{}", shape(wide))])
            .args(["-fps_mode", "passthrough", "-c:v", "mjpeg", "-q:v", "3"])
            .args(["-map", "0:a:0", "-c:a", "pcm_s16le", "-ac", "2"])
            .args(["-ar", &SOUND_RATE.to_string()])
            // The box sends its sound in large bundles. Do not hold the pictures back until the
            // next one is there.
            .args(["-max_interleave_delta", "1"])
            // Hand everything over at once instead of collecting it first.
            .args(["-flush_packets", "1", "-cluster_time_limit", "1"])
            .args(["-f", "matroska", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut feed = decoder.stdin.take().expect("it was asked for");
        let decoded = decoder.stdout.take().expect("it was asked for");
        let shared = Arc::new(Shared::default());

        let state = shared.clone();
        thread::spawn(move || {
            let mut buffer = vec![0; REQUEST];
            while !state.closing.load(Ordering::Relaxed) {
                match bytes.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(length) if feed.write_all(&buffer[..length]).is_err() => break,
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            // Closing this makes FFmpeg finish, which ends the other one.
        });
        let state = shared.clone();
        thread::spawn(move || {
            let mut pieces = Pieces::new(BufReader::with_capacity(1024 * 1024, decoded));
            let mut clock = Clock::default();
            while let Ok(piece) = pieces.next() {
                let captured = clock.when(piece.time, Instant::now());
                match piece.is_picture {
                    true => send_picture(&state, piece.data, captured),
                    false => send_sound(&state, &piece.data, captured),
                }
            }
            state.end();
        });
        Ok(Self {
            shared,
            decoder: Mutex::new(decoder),
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shared.closing.store(true, Ordering::Relaxed);
        let mut decoder = self.decoder.lock().unwrap();
        let _ = decoder.kill();
        let _ = decoder.wait();
    }
}

/// What a device gets wrong about its pictures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Repair {
    /// Two half pictures, taken after each other, are woven into one.
    Interlaced { top_first: bool },
    /// Only the shape is off.
    Shape,
}

/// A device that sends single pictures which FFmpeg puts right on the way.
pub struct Repaired {
    frames: Receiver<Timed>,
    fps: f64,
    problem: Arc<Mutex<Option<io::Error>>>,
    closing: Arc<AtomicBool>,
    decoder: Child,
}

impl Repaired {
    pub fn start(mut camera: impl Camera, repair: Repair, wide: bool) -> io::Result<Self> {
        let first = camera.next_frame()?;
        let began = Instant::now();
        let (input, ..) = first.ffmpeg_input().map_err(io::Error::other)?;
        let (halves, fps) = match repair {
            Repair::Interlaced { top_first } => {
                let order = if top_first { "tff" } else { "bff" };
                let halves = format!("setfield={order},bwdif=mode=send_field:deint=all,");
                (halves, camera.fps() * 2.0)
            }
            Repair::Shape => (String::new(), camera.fps()),
        };
        let mut decoder = ffmpeg()
            .args(["-fflags", "+nobuffer", "-use_wallclock_as_timestamps", "1"])
            .args(["-probesize", "32"])
            .args(input)
            // Not the real rate. FFmpeg rounds times to it, and the halves of a picture
            // must not end up at the same one.
            .args(["-framerate", "1000", "-i", "pipe:0"])
            .args(["-vf", &format!("{halves}{}", shape(wide))])
            .args(["-fps_mode", "passthrough", "-enc_time_base", "1:1000"])
            .args(["-c:v", "mjpeg", "-q:v", "3"])
            .args(["-flush_packets", "1", "-cluster_time_limit", "1"])
            .args(["-f", "matroska", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let mut feed = decoder.stdin.take().expect("it was asked for");
        let decoded = decoder.stdout.take().expect("it was asked for");
        let problem = Arc::new(Mutex::new(None));
        let closing = Arc::new(AtomicBool::new(false));
        let (sender, frames) = mpsc::sync_channel(WAITING_FRAMES);

        let (failed, stop) = (problem.clone(), closing.clone());
        thread::spawn(move || {
            let mut frame = first;
            loop {
                // A frame that is cut short would shift every one after it.
                if let Ok(data) = frame.tight()
                    && feed.write_all(&data).is_err()
                {
                    break;
                }
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                match camera.next_frame() {
                    Ok(next) => frame = next,
                    Err(error) => {
                        *failed.lock().unwrap() = Some(error);
                        break;
                    }
                }
            }
        });
        thread::spawn(move || {
            let mut pieces = Pieces::new(BufReader::with_capacity(1024 * 1024, decoded));
            while let Ok(piece) = pieces.next() {
                // The first one had time zero.
                let captured = began + piece.time;
                let frame = finished_frame(piece.data);
                if let Err(TrySendError::Disconnected(_)) = sender.try_send((frame, captured)) {
                    break;
                }
            }
        });
        Ok(Self {
            frames,
            fps,
            problem,
            closing,
            decoder,
        })
    }

    pub fn fps(&self) -> f64 {
        self.fps
    }

    pub fn next_frame(&mut self) -> io::Result<Timed> {
        self.frames.recv_timeout(PATIENCE).map_err(|_| {
            let problem = self.problem.lock().unwrap().take();
            problem.unwrap_or_else(|| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the device stopped sending pictures",
                )
            })
        })
    }
}

impl Drop for Repaired {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Relaxed);
        let _ = self.decoder.kill();
        let _ = self.decoder.wait();
    }
}

/// Where `Repaired` gets its pictures.
pub trait Camera: Send + 'static {
    fn fps(&self) -> f64;
    fn next_frame(&mut self) -> io::Result<Frame>;
}

#[cfg(target_os = "linux")]
impl Camera for crate::linux::Source {
    fn fps(&self) -> f64 {
        self.fps()
    }

    fn next_frame(&mut self) -> io::Result<Frame> {
        self.next_frame()
    }
}

/// Every frame that comes out of FFmpeg here is a JPEG of the same size.
fn finished_frame(data: Vec<u8>) -> Frame {
    Frame {
        width: WIDTH,
        height: HEIGHT,
        stride: 0,
        code: "MJPG".into(),
        hd_colors: false,
        data,
    }
}

/// Fits pictures into the screen. Standard
/// definition was made for 4:3 televisions, though its pixels say nothing about that.
fn shape(wide: bool) -> String {
    let across = match wide {
        true => format!("{WIDTH}"),
        false => format!("'if(lte(ih,576),{},{WIDTH})'", HEIGHT * 4 / 3),
    };
    format!(
        "scale=w={across}:h={HEIGHT}:flags=bicubic:out_color_matrix=bt601:out_range=full,\
         setsar=1,pad={WIDTH}:{HEIGHT}:-1:-1,format=yuvj422p"
    )
}

/// Turns the device's own times into ours. Whatever arrives with the least delay shows how
/// they relate, and the rest was merely held up on the way.
#[derive(Default)]
struct Clock {
    /// When the device's time was zero.
    start: Option<Instant>,
    /// The latest time that arrived.
    latest: Duration,
}

impl Clock {
    /// No two clocks run at the same speed, so follow a device that is up to this much
    /// slower.
    const DRIFT: f64 = 0.0005;

    fn when(&mut self, time: Duration, now: Instant) -> Instant {
        let start = now.checked_sub(time).unwrap_or(now);
        let passed = time.saturating_sub(self.latest);
        self.latest = self.latest.max(time);
        let start = match self.start {
            Some(before) => start.min(before + passed.mul_f64(Self::DRIFT)),
            None => start,
        };
        self.start = Some(start);
        start + time
    }
}

/// One frame or a bit of sound.
struct Piece {
    is_picture: bool,
    time: Duration,
    data: Vec<u8>,
}

/// Reads the pieces out of a Matroska stream. That is a series of labels, each followed by
/// a length and either more labels or data.
struct Pieces<R> {
    from: R,
    /// When the current group of pieces starts, in milliseconds.
    group: u64,
}

impl<R: Read> Pieces<R> {
    const SEGMENT: u64 = 0x1853_8067;
    const CLUSTER: u64 = 0x1F43_B675;
    const CLUSTER_TIME: u64 = 0xE7;
    const BLOCK_GROUP: u64 = 0xA0;
    const BLOCK: u64 = 0xA1;
    const SIMPLE_BLOCK: u64 = 0xA3;

    fn new(from: R) -> Self {
        Self { from, group: 0 }
    }

    fn next(&mut self) -> io::Result<Piece> {
        loop {
            let label = self.number(true)?;
            let length = self.number(false)?;
            if matches!(label, Self::SEGMENT | Self::CLUSTER | Self::BLOCK_GROUP) {
                continue; // What is inside comes next.
            }
            if length > LARGEST_PIECE {
                return Err(broken());
            }
            let mut data = vec![0; length as usize];
            self.from.read_exact(&mut data)?;
            match label {
                Self::CLUSTER_TIME => {
                    self.group = data.iter().fold(0, |all, byte| all << 8 | u64::from(*byte));
                }
                Self::BLOCK | Self::SIMPLE_BLOCK => {
                    // The track, the time since the start of the group, and some flags.
                    let [track, high, low, _] = *data.first_chunk().ok_or_else(broken)?;
                    let offset = i64::from(i16::from_be_bytes([high, low]));
                    let time = self.group.saturating_add_signed(offset);
                    data.drain(..4);
                    return Ok(Piece {
                        is_picture: track == 0x81,
                        time: Duration::from_millis(time),
                        data,
                    });
                }
                _ => {}
            }
        }
    }

    /// The zeros a number starts with say how many bytes it has. Labels keep that mark.
    fn number(&mut self, keep_mark: bool) -> io::Result<u64> {
        let mut byte = [0];
        self.from.read_exact(&mut byte)?;
        let more = byte[0].leading_zeros();
        if more > 7 {
            return Err(broken());
        }
        let first = match keep_mark {
            true => byte[0],
            false => byte[0] & (0x7F_u8 >> more),
        };
        let mut number = u64::from(first);
        for _ in 0..more {
            self.from.read_exact(&mut byte)?;
            number = number << 8 | u64::from(byte[0]);
        }
        Ok(number)
    }
}

fn broken() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "unexpected data from FFmpeg")
}

/// Drops the picture if nobody wants it or they cannot keep up.
fn send_picture(shared: &Shared, data: Vec<u8>, captured: Instant) {
    let mut video = shared.video.lock().unwrap();
    let Some(sender) = &*video else { return };
    let frame = finished_frame(data);
    if let Err(TrySendError::Disconnected(_)) = sender.try_send((frame, captured)) {
        *video = None;
    }
}

fn send_sound(shared: &Shared, data: &[u8], captured: Instant) {
    let mut sound = shared.sound.lock().unwrap();
    let Some(sender) = &*sound else { return };
    let samples = data.as_chunks::<2>().0.iter();
    let samples = samples.map(|sample| f32::from(i16::from_le_bytes(*sample)) / 32768.0);
    let chunk = AudioChunk {
        captured,
        samples: samples.collect(),
    };
    if sender.send(Ok(chunk)).is_err() {
        *sound = None;
    }
}

/// The pictures of a device that sends finished video.
pub struct Pictures {
    frames: Receiver<Timed>,
    session: Arc<Session>,
}

impl Pictures {
    pub fn of(session: Arc<Session>) -> Self {
        let (sender, frames) = mpsc::sync_channel(WAITING_FINISHED);
        *session.shared.video.lock().unwrap() = Some(sender);
        Self { frames, session }
    }

    pub fn next_frame(&mut self) -> io::Result<(Frame, Instant)> {
        let deadline = Instant::now() + PATIENCE;
        while !self.session.has_ended() && Instant::now() < deadline {
            match self.frames.recv_timeout(Duration::from_millis(200)) {
                Ok(frame) => return Ok(frame),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the picture stopped. Is the console still on?",
        ))
    }
}

/// The sound of the same device.
pub fn sound_of(session: &Session) -> Receiver<Result<AudioChunk, String>> {
    let (sender, sound) = mpsc::channel();
    *session.shared.sound.lock().unwrap() = Some(sender);
    sound
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use std::process::Command;
    use touchstone_media::tool;

    /// Something that sends video at the speed a real box does.
    fn stand_in(video: &str, more: &[&str], seconds: u32) -> Bytes {
        let sound = "sine=frequency=1000:sample_rate=48000";
        stand_in_with(video, sound, more, seconds)
    }

    fn stand_in_with(video: &str, sound: &str, more: &[&str], seconds: u32) -> Bytes {
        let mut child = Command::new(tool("ffmpeg"))
            .args(["-loglevel", "quiet", "-re", "-f", "lavfi", "-i", video])
            .args(["-re", "-f", "lavfi", "-i", sound])
            .args(["-t", &seconds.to_string(), "-c:v", "libx264"])
            .args(["-preset", "ultrafast", "-g", "15"])
            .args(more)
            .args(["-c:a", "aac", "-ac", "2", "-f", "mpegts", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let bytes = child.stdout.take().unwrap();
        thread::spawn(move || child.wait());
        Box::new(bytes)
    }

    fn choice(name: &str, wide: bool) -> StreamChoice {
        StreamChoice {
            path: name.into(),
            input: Input::Component,
            wide,
        }
    }

    #[test]
    fn an_old_console_becomes_frames_and_sound() {
        let red = "color=red:size=720x480:rate=60000/1001,tinterlace=interleave_top";
        let interlaced = ["-flags", "+ildct+ilme", "-x264opts", "tff=1"];
        let choice = choice("old console", false);
        let session = Session::join(&choice, |_| Ok(stand_in(red, &interlaced, 6))).unwrap();
        let same = Session::join(&choice, |_| panic!("it is open already")).unwrap();
        assert!(Arc::ptr_eq(&session, &same));
        let sound = sound_of(&same);
        let mut pictures = Pictures::of(session);
        drop(same);

        let (frame, _) = pictures.next_frame().unwrap();
        let since = Instant::now();
        let mut count = 0;
        while since.elapsed() < Duration::from_secs(2) {
            pictures.next_frame().unwrap();
            count += 1;
        }
        // Each half picture became a whole one. Slow computers may drop some.
        assert!((70..=135).contains(&count), "{count} frames in 2 seconds");

        assert_eq!((frame.width, frame.height), (1920, 1080));
        let picture = frame.to_rgb().unwrap();
        assert_eq!(picture.dimensions(), (1920, 1080));
        // A 4:3 picture in the middle, with black on both sides.
        for (x, red) in [
            (100, false),
            (230, false),
            (250, true),
            (1670, true),
            (1690, false),
        ] {
            let [r, g, b] = picture.get_pixel(x, 540).0;
            assert!(g < 20 && b < 20 && (r > 200) == red, "{x}: {r} {g} {b}");
        }

        let heard: Vec<_> = sound.try_iter().map(|chunk| chunk.unwrap()).collect();
        let samples: usize = heard.iter().map(|chunk| chunk.samples.len() / 2).sum();
        assert!(samples > 72_000, "{samples} samples in over 2 seconds");
        let loudest = heard
            .last()
            .unwrap()
            .samples
            .iter()
            .fold(0.0, |a: f32, b| a.max(*b));
        assert!(loudest > 0.05, "{loudest}");

        // It ends with the console, and can then be opened again.
        while pictures.next_frame().is_ok() {}
        assert!(sound.iter().count() > 0);
        let again = Session::join(&choice, |_| Err(io::ErrorKind::NotConnected.into()));
        assert_eq!(again.err().unwrap().kind(), io::ErrorKind::NotConnected);
    }

    /// The driver only answers once it can fill the whole request.
    struct HoldsBack(Bytes);

    impl Read for HoldsBack {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            match self.0.read_exact(buffer) {
                Ok(()) => Ok(buffer.len()),
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
                Err(error) => Err(error),
            }
        }
    }

    #[test]
    fn a_still_menu_keeps_all_its_frames() {
        let menu = "testsrc2=size=720x480:rate=60000/1001,tinterlace=interleave_top";
        let more = [
            "-flags",
            "+ildct+ilme",
            "-x264opts",
            "tff=1:nal-hrd=cbr",
            "-b:v",
            "1M",
            "-minrate",
            "1M",
            "-maxrate",
            "1M",
            "-bufsize",
            "200k",
        ];
        let choice = choice("still menu", false);
        let open = |_: &StreamChoice| Ok(Box::new(HoldsBack(stand_in(menu, &more, 8))) as Bytes);
        let mut pictures = Pictures::of(Session::join(&choice, open).unwrap());
        for _ in 0..30 {
            pictures.next_frame().unwrap();
        }
        let since = Instant::now();
        let mut count = 0;
        while since.elapsed() < Duration::from_secs(3) {
            pictures.next_frame().unwrap();
            // Showing it takes time as well.
            thread::sleep(Duration::from_millis(12));
            count += 1;
        }
        assert!(count >= 130, "{count} frames in 3 seconds");
    }

    #[test]
    fn pictures_do_not_wait_for_the_sound() {
        let video = "testsrc2=size=720x480:rate=60000/1001,tinterlace=interleave_top";
        let more = [
            ["-flags", "+ildct+ilme"],
            ["-tune", "zerolatency"],
            ["-b:a", "64k"],
            ["-pes_payload_size", "16000"],
        ];
        let choice = choice("bundled sound", false);
        let open = |_: &StreamChoice| Ok(stand_in(video, more.as_flattened(), 9));
        let mut pictures = Pictures::of(Session::join(&choice, open).unwrap());
        for _ in 0..90 {
            pictures.next_frame().unwrap();
        }
        let mut waits = Vec::new();
        for _ in 0..180 {
            let since = Instant::now();
            pictures.next_frame().unwrap();
            waits.push(since.elapsed());
        }
        // Held back pictures wait for 170 ms and more, about three times per second.
        let long = Duration::from_millis(120);
        let count = waits.iter().filter(|wait| **wait > long).count();
        assert!(count <= 2, "{count} long waits in 3 seconds");
    }

    #[test]
    fn high_definition_and_wide_pictures_fill_the_screen() {
        for (size, wide) in [("1280x720", false), ("720x480", true)] {
            let video = format!("color=red:size={size}:rate=60");
            let choice = choice(size, wide);
            let session = Session::join(&choice, |_| Ok(stand_in(&video, &[], 4))).unwrap();
            let picture = Pictures::of(session).next_frame().unwrap().0;
            let picture = picture.to_rgb().unwrap();
            for x in [5, 1915] {
                assert!(picture.get_pixel(x, 540).0[0] > 200, "{size} at {x}");
            }
        }
    }

    #[test]
    fn old_consoles_may_send_half_as_many_lines() {
        let video = "color=red:size=720x240:rate=60000/1001";
        let choice = choice("240p", false);
        let session = Session::join(&choice, |_| Ok(stand_in(video, &[], 4))).unwrap();
        let picture = Pictures::of(session).next_frame().unwrap().0;
        let picture = picture.to_rgb().unwrap();
        assert!(picture.get_pixel(260, 5).0[0] > 200);
        assert!(picture.get_pixel(200, 540).0[0] < 20);
    }

    #[test]
    fn a_flash_and_a_beep_happen_together() {
        let flash = "color=black:size=720x480:rate=30,\
                     drawbox=c=white:t=fill:enable='lt(mod(t,1),0.1)'";
        let beep = "aevalsrc='if(lt(mod(t,1),0.1),sin(6000*t),0)':s=48000";
        let choice = choice("flash", false);
        let open = |_: &StreamChoice| Ok(stand_in_with(flash, beep, &[], 8));
        let session = Session::join(&choice, open).unwrap();
        let sound = sound_of(&session);
        let mut pictures = Pictures::of(session);
        let mut flashes = Vec::new();
        let mut was_white = true;
        while let Ok((frame, captured)) = pictures.next_frame() {
            let picture = frame.to_rgb().unwrap();
            let white = picture.get_pixel(960, 540).0[0] > 128;
            if white && !was_white {
                flashes.push(captured);
            }
            was_white = white;
        }
        let mut beeps: Vec<Instant> = Vec::new();
        for chunk in sound.try_iter().map(|chunk| chunk.unwrap()) {
            let Some(at) = chunk.samples.iter().position(|sample| sample.abs() > 0.1) else {
                continue;
            };
            let after = Duration::from_secs_f64((at / 2) as f64 / f64::from(SOUND_RATE));
            let heard = chunk.captured + after;
            if beeps
                .last()
                .is_none_or(|last| heard > *last + Duration::from_millis(500))
            {
                beeps.push(heard);
            }
        }
        assert!(flashes.len() >= 3, "{} flashes", flashes.len());
        // The first second is still settling.
        for flash in &flashes[1..] {
            let apart = |beep: &Instant| beep.max(flash).duration_since(*beep.min(flash));
            let nearest = beeps.iter().map(apart).min().unwrap();
            assert!(nearest < Duration::from_millis(45), "{nearest:?} apart");
        }
    }

    #[test]
    fn delays_on_the_way_do_not_change_the_time() {
        let begin = Instant::now();
        let ms = Duration::from_millis;
        let mut clock = Clock::default();
        assert_eq!(clock.when(ms(0), begin + ms(300)), begin + ms(300));
        // It turns out the first one was late.
        assert_eq!(clock.when(ms(100), begin + ms(150)), begin + ms(150));
        let held_up = clock.when(ms(200), begin + ms(290));
        assert!(held_up - (begin + ms(200)) < ms(51));
    }

    /// A television stick showing a white bar that jumps every half picture.
    struct Stick {
        count: u32,
        next: Instant,
    }

    impl Camera for Stick {
        fn fps(&self) -> f64 {
            30.0
        }

        fn next_frame(&mut self) -> io::Result<Frame> {
            if self.count == 90 {
                return Err(io::Error::other("unplugged"));
            }
            thread::sleep(self.next.saturating_duration_since(Instant::now()));
            self.next += Duration::from_micros(33_333);
            let halves = [self.count * 2, self.count * 2 + 1];
            self.count += 1;
            let picture = RgbaImage::from_fn(720, 480, |x, y| {
                // The bottom half picture is the earlier one.
                let half = halves[usize::from(y % 2 == 0)];
                let white = x / 180 == half % 4;
                Rgba([if white { 255 } else { 0 }, 0, 0, 255])
            });
            let empty = Frame {
                code: "UYVY".into(),
                data: Vec::new(),
                ..finished_frame(Vec::new())
            };
            Ok(empty.redrawn(&picture).unwrap())
        }
    }

    #[test]
    fn a_television_stick_gets_whole_pictures() {
        let stick = Stick {
            count: 0,
            next: Instant::now(),
        };
        let repair = Repair::Interlaced { top_first: false };
        let mut pictures = Repaired::start(stick, repair, false).unwrap();
        assert_eq!(pictures.fps(), 60.0);
        let mut times = Vec::new();
        let mut bars = Vec::new();
        let problem = loop {
            match pictures.next_frame() {
                Ok((frame, captured)) => {
                    let picture = frame.to_rgb().unwrap();
                    assert_eq!(picture.dimensions(), (1920, 1080));
                    assert!(picture.get_pixel(120, 540).0[0] < 40);
                    let lit = |bar: &u32| picture.get_pixel(420 + bar * 360, 540).0[0] > 150;
                    bars.extend((0..4).find(lit));
                    times.push(captured);
                }
                Err(error) => break error,
            }
        };
        assert_eq!(problem.to_string(), "unplugged");
        assert!(times.is_sorted() && times.len() > 30, "{}", times.len());
        // A busy computer skips some. In the wrong order the bar would always step back.
        let steps: Vec<u32> = bars.windows(2).map(|w| (w[1] + 4 - w[0]) % 4).collect();
        let count = |step| steps.iter().filter(|other| **other == step).count();
        assert!(count(1) > count(3) * 2, "{steps:?}");
    }
}
