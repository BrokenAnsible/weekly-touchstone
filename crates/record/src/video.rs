//! Records frames to a video file through FFmpeg.

use std::io::{self, Write};
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use touchstone_capture::Frame;
use touchstone_media::{Encoder, Running, ffmpeg};

/// About a second of video, to ride out short stalls.
const QUEUE_FRAMES: usize = 60;

enum Message {
    /// A frame, and how long after the start it was captured.
    Frame(Arc<Frame>, Duration),
    Stop(Duration),
}

pub struct Recording {
    sender: SyncSender<Message>,
    writer: JoinHandle<io::Result<()>>,
}

impl Recording {
    /// Starts recording frames that look like `sample` to an MKV file.
    pub fn start(path: &Path, sample: &Frame, fps: f64, encoder: &Encoder) -> io::Result<Self> {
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
            .args(["-i", "pipe:0"])
            // A keyframe every second makes the recording quick to jump around in.
            .args(encoder.output_args(&filter, fps.round().max(1.0) as u32))
            .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
            .args(["-color_trc", "bt709", "-color_range", "tv"])
            .arg(path);
        let mut running = Running::start(&mut command)?;
        let stdin = running.child.stdin.take().expect("stdin was piped");

        let (sender, receiver) = mpsc::sync_channel(QUEUE_FRAMES);
        let writer = thread::spawn(move || {
            let written = write_frames(stdin, &receiver, fps);
            // FFmpeg's own message says more than "broken pipe".
            running.wait().and(written)
        });
        Ok(Self { sender, writer })
    }

    /// Adds a frame captured `at` this long after the start. Never waits: if the
    /// encoder is far behind, the frame is skipped and the one before it shown longer.
    pub fn push(&self, frame: Arc<Frame>, at: Duration) {
        let _ = self.sender.try_send(Message::Frame(frame, at));
    }

    /// Whether FFmpeg has given up, for example because the disk is full.
    /// `stop` then says why.
    pub fn is_broken(&self) -> bool {
        self.writer.is_finished()
    }

    /// Finishes the file, making the video last exactly until `at`.
    pub fn stop(self, at: Duration) -> io::Result<()> {
        // If this fails the writer has already ended, and says why below.
        let _ = self.sender.send(Message::Stop(at));
        drop(self.sender);
        self.writer
            .join()
            .unwrap_or_else(|_| Err(io::Error::other("the recorder crashed")))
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

    #[test]
    fn the_video_lasts_as_long_as_the_recording() {
        let path = std::env::temp_dir().join(format!("touchstone-rec-{}.mkv", std::process::id()));
        let picture = |value| {
            Arc::new(Frame {
                width: 320,
                height: 180,
                stride: 640,
                code: "YUYV".into(),
                data: vec![value; 640 * 180],
            })
        };
        let recording = Recording::start(&path, &picture(0), 30.0, &Encoder::X264).unwrap();
        for n in 0..20 {
            recording.push(picture(n), Duration::from_millis(u64::from(n) * 47));
        }
        recording.stop(Duration::from_secs(2)).unwrap();
        let length = video_duration_ms(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!((length - 2000).abs() <= 34, "got {length} ms");
    }
}
