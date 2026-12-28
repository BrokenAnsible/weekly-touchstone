use std::env;
use std::io;
use std::process::ExitCode;

use touchstone_capture::{DeviceScan, VideoMode, scan_video_devices};

const USAGE: &str = "\
Usage: touchstone <command>

Commands:
  devices   List video devices and the formats they support";

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    match args.as_slice() {
        ["devices"] => devices(),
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
