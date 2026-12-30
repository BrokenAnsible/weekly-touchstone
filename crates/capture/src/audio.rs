//! Sound in from a device, and live listening out to the speakers.

use std::collections::VecDeque;
use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{BufferSize, ErrorKind, FromSample, Sample, SampleFormat, SizedSample, StreamConfig};

use crate::stream::{self, Session, StreamChoice};
use crate::{contains, open_bytes};

/// Small enough to feel immediate, large enough not to stutter.
const BUFFER_FRAMES: u32 = 512;
/// 50 ms at 48 kHz, for playback that does not have to match a picture.
const STEADY_BUFFER_FRAMES: u32 = 2400;

/// A short piece of sound: left, right, left, right...
#[derive(Clone)]
pub struct AudioChunk {
    /// When the first sample was heard.
    pub captured: Instant,
    pub samples: Arc<[f32]>,
}

/// Which sound input to open.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundChoice {
    /// Whatever the system is set to use.
    Default,
    /// The one whose name contains this.
    Named(String),
    /// The one built into this USB device.
    #[cfg(target_os = "linux")]
    Usb(std::path::PathBuf),
    /// The one inside the video that this device sends.
    Stream(StreamChoice),
}

/// An open input, already sending sound.
pub struct AudioSource {
    pub name: String,
    /// Samples per second, for each side.
    pub rate: u32,
    chunks: Receiver<Result<AudioChunk, String>>,
    open: Open,
}

/// Whatever has to stay open for the sound to keep coming.
#[allow(dead_code)] // Only held until it is dropped.
enum Open {
    Input(OpenStream),
    Stream(Arc<Session>),
}

impl AudioSource {
    pub fn open(choice: &SoundChoice) -> io::Result<Self> {
        let missing = |message| io::Error::new(io::ErrorKind::NotFound, message);
        let device = match choice {
            SoundChoice::Stream(choice) => {
                let session = Session::join(choice, open_bytes)?;
                return Ok(Self {
                    name: "sound from the same device".into(),
                    rate: stream::SOUND_RATE,
                    chunks: stream::sound_of(&session),
                    open: Open::Stream(session),
                });
            }
            SoundChoice::Default => cpal::default_host()
                .default_input_device()
                .ok_or_else(|| missing("no sound input found".into()))?,
            SoundChoice::Named(wanted) => {
                find_input(|device| name_of(device).is_some_and(|name| contains(&name, wanted)))?
                    .ok_or_else(|| missing(format!("no sound input matches \"{wanted}\"")))?
            }
            #[cfg(target_os = "linux")]
            SoundChoice::Usb(usb) => find_usb_input(usb)?
                .ok_or_else(|| missing("this device's own sound is not available".into()))?,
        };
        let supported = device.default_input_config().map_err(other)?;
        let name = name_of(&device).unwrap_or_else(|| "sound input".into());

        let mut config = supported.config();
        config.buffer_size = BufferSize::Fixed(BUFFER_FRAMES);
        let open = |config: StreamConfig| -> io::Result<_> {
            let (sender, chunks) = mpsc::channel();
            let stream = match supported.sample_format() {
                SampleFormat::F32 => listen::<f32>(&device, config, sender),
                SampleFormat::I16 => listen::<i16>(&device, config, sender),
                SampleFormat::I32 => listen::<i32>(&device, config, sender),
                SampleFormat::U8 => listen::<u8>(&device, config, sender),
                format => {
                    return Err(io::Error::new(
                        io::ErrorKind::Unsupported,
                        format!("cannot read {format} sound yet"),
                    ));
                }
            }
            .map_err(other)?;
            stream.play().map_err(other)?;
            Ok((stream, chunks))
        };
        // Not every device lets us choose the buffer size.
        let (stream, chunks) = open(config).or_else(|_| open(supported.config()))?;
        Ok(Self {
            name,
            rate: config.sample_rate,
            chunks,
            open: Open::Input(OpenStream(Some(stream))),
        })
    }

    /// Opens the speakers to listen along.
    pub fn monitor(&self) -> io::Result<Monitor> {
        match &self.open {
            Open::Input(_) => Monitor::open(self.rate),
            // This arrives in larger pieces, so it takes more reserve not to stutter.
            Open::Stream(_) => Monitor::with(self.rate, STEADY_BUFFER_FRAMES, 120),
        }
    }

