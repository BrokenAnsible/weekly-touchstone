//! Everything about this setup in one block of text, to share when asking for help.

use std::env;
use std::fs;
use std::process::Command;

use touchstone_capture::{scan_video_devices, sound_inputs};
use touchstone_core::Config;

use crate::doctor;

pub fn print() {
    let text = tidy(&write());
    println!("{text}");
    eprintln!("This leaves out your user name and serial numbers, but read it before sharing.");
}

fn write() -> String {
    let mut out = String::from("# Weekly Touchstone report\n\n## System\n");
    let mut add = |line: String| {
        out += &line;
        out.push('\n');
    };
    add(format!("App:     {}", env!("CARGO_PKG_VERSION")));
    add(format!("System:  {}", system_name()));
    let session = |key: &str| env::var(key).unwrap_or_else(|_| "unknown".into());
    add(format!(
        "Desktop: {} on {}",
        session("XDG_CURRENT_DESKTOP"),
        session("XDG_SESSION_TYPE")
    ));
    for line in graphics() {
        add(format!("Graphics:{line}"));
    }

    add("\n## Checks".into());
    let (config, config_check) = doctor::load_config();
    for (name, check) in doctor::checks(&config, config_check) {
        add(doctor::line(&name, &check));
    }

    add("\n## Video devices".into());
    match scan_video_devices() {
        Ok(scan) => {
            for device in scan.devices {
                add(format!("{} ({})", device.name, device.path.display()));
                add(format!("  own sound: {}", device.own_sound().is_some()));
                for format in device.formats {
                    let modes: Vec<String> = format
                        .modes
                        .iter()
                        .map(|m| {
                            let fps = m.max_fps.map_or("?".into(), |fps| format!("{fps:.0}"));
                            format!("{}x{}@{fps}", m.width, m.height)
                        })
                        .collect();
                    add(format!("  {}: {}", format.code, modes.join(" ")));
                }
            }
            for problem in scan.problems {
                add(format!("{}: {}", problem.path.display(), problem.error));
            }
        }
        Err(error) => add(format!("could not list them: {error}")),
    }

    add("\n## Sound inputs".into());
    match sound_inputs() {
        Ok(inputs) => inputs.into_iter().for_each(&mut add),
        Err(error) => add(format!("could not list them: {error}")),
    }

    #[cfg(target_os = "linux")]
    {
        add("\n## USB devices".into());
        for device in touchstone_capture::usb_devices() {
            add(device.name);
        }
    }

    add("\n## Config file".into());
    let file = Config::path().and_then(|path| fs::read_to_string(path).ok());
    let file = file.unwrap_or_else(|| "none".into());
    let settings = file.lines().filter(|line| {
        let line = line.trim();
        !line.is_empty() && !line.starts_with('#')
    });
    settings.map(String::from).for_each(&mut add);
    out
}

fn system_name() -> String {
    let release = fs::read_to_string("/etc/os-release").unwrap_or_default();
    let name = release
        .lines()
        .find_map(|line| line.strip_prefix("PRETTY_NAME="))
        .map_or(env::consts::OS, |name| name.trim_matches('"'));
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    format!("{name} {}", kernel.trim())
}

fn graphics() -> Vec<String> {
    let Ok(output) = Command::new("lspci").output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    text.lines()
        .filter(|line| {
            ["VGA", "3D", "Display"]
                .iter()
                .any(|kind| line.contains(kind))
        })
        .filter_map(|line| line.split_once(": "))
        .map(|(_, name)| format!(" {name}"))
        .collect()
}

fn tidy(text: &str) -> String {
    let home = dirs::home_dir().map(|home| home.to_string_lossy().into_owned());
    hide(text, home.as_deref())
}

/// Replaces the home folder with `~`, and shortens names that can hold serial numbers.
fn hide(text: &str, home: Option<&str>) -> String {
    let text = match home {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text.into(),
    };
    let mut out = String::new();
    let mut rest = text.as_str();
    while let Some(at) = rest.find("/dev/v4l/by-id/") {
        let end = at + "/dev/v4l/by-id/".len();
        out += &rest[..end];
        out += "...";
        let after = &rest[end..];
        rest = &after[after.find(['"', ' ', '\n', ')']).unwrap_or(after.len())..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_details_are_hidden() {
        let text =
            "folder = \"/home/sam/Clips\"\nvideo = \"/dev/v4l/by-id/usb-X_SER123-index0\"\nend";
        assert_eq!(
            hide(text, Some("/home/sam")),
            "folder = \"~/Clips\"\nvideo = \"/dev/v4l/by-id/...\"\nend"
        );
    }
}
