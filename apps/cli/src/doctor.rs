//! Checks everything the app depends on, by really using it.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use touchstone_capture::{AudioSource, VideoSource, find_video_device};
use touchstone_core::Config;
use touchstone_media::{Encoder, install, tool, version};

/// What is fine, or what is wrong and how to fix it.
type Check = Result<String, String>;

pub fn run() -> ExitCode {
    let (config, config_check) = match Config::load() {
        Ok(config) => {
            let file = Config::path().filter(|path| path.exists());
            let note = file.map_or("using defaults".into(), |path| path.display().to_string());
            (config, Ok(note))
        }
        Err(error) => (Config::default(), Err(error.to_string())),
    };
    let checks = [
        ("Config", config_check),
        ("FFmpeg", ffmpeg()),
        ("Encoders", encoders()),
        ("Camera", camera(&config)),
        ("Sound", sound(&config)),
        ("Recordings", folder(config.folders.recordings())),
        ("Screenshots", folder(config.folders.screenshots())),
    ];

    let mut problems = 0;
    for (name, check) in checks {
        match check {
            Ok(note) => println!("  ok   {name:<12} {note}"),
            Err(problem) => {
                problems += 1;
                println!("  BAD  {name:<12} {problem}");
            }
        }
    }
    println!();
    match problems {
        0 => println!("Everything works."),
        1 => println!("1 problem found."),
        n => println!("{n} problems found."),
    }
    ExitCode::from(u8::from(problems > 0))
}

fn ffmpeg() -> Check {
    let version = version().map_err(|_| "missing. To get it, run: touchstone setup")?;
    // "ffmpeg version X Copyright..." is all we need the X from.
    let number = version.split_whitespace().nth(2).unwrap_or("unknown");
    let path = tool("ffmpeg");
    let ours = install::folder().is_some_and(|folder| path.starts_with(folder));
    Ok(match ours {
        true => format!("{number} (our own copy)"),
        false => format!("{number} (the system's copy)"),
    })
}

fn encoders() -> Check {
    let working: Vec<_> = Encoder::all()
        .into_iter()
        .filter(|encoder| encoder.test().is_ok())
        .map(|encoder| encoder.name())
        .collect();
    match working.is_empty() {
        true => Err("none work".into()),
        false => Ok(working.join(", ")),
    }
}

fn camera(config: &Config) -> Check {
    let device = find_video_device(&config.video.device).map_err(|error| error.to_string())?;
    let frame = VideoSource::open(&device.path).and_then(|mut source| source.next_frame());
    match frame {
        Ok(frame) => Ok(format!(
            "{}, {}x{} {}",
            device.name, frame.width, frame.height, frame.code
        )),
        Err(error) if error.kind() == io::ErrorKind::ResourceBusy => {
            Err(format!("{} is in use by another app", device.name))
        }
        Err(error) => Err(format!("{}: {error}", device.name)),
    }
}

fn sound(config: &Config) -> Check {
    let source = AudioSource::open(&config.audio.device).map_err(|error| error.to_string())?;
    match source.next_chunk(Duration::from_secs(3)) {
        Ok(Some(_)) => Ok(format!("{}, {} Hz", source.name, source.rate)),
        Ok(None) => Err(format!("{} sends nothing", source.name)),
        Err(error) => Err(format!("{}: {error}", source.name)),
    }
}

fn folder(folder: Option<PathBuf>) -> Check {
    let folder = folder.ok_or("could not find your home folder")?;
    let test = folder.join(".touchstone-test");
    fs::create_dir_all(&folder)
        .and_then(|()| fs::write(&test, ""))
        .and_then(|()| fs::remove_file(&test))
        .map_err(|error| format!("cannot write to {}: {error}", folder.display()))?;
    Ok(folder.display().to_string())
}