    /// Waits for sound. `None` means none arrived in time, which is not an error.
    pub fn next_chunk(&self, timeout: Duration) -> io::Result<Option<AudioChunk>> {
        match self.chunks.recv_timeout(timeout) {
            Ok(Ok(chunk)) => Ok(Some(chunk)),
            Ok(Err(error)) => Err(io::Error::other(error)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err(io::Error::other("the sound input closed")),
        }
    }
}

fn find_input(wanted: impl Fn(&cpal::Device) -> bool) -> io::Result<Option<cpal::Device>> {
    Ok(named_host().input_devices().map_err(other)?.find(wanted))
}

/// The sound service builds an input's id from the same name that Linux gives the USB
/// sound card, so there is no guessing.
#[cfg(target_os = "linux")]
fn find_usb_input(usb: &std::path::Path) -> io::Result<Option<cpal::Device>> {
    let Some(card) = crate::usb::sound_card_name(usb) else {
        return Ok(None);
    };
    find_input(|device| {
        let id = device.id().map(|id| id.to_string()).unwrap_or_default();
        is_from_card(&id, &card)
    })
}

/// Such as `alsa_input.usb-MACROSILICON_USB_Video-02.analog-stereo` for the card
/// `usb-MACROSILICON_USB_Video-02`.
#[cfg(target_os = "linux")]
fn is_from_card(id: &str, card: &str) -> bool {
    id.split_once("alsa_input.")
        .and_then(|(_, rest)| rest.strip_prefix(card))
        .is_some_and(|rest| rest.starts_with('.'))
}

/// The names of the connected sound inputs.
pub fn sound_inputs() -> io::Result<Vec<String>> {
    let devices = named_host().input_devices().map_err(other)?;
    Ok(devices.filter_map(|device| name_of(&device)).collect())
}

/// On Linux, the sound service lists devices by the names people see in their settings.
/// Without it, ALSA's more cryptic list still works.
fn named_host() -> cpal::Host {
    #[cfg(target_os = "linux")]
    if let Ok(host) = cpal::host_from_id(cpal::HostId::PulseAudio)
        && host.input_devices().is_ok_and(|mut d| d.next().is_some())
    {
        return host;
    }
    cpal::default_host()
}

fn name_of(device: &cpal::Device) -> Option<String> {
    device.description().ok().map(|d| d.name().to_string())
}

fn listen<T>(
    device: &cpal::Device,
    config: StreamConfig,
    sender: Sender<Result<AudioChunk, String>>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = usize::from(config.channels);
    let rate = config.sample_rate;
    let failed = sender.clone();
    device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            // Go by when the sound arrived. Drivers also report its age, but some get
            // that wrong by a third of a second just after opening.
            let frames = data.len() / channels.max(1);
            let length = Duration::from_secs_f64(frames as f64 / f64::from(rate));
            let now = Instant::now();
            // The receiver only goes away when the source is being closed.
            let _ = sender.send(Ok(AudioChunk {
                captured: now.checked_sub(length).unwrap_or(now),
                samples: to_stereo(data, channels),
            }));
        },
        move |error| {
            // Others, such as a brief overrun, sort themselves out.
            if is_fatal(&error) {
                let _ = failed.send(Err(error.to_string()));
            }
        },
        None,
    )
}

fn is_fatal(error: &cpal::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::DeviceNotAvailable | ErrorKind::StreamInvalidated
    )
}

/// One channel goes to both sides. Channels past the second are left out.
fn to_stereo<T>(data: &[T], channels: usize) -> Arc<[f32]>
where
    T: Sample,
    f32: FromSample<T>,
{
    data.chunks_exact(channels.max(1))
        .flat_map(|frame| {
            let left = frame[0].to_sample::<f32>();
            let right = frame.get(1).map_or(left, |s| s.to_sample::<f32>());
            [left, right]
        })
        .collect()
}

/// Plays sound through the default speakers as it comes in.
pub struct Monitor {
    queue: Arc<Mutex<Queue>>,
    _stream: OpenStream,
}

impl Monitor {
    /// For live sound, which has to be heard at once.
    pub fn open(rate: u32) -> io::Result<Self> {
        Self::with(rate, BUFFER_FRAMES, 40)
    }

