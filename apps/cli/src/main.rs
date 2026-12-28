use std::env;
use std::error::Error;
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use touchstone_capture::{DeviceScan, VideoMode, capture_frame, scan_video_devices};
use touchstone_library::default_log_path;
use touchstone_log::EventLog;
use touchstone_record::{default_screenshot_dir, save_screenshot};

const USAGE: &str = "\
Usage: touchstone <command>

Commands:
  devices               List video devices and the formats they support
  log                   Show the newest events, such as recordings and clips
  screenshot [DEVICE]   Save one frame as a PNG (uses the first device if none is given)";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    match args.as_slice() {
        ["devices"] => devices(),
        ["log"] => log(),
        ["screenshot"] => screenshot(None),
        ["screenshot", device] if !device.starts_with('-') => screenshot(Some(Path::new(device))),
        [] | ["help" | "-h" | "--help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("Unknown command: {}\n\n{USAGE}", args.join(" "));
            ExitCode::from(2)
        }
    }
}

fn devices() -> ExitCode {
    match scan_video_devices() {
        Ok(scan) => {
            print_scan(&scan);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Could not list devices: {error}");
            ExitCode::FAILURE
        }
    }
}

fn log() -> ExitCode {
    let Some(path) = default_log_path().filter(|path| path.exists()) else {
        println!("Nothing has been recorded yet.");
        return ExitCode::SUCCESS;
    };
    match EventLog::open(&path).and_then(|log| log.recent(40)) {
        Ok(events) => {
            for event in events {
                println!("{}  {:<19} {}", event.at, event.kind, event.stream);
                println!("    {}", event.payload);
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Could not read the log: {error}");
            ExitCode::FAILURE
        }
    }
}

fn screenshot(device: Option<&Path>) -> ExitCode {
    match take_screenshot(device) {
        Ok(path) => {
            println!("Saved {}", path.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("Could not take a screenshot: {error}");
            ExitCode::FAILURE
        }
    }
}

fn take_screenshot(device: Option<&Path>) -> Result<PathBuf, Box<dyn Error>> {
    let device = match device {
        Some(path) => path.to_path_buf(),
        None => {
            let first = scan_video_devices()?.devices.into_iter().next();
            first.ok_or("no video device found")?.path
        }
    };
    let dir = default_screenshot_dir().ok_or("could not find your Pictures folder")?;

    let frame = capture_frame(&device).map_err(|error| match error.kind() {
        io::ErrorKind::ResourceBusy => format!("{} is in use by another app", device.display()),
        _ => format!("{}: {error}", device.display()),
    })?;
    println!("Captured {}x{} {}", frame.width, frame.height, frame.code);
    Ok(save_screenshot(&frame.to_rgb()?, &dir)?)
}

fn print_scan(scan: &DeviceScan) {
    if scan.devices.is_empty() {
        println!("No video devices found.");
    }
    for device in &scan.devices {
        println!("{}", device.name);
        println!("  path:   {}", device.path.display());
        match &device.stable_path {
            Some(path) => println!("  stable: {}", path.display()),
            None => println!("  stable: none"),
        }
        for format in &device.formats {
            println!("  {} ({})", format.code, format.description);
            for mode in &format.modes {
                println!("    {}", describe_mode(mode));
            }
        }
        println!();
    }
    for problem in &scan.problems {
        eprintln!(
            "Could not read {}: {}",
            problem.path.display(),
            problem.error
        );
        if problem.error.kind() == io::ErrorKind::PermissionDenied {
            eprintln!("  Your user may need to be in the `video` group.");
        }
    }
}

fn describe_mode(mode: &VideoMode) -> String {
    let size = format!("{}x{}", mode.width, mode.height);
    match mode.max_fps {
        Some(fps) => format!("{size:<10} {fps:.0} fps"),
        None => format!("{size:<10} unknown fps"),
    }
}
