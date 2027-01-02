mod ask;
mod doctor;
mod find;
mod report;
mod streams;

use std::env;
use std::error::Error;
use std::io;
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};

use ask::Terminal;
use jiff::Timestamp;
use touchstone_capture::{
    DeviceScan, VideoMode, VideoSource, capture_frame, find_video_device, scan_video_devices,
    sound_inputs, sources,
};
use touchstone_core::{Config, Zine, save_sources};
use touchstone_library::{Session, default_log_path, parse_tags};
use touchstone_log::EventLog;
use touchstone_media::install;
use touchstone_record::save_screenshot;
use touchstone_zine::{art_folder, site_folder};

const USAGE: &str = "\
Usage: touchstone <command>

Getting ready:
  setup                 Download FFmpeg, find your devices and check that it all works
  doctor                Check that everything needed is there and working
  devices               List video devices and sound inputs
  report                Print details about this computer to share when asking for help
  config                Show where the config file is and whether it is valid
  config init           Write a config file with every setting explained

Streaming:
  streams               List the services you can stream to
  streams add           Add one, or change its key. Keys go to your system's password store
  streams viewers       Also see how many people are watching, on Rumble
  streams remove NAME   Forget one and its key

Using it:
  screenshot [DEVICE]   Save one frame as a PNG. DEVICE is a source's number,
                        part of a name, or a path
  clips [TAGS]          List clips, or only those with all of these tags, such as
                        \"Elden Ring, Boss Run\"
  stats                 Open a page with your statistics, which only this computer can see
  zine                  Open your magazine. What you ship appears in it by itself
  zine build            Write the finished website into a folder
  zine finish           Close this issue. What you ship from now on goes into the next
  zine reopen           Open the last finished issue again
  log                   Show the newest events, such as recordings and clips";

type Outcome = Result<ExitCode, Box<dyn Error>>;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();

    let outcome = match args.as_slice() {
        ["setup"] => setup(),
        ["doctor"] => Ok(doctor::run()),
        ["report"] => {
            report::print();
            Ok(ExitCode::SUCCESS)
        }
        ["devices"] => devices(),
        ["config"] => config(),
        ["config", "init"] => config_init(),
        ["clips"] => clips(""),
        ["clips", tags @ ..] => clips(&tags.join(" ")),
        ["stats"] => stats(),
        ["zine"] => zine(),
        ["zine", "build"] => zine_build(),
        ["zine", "finish"] => zine_finish(),
        ["zine", "reopen"] => zine_reopen(),
        ["log"] => log(),
        ["streams"] => streams::list().map(|()| ExitCode::SUCCESS),
        ["streams", "add"] => {
            let key = |question: &str| rpassword::prompt_password(question);
            streams::add(&mut Terminal::new(), key).map(|()| ExitCode::SUCCESS)
        }
        ["streams", "viewers"] => {
            let key = |question: &str| rpassword::prompt_password(question);
            streams::viewers(key).map(|()| ExitCode::SUCCESS)
        }
        ["streams", "remove", name @ ..] if !name.is_empty() => {
            streams::remove(&name.join(" ")).map(|()| ExitCode::SUCCESS)
        }
        ["screenshot"] => screenshot(None),
        ["screenshot", device] if !device.starts_with('-') => screenshot(Some(device)),
        [] | ["help" | "-h" | "--help"] => {
            println!("{USAGE}");
            Ok(ExitCode::SUCCESS)
        }
        _ => {
            eprintln!("Unknown command: {}\n\n{USAGE}", args.join(" "));
            Ok(ExitCode::from(2))
        }
    };
    outcome.unwrap_or_else(|error| {
        eprintln!("Error: {error}");
        ExitCode::FAILURE
    })
}

fn setup() -> Outcome {
    let folder = install::folder().ok_or("could not find your data folder")?;
    if install::is_current(&folder) {
        println!("FFmpeg {} is already set up.", install::VERSION);
    } else {
        println!("Downloading FFmpeg {}...", install::VERSION);
        install::install(&folder)?;
        println!("Saved to {}", folder.display());
    }

    println!();

    let path = Config::path().ok_or("could not find your config folder")?;
    let config = Config::load()?;
    let sources = find::run(&config, &mut Terminal::new())?;
    save_sources(&path, &sources)?;
    println!("\nWrote {}", path.display());
    // With one source there is nothing to switch to.
    if sources.len() > 1 {
        let keys: Vec<String> = sources
            .values()
            .zip(3..=9)
            .map(|(source, key)| format!("Ctrl+{key} for {}", source.name))
            .collect();
        println!("In the app, press {}.", keys.join(", "));
    }
    println!();
    Ok(doctor::run())
}

fn config() -> Outcome {
    let path = Config::path().ok_or("could not find your config folder")?;
    if !path.exists() {
        println!("There is no config file, so everything uses its default.");
        println!("To write one, run: touchstone config init");
        return Ok(ExitCode::SUCCESS);
    }
    Config::load()?;
    println!("{} is valid.", path.display());
    Ok(ExitCode::SUCCESS)
}

