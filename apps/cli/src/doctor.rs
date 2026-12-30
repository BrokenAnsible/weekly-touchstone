//! Checks everything the app depends on, by really using it.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use touchstone_capture::{Source, sources};
use touchstone_core::Config;
use touchstone_media::{Encoder, install, tool, version};

/// What is fine, or what is wrong and how to fix it.
pub type Check = Result<String, String>;

pub fn run() -> ExitCode {
    let (config, config_check) = load_config();
    let mut problems = 0;
    for (name, check) in checks(&config, config_check) {
        problems += usize::from(check.is_err());
        print(&name, &check);
    }
    println!();
    match problems {
        0 => println!("Everything works."),
        1 => println!("1 problem found."),
        n => println!("{n} problems found."),
    }
    ExitCode::from(u8::from(problems > 0))
}

pub fn print(name: &str, check: &Check) {
    println!("{}", line(name, check));
}

pub fn line(name: &str, check: &Check) -> String {
    match check {
        Ok(note) => format!("  ok   {name:<12} {note}"),
        Err(problem) => format!("  BAD  {name:<12} {problem}"),
    }
}

/// The settings, or the defaults if the file has a mistake, and how reading it went.
pub fn load_config() -> (Config, Check) {
    match Config::load() {
        Ok(config) => {
            let file = Config::path().filter(|path| path.exists());
            let note = file.map_or("using defaults".into(), |path| path.display().to_string());
            (config, Ok(note))
        }
        Err(error) => (Config::default(), Err(error.to_string())),
    }
}

pub fn checks(config: &Config, config_check: Check) -> Vec<(String, Check)> {
    let mut checks = vec![
        ("Config".into(), config_check),
        ("FFmpeg".into(), ffmpeg()),
        ("Encoders".into(), encoders()),
        ("Recordings".into(), folder(config.folders.recordings())),
        ("Screenshots".into(), folder(config.folders.screenshots())),
    ];
    match sources(config) {
        Ok(found) if found.is_empty() => checks.push((
            "Sources".into(),
            Err("no video device found. For help, run: touchstone setup".into()),
        )),
        Ok(found) => {
            for source in found {
                let title = format!("{} {}", source.number, source.name);
                checks.push((title, picture(&source)));
                checks.push(("  sound".into(), sound(&source)));
            }
        }
        Err(error) => checks.push(("Sources".into(), Err(error.to_string()))),
    }
    checks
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

pub fn picture(source: &Source) -> Check {
    let device = source.video_device().map_err(|error| error.to_string())?;
    let name = device.short_name();
    let frame = source
        .open_video()
        .and_then(|mut source| source.next_frame());
    match frame {
        Ok(frame) => Ok(format!(
            "{name}, {}x{} {}",
            frame.width, frame.height, frame.code
        )),
        Err(error) if error.kind() == io::ErrorKind::ResourceBusy => {
            Err(format!("{name} is in use by another app"))
        }
        Err(error) if error.kind() == io::ErrorKind::TimedOut => Err(format!(
            "{name} sends no picture. Is something plugged into it and switched on?"
        )),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

pub fn sound(source: &Source) -> Check {
    #[cfg(target_os = "linux")]
    if let Some(off) = source.off_switches().first() {
        return Err(format!(
            "\"{name}\" is off inside the device, so it stays silent. To turn it on, run:\n\
             {space}amixer -c {card} cset name='{name}' on\n\
             {space}sudo alsactl store",
            name = off.name,
            card = off.card,
            space = " ".repeat(20),
        ));
    }
    let input = source.open_sound().map_err(|error| error.to_string())?;
    match input.next_chunk(Duration::from_secs(3)) {
        Ok(Some(_)) => Ok(format!("{}, {} Hz", input.name, input.rate)),
        Ok(None) => Err(format!("{} sends nothing", input.name)),
        Err(error) => Err(format!("{}: {error}", input.name)),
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
