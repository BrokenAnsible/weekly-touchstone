//! The part of setup that finds devices and turns them into numbered sources.

use std::collections::BTreeMap;
use std::io;
use std::thread;
use std::time::{Duration, Instant};

use touchstone_capture::{VideoDevice, guess_kind, scan_video_devices};
use touchstone_core::{Config, Kind, Source};

use crate::ask::Ask;
use crate::doctor;

/// How long a device may take to appear after it is plugged in.
const PLUG_IN_TIME: Duration = Duration::from_secs(10);

type Sources = BTreeMap<u8, Source>;

pub fn run(config: &Config, ask: &mut impl Ask) -> io::Result<Sources> {
    let mut devices = usable()?;
    match devices.len() {
        0 => println!("I found no video devices."),
        1 => println!("I found 1 video device."),
        n => println!("I found {n} video devices."),
    }
    let mut sources = plan(&devices, &config.sources, ask);

    // Someone with nothing connected needs help. Someone with a device may be done.
    let mut more = match devices.is_empty() {
        true => ask.yes("Do you have a device I should be able to see?", true),
        false => ask.yes("Is a device missing from this list?", false),
    };
    while more {
        if let Some(found) = replug(&devices, ask)? {
            devices.push(found);
            sources = plan(&devices, &sources, ask);
        }
        more = ask.yes("Is another device missing?", false);
    }

    println!();
    for source in touchstone_capture::sources(&Config {
        sources: sources.clone(),
        ..config.clone()
    })? {
        println!("Testing {}...", source.name);
        doctor::print("Picture", &doctor::picture(&source));
        doctor::print("Sound", &doctor::sound(&source));
    }
    Ok(sources)
}

fn usable() -> io::Result<Vec<VideoDevice>> {
    let scan = scan_video_devices()?;
    for problem in &scan.problems {
        println!(
            "I cannot open {}: {}",
            problem.path.display(),
            problem.error
        );
        if problem.error.kind() == io::ErrorKind::PermissionDenied {
            println!("  To allow it, run: sudo usermod -aG video $USER");
            println!("  Then log out, log back in, and run setup again.");
        }
    }
    let (good, unread): (Vec<_>, Vec<_>) = scan
        .devices
        .into_iter()
        .partition(|device| device.is_usable());
    for device in unread {
        let codes: Vec<_> = device.formats.iter().map(|f| f.code.as_str()).collect();
        println!(
            "{} only sends video in a format I cannot read yet ({}).",
            device.short_name(),
            codes.join(", ")
        );
    }
    Ok(good)
}

/// Keeps the sources there already are, and gives every new device the next free number.
fn plan(devices: &[VideoDevice], before: &Sources, ask: &mut impl Ask) -> Sources {
    let mut sources = before.clone();
    let mut new = Vec::new();
    for device in devices {
        let known = before
            .iter()
            .find(|(_, source)| device.matches(&source.video));
        match known {
            Some((number, source)) => {
                println!(
                    "\n  {number}. {}, set up already: {}",
                    source.name,
                    describe(device)
                );
            }
            None => new.push(device),
        }
    }
    // Capture devices come first, since they are what this is for.
    new.sort_by_key(|device| guess_kind(device) != Kind::Capture);
    for device in new {
        let Some(number) = (1..=9).find(|number| !sources.contains_key(number)) else {
            println!(
                "\nAll nine numbers are taken, so I left out {}.",
                device.short_name()
            );
            continue;
        };
        println!("\n  {number}. {}", describe(device));
        let guess = guess_kind(device);
        let question = match guess {
            Kind::Capture => "     This looks like a capture device. Is that right?",
            Kind::Webcam => "     This looks like a webcam. Is that right?",
        };
        let kind = match (ask.yes(question, true), guess) {
            (true, guess) => guess,
            (false, Kind::Capture) => Kind::Webcam,
            (false, Kind::Webcam) => Kind::Capture,
        };
        println!("     {}", describe_sound(device, kind));
        let name = ask.text("     What should I call it?", &free_name(kind, &sources));
        sources.insert(
            number,
            Source {
                name,
                kind,
                video: identify(device, devices),
                ..Source::default()
            },
        );
    }
    sources
}

fn describe(device: &VideoDevice) -> String {
    if device.sends_stream() {
        return format!("{}, the size depends on the console", device.short_name());
    }
    let mode = device.best_mode();
    let size = mode.map_or("unknown size".into(), |mode| match mode.max_fps {
        Some(fps) => format!("{}x{} at {fps:.0} fps", mode.width, mode.height),
        None => format!("{}x{}", mode.width, mode.height),
    });
    format!("{}, {size}", device.short_name())
}

fn describe_sound(device: &VideoDevice, kind: Kind) -> &'static str {
    if device.sends_stream() {
        return "Its sound comes with the picture.";
    }
    match (device.own_sound(), kind) {
        (Some(_), _) => "Its sound comes from the same device.",
        (None, Kind::Webcam) => "It has no microphone, so I will use your default sound input.",
        (None, Kind::Capture) => "I cannot find its sound, so it will be silent for now.",
    }
}

fn free_name(kind: Kind, sources: &Sources) -> String {
    let base = match kind {
        Kind::Capture => "Capture",
        Kind::Webcam => "Webcam",
    };
    let taken = |name: &str| sources.values().any(|source| source.name == name);
    let numbered = (2..).map(|n| format!("{base} {n}"));
    std::iter::once(base.to_string())
        .chain(numbered)
        .find(|name| !taken(name))
        .expect("there are endless numbers")
}

