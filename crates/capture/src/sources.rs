//! Sources: a picture and the sound that belongs to it, chosen by number.

use std::io;

use touchstone_core::{Config, Input, Kind};

use crate::{
    AudioSource, SoundChoice, StreamChoice, VideoDevice, VideoSource, contains, find_video_device,
    scan_video_devices,
};

#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    pub number: u8,
    pub name: String,
    pub kind: Kind,
    /// Part of the device's name, or its path.
    video: String,
    /// Part of the input's name, or empty for the usual choice.
    audio: String,
    input: Input,
    wide: bool,
}

/// The sources in the config file, or whatever is connected if it has none.
pub fn sources(config: &Config) -> io::Result<Vec<Source>> {
    if !config.sources.is_empty() {
        let sources = config.sources.iter().map(|(number, source)| Source {
            number: *number,
            name: match source.name.is_empty() {
                true => format!("Source {number}"),
                false => source.name.clone(),
            },
            kind: source.kind,
            video: source.video.clone(),
            audio: source.audio.clone(),
            input: source.input,
            wide: source.wide,
        });
        return Ok(sources.collect());
    }
    if !config.video.device.is_empty() {
        return Ok(vec![Source {
            number: 1,
            name: config.video.device.clone(),
            kind: Kind::Webcam,
            video: config.video.device.clone(),
            audio: config.audio.device.clone(),
            input: Input::default(),
            wide: false,
        }]);
    }
    let devices = scan_video_devices()?.devices;
    let usable = devices.iter().filter(|device| device.is_usable());
    Ok(usable
        .zip(1..=9)
        .map(|(device, number)| Source {
            number,
            name: device.short_name(),
            kind: guess_kind(device),
            video: device.path.to_string_lossy().into(),
            audio: config.audio.device.clone(),
            input: Input::default(),
            wide: false,
        })
        .collect())
}

impl Source {
    /// A place without a camera, where a character is tried on.
    pub fn dressing_room(number: u8) -> Self {
        Self {
            number,
            name: "Dressing room".into(),
            kind: Kind::DressingRoom,
            video: String::new(),
            audio: String::new(),
            input: Input::default(),
            wide: false,
        }
    }

    pub fn is_dressing_room(&self) -> bool {
        self.kind == Kind::DressingRoom
    }

    pub fn video_device(&self) -> io::Result<VideoDevice> {
        find_video_device(&self.video)
    }

    pub fn open_video(&self) -> io::Result<VideoSource> {
        let device = self.video_device()?;
        match device.sends_stream() {
            true => VideoSource::open_stream(&self.stream_choice(&device)),
            false => VideoSource::open_camera(&self.stream_choice(&device)),
        }
    }

    fn stream_choice(&self, device: &VideoDevice) -> StreamChoice {
        StreamChoice {
            path: device.path.clone(),
            input: self.input,
            wide: self.wide,
        }
    }

    /// Works out where the sound should come from. A capture device's sound is its own.
    /// If that is missing, using a microphone instead would only hide the problem.
    pub fn sound_choice(&self) -> io::Result<SoundChoice> {
        if !self.audio.is_empty() {
            return Ok(SoundChoice::Named(self.audio.clone()));
        }
        let device = self.video_device()?;
        if device.sends_stream() {
            return Ok(SoundChoice::Stream(self.stream_choice(&device)));
        }
        let own = device.own_sound();
        match (own, self.kind) {
            (Some(own), _) => Ok(own),
            (None, Kind::Webcam) => Ok(SoundChoice::Default),
            (None, Kind::Capture | Kind::DressingRoom) => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} has no sound of its own", self.name),
            )),
        }
    }

    /// Switches inside the device that keep its own sound off.
    #[cfg(target_os = "linux")]
    pub fn off_switches(&self) -> Vec<crate::OffSwitch> {
        let device = self.video_device().ok().filter(|_| self.audio.is_empty());
        let usb = device.and_then(|device| crate::usb::of_video(&device.path));
        usb.map(|usb| crate::usb::off_switches(&usb))
            .unwrap_or_default()
    }

    pub fn open_sound(&self) -> io::Result<AudioSource> {
        AudioSource::open(&self.sound_choice()?)
    }
}

impl VideoDevice {
    /// The sound input inside the same USB device, if it has one.
    pub fn own_sound(&self) -> Option<SoundChoice> {
        #[cfg(target_os = "linux")]
        {
            let usb = self.usb.as_ref()?;
            crate::usb::sound_card_name(usb)?;
            Some(SoundChoice::Usb(usb.clone()))
        }
        #[cfg(not(target_os = "linux"))]
        None
    }

    /// Drivers often give a name twice, as in `Integrated Camera: Integrated C`.
    pub fn short_name(&self) -> String {
        match self.name.split_once(": ") {
            Some((name, _)) => name.into(),
            None => self.name.clone(),
        }
    }
}

/// Capture devices and webcams look the same to the computer, so this can be wrong.
pub fn guess_kind(device: &VideoDevice) -> Kind {
    const HINTS: [&str; 10] = [
        "capture",
        "hauppauge",
        "hdmi",
        "cam link",
        "elgato",
        "avermedia",
        "magewell",
        "macrosilicon",
        "ugreen",
        "usb video",
    ];
    match HINTS.iter().any(|hint| contains(&device.name, hint)) {
        true => Kind::Capture,
        false => Kind::Webcam,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(name: &str) -> VideoDevice {
        VideoDevice {
            name: name.into(),
            path: "/dev/video9".into(),
            stable_path: None,
            usb: None,
            formats: Vec::new(),
        }
    }

    #[test]
    fn kinds_are_guessed_from_names() {
        assert_eq!(guess_kind(&device("USB Video: USB Video")), Kind::Capture);
        assert_eq!(guess_kind(&device("Cam Link 4K")), Kind::Capture);
        let webcam = device("Integrated Camera: Integrated C");
        assert_eq!(guess_kind(&webcam), Kind::Webcam);
        assert_eq!(webcam.short_name(), "Integrated Camera");
    }

    #[test]
    fn sources_come_from_the_config_in_order() {
        let mut config = Config::default();
        for (number, name) in [(3, ""), (1, "Switch")] {
            let source = touchstone_core::Source {
                name: name.into(),
                video: "x".into(),
                audio: "Line In".into(),
                ..Default::default()
            };
            config.sources.insert(number, source);
        }
        let sources = sources(&config).unwrap();
        let names: Vec<_> = sources
            .iter()
            .map(|s| (s.number, s.name.as_str()))
            .collect();
        assert_eq!(names, [(1, "Switch"), (3, "Source 3")]);
        let choice = sources[0].sound_choice().unwrap();
        assert_eq!(choice, SoundChoice::Named("Line In".into()));
    }
}
