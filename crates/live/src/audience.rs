//! How many people are watching. Only Rumble says so without an account for developers. It
//! gives each channel a private address, and whoever has that can also read the stream key.

use std::io::{self, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::Value;
use touchstone_secrets::Secret;

use crate::service::{Address, Service};

/// Rumble does not say how often is fine, so not too often.
const EVERY: Duration = Duration::from_secs(30);
/// After this many failures in a row, the last numbers say nothing any more.
const ENOUGH: u32 = 3;
const PROTOCOL: &str = "https";

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Audience {
    /// Only during a stream.
    pub watching: Option<u64>,
    pub likes: Option<u64>,
    pub followers: Option<u64>,
}

/// What is known while streaming.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub enum Viewers {
    /// Nothing was asked for, or there is no answer yet.
    #[default]
    Waiting,
    Known(Audience),
    /// It was asked for, but does not work.
    Unknown,
}

impl Viewers {
    pub fn audience(self) -> Audience {
        match self {
            Self::Known(audience) => audience,
            Self::Waiting | Self::Unknown => Audience::default(),
        }
    }
}

impl Service {
    /// Whether it can say how many people are watching.
    pub fn has_audience(&self) -> bool {
        Address::parse(&self.url).is_ok_and(|address| {
            let host = address.host.to_ascii_lowercase();
            host == "rumble.com" || host.ends_with(".rumble.com")
        })
    }

    /// What its private address is called in the password store.
    pub fn audience_secret_name(&self) -> String {
        format!("viewers address for {}", self.name)
    }
}

/// The private address. Printing it shows nothing.
#[derive(Debug, Clone)]
pub struct AudienceAddress(Secret);

impl AudienceAddress {
    /// Takes the whole address, or only the key at the end of it.
    pub fn parse(text: &str) -> io::Result<Self> {
        let text = text.trim();
        let bad = |what: &str| Err(io::Error::other(what));
        let is_plain = |c: char| c.is_ascii_alphanumeric() || "-_.~%:/?&=".contains(c);
        if text.len() < 8 || text.len() > 1000 || !text.chars().all(is_plain) {
            return bad("that does not look like an address or key from Rumble");
        }
        if !text.contains('/') {
            let key = text.trim_start_matches('?').trim_start_matches("key=");
            let address = format!("https://rumble.com/-livestream-api/get-data?key={key}");
            return Ok(Self(Secret::new(address)));
        }
        // Never ask anyone else, whatever was pasted.
        let is_rumble = ["https://rumble.com/", "https://www.rumble.com/"];
        if !is_rumble.iter().any(|start| text.starts_with(start)) {
            return bad("it should start with https://rumble.com/");
        }
        if !text.contains("livestream-api") || !text.contains('=') {
            return bad("that is another page of Rumble. Copy the Live Stream API URL itself");
        }
        Ok(Self(Secret::new(text)))
    }

    pub fn secret(&self) -> &Secret {
        &self.0
    }

    pub fn ask(&self) -> io::Result<Audience> {
        read(&fetch(self.0.reveal())?)
    }
}

/// Uses `curl`, like `setup` does. The address goes in where other programs cannot see it, and
/// it is not in any error.
fn fetch(address: &str) -> io::Result<Vec<u8>> {
    let mut curl = Command::new("curl")
        .args(["--disable", "--silent", "--max-time", "15"])
        .args(["--max-filesize", "4000000", "--proto", PROTOCOL])
        .args(["--user-agent", "weekly-touchstone", "--write-out"])
        .args(["\n%{http_code}", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| io::Error::new(error.kind(), "curl is missing"))?;
    if let Some(mut input) = curl.stdin.take() {
        writeln!(input, "url = \"{address}\"")?;
    }
    let output = curl.wait_with_output()?;
    let mut body = output.stdout;
    let end = body.iter().rposition(|byte| *byte == b'\n');
    let code = end.map(|end| body.split_off(end)).unwrap_or_default();
    match (output.status.success(), code.get(1..)) {
        (true, Some(b"200")) => Ok(body),
        (true, Some(code)) => {
            let code = String::from_utf8_lossy(code);
            Err(io::Error::other(format!(
                "Rumble did not accept it (answer {code})"
            )))
        }
        _ => Err(io::Error::other("Rumble could not be reached")),
    }
}

fn read(body: &[u8]) -> io::Result<Audience> {
    let answer: Value = serde_json::from_slice(body)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| io::Error::other("Rumble answered with something else"))?;
    let followers = answer["followers"]["num_followers"].as_u64();
    let streams = answer["livestreams"].as_array();
    if followers.is_none() && streams.is_none() {
        return Err(io::Error::other("Rumble answered with something else"));
    }
    let on = streams
        .into_iter()
        .flatten()
        .filter(|stream| stream["is_live"].as_bool() == Some(true));
    let newest = on.max_by_key(|stream| stream["created_on"].as_str());
    let number = |key: &str| newest.and_then(|stream| stream[key].as_u64());
    Ok(Audience {
        watching: number("watching_now"),
        likes: number("likes"),
        followers,
    })
}