/// The device's name, which works in any port. Two of the same device can only be told
/// apart by their paths.
fn identify(device: &VideoDevice, all: &[VideoDevice]) -> String {
    let same_name = all.iter().filter(|other| other.name == device.name).count();
    match (same_name, &device.stable_path) {
        (2.., Some(path)) => path.to_string_lossy().into(),
        (2.., None) => device.path.to_string_lossy().into(),
        _ => device.name.clone(),
    }
}

/// Finds a device by what disappears and comes back.
fn replug(known: &[VideoDevice], ask: &mut impl Ask) -> io::Result<Option<VideoDevice>> {
    println!();
    ask.line("Unplug the device from this computer, then press Enter. ");
    thread::sleep(Duration::from_secs(1));
    let paths = |devices: &[VideoDevice]| -> Vec<_> {
        devices.iter().map(|device| device.path.clone()).collect()
    };
    let before = paths(&usable()?);
    #[cfg(target_os = "linux")]
    let usb_before = touchstone_capture::usb_devices();

    ask.line("Now plug it back in, then press Enter. ");
    println!("Looking...");
    let deadline = Instant::now() + PLUG_IN_TIME;
    while Instant::now() < deadline {
        let now = scan_video_devices()?.devices;
        let back = now
            .into_iter()
            .find(|device| device.is_usable() && !before.contains(&device.path));
        if let Some(device) = back {
            println!("Found it: {}", describe(&device));
            if known.iter().any(|other| other.name == device.name) {
                println!("It was on the list already.");
                return Ok(None);
            }
            return Ok(Some(device));
        }
        thread::sleep(Duration::from_millis(500));
    }

    #[cfg(target_os = "linux")]
    if let Some(device) = touchstone_capture::usb_devices()
        .into_iter()
        .find(|device| !usb_before.contains(device))
    {
        println!(
            "I can see {} on USB, but it offers no video I can use.",
            device.name
        );
        println!("  - Capture devices often need their power or HDMI cable in first.");
        println!("  - `touchstone report` has details you can share to get help.");
        return Ok(None);
    }
    println!("Nothing new appeared. The usual reasons are:");
    println!("  - The cable only carries power. Try the one that came with the device.");
    println!("  - The port or hub has a problem. Try a port on the computer itself.");
    println!("  - The device needs its own power, or is switched off.");
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use touchstone_capture::{VideoFormat, VideoMode};

    struct Script(VecDeque<&'static str>);

    impl Ask for Script {
        fn line(&mut self, _: &str) -> String {
            self.0.pop_front().unwrap_or_default().into()
        }
    }

    fn answers<const N: usize>(answers: [&'static str; N]) -> Script {
        Script(answers.into())
    }

    fn device(name: &str, path: &str) -> VideoDevice {
        VideoDevice {
            name: name.into(),
            path: path.into(),
            stable_path: Some(format!("/dev/v4l/by-id{path}").into()),
            usb: None,
            formats: vec![VideoFormat {
                code: "MJPG".into(),
                description: String::new(),
                modes: vec![VideoMode {
                    width: 1920,
                    height: 1080,
                    max_fps: Some(60.0),
                }],
            }],
        }
    }

    #[test]
    fn pressing_enter_all_the_way_works() {
        let devices = [
            device("Integrated Camera: Integrated C", "/dev/video0"),
            device("USB3.0 HD Video Capture", "/dev/video2"),
        ];
        let sources = plan(&devices, &Sources::new(), &mut answers([]));
        let found: Vec<_> = sources
            .iter()
            .map(|(n, s)| (*n, s.name.as_str(), s.kind, s.video.as_str()))
            .collect();
        assert_eq!(
            found,
            [
                (1, "Capture", Kind::Capture, "USB3.0 HD Video Capture"),
                (2, "Webcam", Kind::Webcam, "Integrated Camera: Integrated C"),
            ]
        );
    }

    #[test]
    fn a_wrong_guess_can_be_corrected_and_named() {
        let devices = [device("USB2.0 Thing", "/dev/video0")];
        let sources = plan(&devices, &Sources::new(), &mut answers(["n", "Switch"]));
        assert_eq!(sources[&1].kind, Kind::Capture);
        assert_eq!(sources[&1].name, "Switch");
    }

    #[test]
    fn running_it_again_keeps_names_and_numbers() {
        let camera = device("Integrated Camera", "/dev/video0");
        let mut before = plan(
            std::slice::from_ref(&camera),
            &Sources::new(),
            &mut answers(["", "Me"]),
        );
        // Unplugged today, but still wanted.
        before.insert(
            3,
            Source {
                name: "PS5".into(),
                video: "Some Card".into(),
                ..Source::default()
            },
        );
        let devices = [camera, device("Cam Link 4K", "/dev/video2")];
        let after = plan(&devices, &before, &mut answers([]));
        assert_eq!((&after[&1], &after[&3]), (&before[&1], &before[&3]));
        assert_eq!(after[&2].name, "Capture");
    }

    #[test]
    fn twins_are_told_apart_by_path() {
        let devices = [
            device("USB Video", "/dev/video0"),
            device("USB Video", "/dev/video2"),
        ];
        let sources = plan(&devices, &Sources::new(), &mut answers([]));
        assert_eq!(sources[&1].video, "/dev/v4l/by-id/dev/video0");
        assert_eq!(sources[&2].video, "/dev/v4l/by-id/dev/video2");
        assert_eq!(sources[&2].name, "Capture 2");
    }
}
