//! Sends what is recorded to a streaming service. Always to one at a time.

mod audience;
mod relay;
mod service;
mod swap;

use std::io;
use std::time::Instant;

use touchstone_capture::Frame;
use touchstone_media::Encoder;
pub use touchstone_record::Quality;
use touchstone_record::{Output, Recording};
use touchstone_secrets::Secret;

pub use audience::{Audience, AudienceAddress, Viewers, Watcher};
pub use relay::{Phase, Relay, Traffic};
pub use service::{Address, KNOWN, Service, last_used, saved};

/// A running broadcast. Stop the recording first and then the relay.
pub struct Broadcast {
    /// Takes the same frames and sounds as a recording, but on its own, so neither can hold
    /// up the other.
    pub recording: Recording,
    relay: Relay,
}

impl Broadcast {
    pub fn start(
        service: &Service,
        key: &Secret,
        started: Instant,
        // What the pictures look like, and how many there are in a second.
        (sample, fps): (&Frame, f64),
        sound_rate: Option<u32>,
        encoder: &Encoder,
        quality: Quality,
    ) -> io::Result<Self> {
        let address = Address::parse(&service.url)?;
        let relay = Relay::start(address, key)?;
        let output = Output::Stream {
            args: relay.ffmpeg_args(),
            quality,
        };
        let recording = Recording::start(output, started, sample, fps, sound_rate, encoder)?;
        Ok(Self { recording, relay })
    }

    pub fn split(self) -> (Recording, Relay) {
        (self.recording, self.relay)
    }
}