fn config_init() -> Outcome {
    let path = Config::path().ok_or("could not find your config folder")?;
    Config::create(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    println!("Wrote {}", path.display());
    Ok(ExitCode::SUCCESS)
}

fn devices() -> Outcome {
    print_scan(&scan_video_devices()?);
    println!("Sound inputs");
    let inputs = sound_inputs()?;
    if inputs.is_empty() {
        println!("  none found");
    }
    for name in inputs {
        println!("  {name}");
    }
    Ok(ExitCode::SUCCESS)
}

fn clips(wanted: &str) -> Outcome {
    let wanted = parse_tags(&wanted.to_lowercase());
    let sessions = match default_log_path().filter(|path| path.exists()) {
        Some(path) => Session::all(&EventLog::open(&path)?)?,
        None => Vec::new(),
    };
    let mut count = 0;
    for session in sessions.iter().filter(|session| session.finished) {
        for clip in session.clips.iter().filter(|clip| !clip.tossed) {
            let tags: Vec<String> = clip.tags.iter().map(|tag| tag.to_lowercase()).collect();
            if !wanted.iter().all(|tag| tags.contains(tag)) {
                continue;
            }
            count += 1;
            let seconds = (clip.span.end_ms - clip.span.start_ms) as f64 / 1000.0;
            println!("{}", session.clip_file(clip.number).display());
            println!("    {seconds:.1} s   {}", clip.tags.join(", "));
        }
    }
    match count {
        0 => println!("No clips found."),
        1 => println!("\n1 clip"),
        n => println!("\n{n} clips"),
    }
    Ok(ExitCode::SUCCESS)
}

fn log() -> Outcome {
    let Some(path) = default_log_path().filter(|path| path.exists()) else {
        println!("Nothing has been recorded yet.");
        return Ok(ExitCode::SUCCESS);
    };
    for event in EventLog::open(&path)?.recent(40)? {
        println!("{}  {:<19} {}", event.at, event.kind, event.stream);
        println!("    {}", event.payload);
    }
    Ok(ExitCode::SUCCESS)
}

fn stats() -> Outcome {
    let log = default_log_path().ok_or("could not find your data folder")?;
    touchstone_stats::serve(log, |address| open_page("Your statistics are", address))?;
    Ok(ExitCode::SUCCESS)
}

fn zine() -> Outcome {
    let (zine, folder, log) = zine_places()?;
    println!("Your art goes in {}", art_folder(&folder).display());
    touchstone_zine::serve(zine, folder, log, |address| {
        open_page("Your magazine is", address);
    })?;
    Ok(ExitCode::SUCCESS)
}

fn zine_build() -> Outcome {
    let (zine, folder, log) = zine_places()?;
    let built = touchstone_zine::build(&zine, &folder, &log)?;
    println!(
        "The finished website is in {}",
        site_folder(&folder).display()
    );
    if !built.without_video.is_empty() {
        println!("Readers only see a picture of these clips, because they have no video link:");
        for title in &built.without_video {
            println!("  {title}");
        }
        println!("Put the clip on YouTube or Rumble, and press L on it in the gallery.");
    }
    Ok(ExitCode::SUCCESS)
}

/// The settings, the folder of the magazine, and the log it is made from.
fn zine_places() -> Result<(Zine, PathBuf, PathBuf), Box<dyn Error>> {
    let log = default_log_path().ok_or("could not find your data folder")?;
    let config = Config::load()?;
    let folder = config.folders.zine();
    let folder = folder.ok_or("could not find your Documents folder")?;
    Ok((config.zine, folder, log))
}

fn zine_finish() -> Outcome {
    let number = touchstone_zine::finish(&open_log()?, Timestamp::now())?;
    println!("No. {number} is finished. What you ship from now on goes into the next one.");
    println!("To open it again, run: touchstone zine reopen");
    Ok(ExitCode::SUCCESS)
}

fn zine_reopen() -> Outcome {
    let number = touchstone_zine::reopen(&open_log()?)?;
    println!("No. {number} is open again. What you shipped since then is now part of it.");
    Ok(ExitCode::SUCCESS)
}

fn open_log() -> Result<EventLog, Box<dyn Error>> {
    let path = default_log_path().ok_or("could not find your data folder")?;
    Ok(EventLog::open(&path)?)
}

/// Says where a page is, and opens it in the browser.
fn open_page(what: &str, address: &str) {
    println!("{what} at {address}");
    println!("Only this computer can open it. Press Ctrl+C here when you are done.");
    let opener = match cfg!(windows) {
        true => "explorer",
        false => "xdg-open",
    };
    // Without one, the address is there to click.
    let _ = Command::new(opener)
        .arg(address)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

fn screenshot(device: Option<&str>) -> Outcome {
    let config = Config::load()?;
    let path = take_screenshot(device, &config)?;
    println!("Saved {}", path.display());
    Ok(ExitCode::SUCCESS)
}

fn take_screenshot(wanted: Option<&str>, config: &Config) -> Result<PathBuf, Box<dyn Error>> {
    let all = sources(config)?;
    let number = wanted.and_then(|wanted| wanted.parse::<u8>().ok());
    let source = match (wanted, number) {
        (None, _) => all.first(),
        (_, Some(number)) => all.iter().find(|source| source.number == number),
        _ => None,
    };
    let (name, opened) = match (source, wanted) {
        (Some(source), _) => (source.name.clone(), source.open_video()),
        (None, Some(wanted)) if number.is_none() => {
            let device = find_video_device(wanted)?;
            (device.short_name(), VideoSource::open(&device.path))
        }
        (None, _) => return Err("there is no such source. See: touchstone devices".into()),
    };
    let dir = config
        .folders
        .screenshots()
        .ok_or("could not find your Pictures folder")?;
    let frame = opened
        .and_then(capture_frame)
        .map_err(|error| match error.kind() {
            io::ErrorKind::ResourceBusy => format!("{name} is in use by another app"),
            _ => format!("{name}: {error}"),
        })?;
    println!("Captured {}x{} {}", frame.width, frame.height, frame.code);
    Ok(save_screenshot(&frame.to_rgb()?, &dir)?)
}

fn print_scan(scan: &DeviceScan) {
    if scan.devices.is_empty() {
        println!("No video devices found.\n");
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