    /// For music on its own. Plays about a quarter of a second later, but does not stutter when the
    /// computer is busy.
    pub fn steady(rate: u32) -> io::Result<Self> {
        Self::with(rate, STEADY_BUFFER_FRAMES, 200)
    }

    fn with(rate: u32, buffer_frames: u32, reserve_ms: usize) -> io::Result<Self> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no speakers found"))?;
        let queue = Arc::new(Mutex::new(Queue::new(rate, reserve_ms)));
        let open = |buffer_size| {
            let queue = queue.clone();
            let config = StreamConfig {
                channels: 2,
                sample_rate: rate,
                buffer_size,
            };
            device.build_output_stream(
                config,
                move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                    queue.lock().unwrap().fill(out);
                },
                |_| {},
                None,
            )
        };
        let stream = open(BufferSize::Fixed(buffer_frames))
            .or_else(|_| open(BufferSize::Default))
            .map_err(other)?;
        stream.play().map_err(other)?;
        Ok(Self {
            queue,
            _stream: OpenStream(Some(stream)),
        })
    }

    pub fn play(&self, samples: &[f32]) {
        self.queue.lock().unwrap().add(samples);
    }
}

/// Keeps a small reserve, since the input and the speakers run on separate clocks.
struct Queue {
    samples: VecDeque<f32>,
    reserve: usize,
    /// Waiting for the reserve to fill up.
    filling: bool,
}

impl Queue {
    fn new(rate: u32, reserve_ms: usize) -> Self {
        Self {
            samples: VecDeque::new(),
            reserve: rate as usize * reserve_ms / 1000 * 2,
            filling: true,
        }
    }

    fn add(&mut self, samples: &[f32]) {
        self.samples.extend(samples);
        // Too far behind to feel live, so jump ahead.
        if self.samples.len() > self.reserve * 4 {
            let extra = (self.samples.len() - self.reserve) / 2 * 2;
            self.samples.drain(..extra);
        }
        if self.samples.len() >= self.reserve {
            self.filling = false;
        }
    }

    fn fill(&mut self, out: &mut [f32]) {
        for slot in out {
            *slot = match self.filling {
                true => 0.0,
                false => self.samples.pop_front().unwrap_or_else(|| {
                    self.filling = true;
                    0.0
                }),
            };
        }
    }
}

/// Closing a stream can wait forever if the system's sound service has gone away, so
/// it happens on a thread that nothing waits for.
struct OpenStream(Option<cpal::Stream>);

impl Drop for OpenStream {
    fn drop(&mut self) {
        let stream = self.0.take();
        thread::spawn(move || drop(stream));
    }
}

fn other(error: cpal::Error) -> io::Error {
    io::Error::other(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn inputs_are_matched_to_their_card() {
        let id = "pulseaudio:alsa_input.usb-MACROSILICON_USB_Video-02.analog-stereo";
        assert!(is_from_card(id, "usb-MACROSILICON_USB_Video-02"));
        assert!(!is_from_card(id, "usb-MACROSILICON_USB_Video-0"));
        let speakers = "pulseaudio:alsa_output.usb-MACROSILICON_USB_Video-02.analog-stereo.monitor";
        assert!(!is_from_card(speakers, "usb-MACROSILICON_USB_Video-02"));
    }

    #[test]
    fn any_layout_becomes_stereo() {
        assert_eq!(*to_stereo(&[0.5_f32, -0.5], 1), [0.5, 0.5, -0.5, -0.5]);
        assert_eq!(*to_stereo(&[0.1_f32, 0.2, 0.9, 0.9], 4), [0.1, 0.2]);
        assert_eq!(*to_stereo(&[i16::MIN, 0], 2), [-1.0, 0.0]);
    }

    #[test]
    fn the_queue_waits_for_a_reserve_and_never_falls_far_behind() {
        let mut queue = Queue::new(1000, 40); // 40 frames, 80 samples
        let mut out = [9.0; 4];
        queue.add(&[1.0; 40]);
        queue.fill(&mut out);
        assert_eq!(out, [0.0; 4]);
        queue.add(&[1.0; 40]);
        queue.fill(&mut out);
        assert_eq!(out, [1.0; 4]);
        queue.add(&[1.0; 1000]);
        assert_eq!(queue.samples.len(), 80);
    }
}
