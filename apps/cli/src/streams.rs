//! Sets up the services to stream to.

use std::error::Error;
use std::fs;

use serde_json::{Value, json};
use touchstone_library::default_log_path;
use touchstone_live::{Address, KNOWN, Service, last_used, saved};
use touchstone_log::EventLog;
use touchstone_secrets::{Secret, SecretStore, System};

use crate::ask::Ask;

type Outcome = Result<(), Box<dyn Error>>;

fn open() -> Result<EventLog, Box<dyn Error>> {
    let path = default_log_path().ok_or("could not find your data folder")?;
    fs::create_dir_all(path.parent().ok_or("could not find your data folder")?)?;
    Ok(EventLog::open(&path)?)
}

fn note(log: &EventLog, kind: &str, details: &Value) -> Outcome {
    const STREAM: &str = "services";
    let last = log.stream(STREAM)?.last().map_or(0, |event| event.version);
    log.append(STREAM, last, kind, details)?;
    Ok(())
}

pub fn list() -> Outcome {
    let log = open()?;
    let services = saved(&log)?;
    if services.is_empty() {
        println!("No services yet. To add one, run: touchstone streams add");
        return Ok(());
    }
    let last = last_used(&log)?;
    for service in services {
        let used = if last.as_ref() == Some(&service.name) {
            "   (used last)"
        } else {
            ""
        };
        println!("{}   {}{used}", service.name, service.url);
    }
    println!("\nOnly one is streamed to at a time. You choose it in the studio.");
    Ok(())
}

pub fn add(ask: &mut impl Ask, key: impl Fn(&str) -> std::io::Result<String>) -> Outcome {
    let log = open()?;
    println!("Where do you want to stream to?");
    for (n, (name, _)) in KNOWN.iter().enumerate() {
        println!("  {}  {name}", n + 1);
    }
    println!("  or type another name, such as Kick or Rumble");
    let answer = ask.line("Service: ");
    let known = answer
        .parse::<usize>()
        .ok()
        .and_then(|n| KNOWN.get(n.wrapping_sub(1)));
    let known = known.or_else(|| {
        KNOWN
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(&answer))
    });
    let (name, url) = match known {
        Some((name, url)) => (name.to_string(), ask.text("Address", url)),
        None if answer.is_empty() => return Err("no service was chosen".into()),
        None => {
            println!("It shows an address and a key in its settings for streaming.");
            (answer, ask.line("Address: "))
        }
    };
    let url = Address::parse(&url)?.url();
    let typed = key("Stream key (it stays invisible): ")?;
    let typed = typed.trim();
    if typed.len() < 8 {
        return Err("that is too short for a stream key, so nothing was saved".into());
    }
    if url.contains(typed) {
        return Err("the key should not be part of the address, so nothing was saved".into());
    }
    let service = Service { name, url };
    System.save_for_sure(&service.secret_name(), &Secret::new(typed))?;
    let details = json!({ "name": service.name, "url": service.url });
    note(&log, "stream_service.added", &details)?;
    println!(
        "\nSaved {}. The key is in your system's password store.",
        service.name
    );
    println!("To stream, press Shift+L in the studio.");
    Ok(())
}

pub fn remove(name: &str) -> Outcome {
    let log = open()?;
    let services = saved(&log)?;
    let service = services
        .iter()
        .find(|service| service.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("there is no service called {name}"))?;
    System.remove(&service.secret_name())?;
    note(
        &log,
        "stream_service.removed",
        &json!({ "name": service.name }),
    )?;
    println!("Removed {} and its key.", service.name);
    Ok(())
}