/// Keeps asking until it is dropped.
pub struct Watcher {
    seen: Arc<Mutex<Viewers>>,
    /// Nothing is ever sent. It only tells the other side that nobody is interested.
    _stop: Sender<()>,
}

impl Watcher {
    pub fn start(address: AudienceAddress) -> Self {
        let seen: Arc<Mutex<Viewers>> = Arc::default();
        let (stop, stopped) = mpsc::channel();
        let theirs = seen.clone();
        thread::spawn(move || {
            let mut failed = 0;
            loop {
                match address.ask() {
                    Ok(audience) => {
                        failed = 0;
                        *theirs.lock().unwrap() = Viewers::Known(audience);
                    }
                    Err(_) => {
                        failed += 1;
                        if failed >= ENOUGH {
                            *theirs.lock().unwrap() = Viewers::Unknown;
                        }
                    }
                }
                if stopped.recv_timeout(EVERY) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
            }
        });
        Self { seen, _stop: stop }
    }

    pub fn viewers(&self) -> Viewers {
        *self.seen.lock().unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_live_stream_is_the_one_that_counts() {
        let answer = json!({
            "followers": { "num_followers": 165, "num_followers_total": 200 },
            "livestreams": [
                { "is_live": false, "created_on": "2026-03-01T00:00:00+00:00", "watching_now": 9 },
                { "is_live": true, "created_on": "2026-01-01T00:00:00+00:00", "watching_now": 8 },
                {
                    "is_live": true, "created_on": "2026-02-01T00:00:00+00:00",
                    "watching_now": 4, "likes": 2, "stream_key": "secret"
                },
            ],
        });
        let found = read(answer.to_string().as_bytes()).unwrap();
        let expected = Audience {
            watching: Some(4),
            likes: Some(2),
            followers: Some(165),
        };
        assert_eq!(found, expected);
        let quiet = json!({ "followers": { "num_followers": 0 }, "livestreams": [] });
        let quiet = read(quiet.to_string().as_bytes()).unwrap();
        assert_eq!((quiet.watching, quiet.followers), (None, Some(0)));
        assert!(read(b"<html>").is_err());
        assert!(read(b"{\"error\":\"no\"}").is_err());
    }

    #[test]
    fn only_rumble_is_ever_asked() {
        let long = "https://rumble.com/-livestream-api/get-data?key=abc-123_DEF";
        assert_eq!(AudienceAddress::parse(long).unwrap().0.reveal(), long);
        let short = AudienceAddress::parse(" abc-123_DEF ").unwrap();
        assert_eq!(short.0.reveal(), long);
        assert!(!format!("{short:?}").contains("abc"));
        for wrong in [
            "",
            "https://rumble.com.evil.example/-livestream-api/get-data?key=abc",
            "http://rumble.com/-livestream-api/get-data?key=abcdef",
            "https://rumble.com/account/livestream-api",
            "https://rumble.com/-livestream-api/get-data?key=a\"\nurl = b",
        ] {
            assert!(AudienceAddress::parse(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_service_is_known_by_its_address() {
        let service = |url: &str| Service {
            name: "Mine".into(),
            url: url.into(),
        };
        assert!(service("rtmp://rtmp.rumble.com/live").has_audience());
        assert!(!service("rtmp://notrumble.com/live").has_audience());
        assert!(!service("rtmp://live.restream.io/live").has_audience());
    }
}
