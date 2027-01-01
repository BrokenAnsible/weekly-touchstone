//! The services someone has set up. Their keys are not in here.

use std::io;

use touchstone_log::EventLog;

/// Where to send a stream for well known ones. The others say so next to the key.
pub const KNOWN: [(&str, &str); 4] = [
    ("YouTube", "rtmps://a.rtmps.youtube.com:443/live2"),
    (
        "Twitch",
        "rtmps://ingest.global-contribute.live-video.net:443/app",
    ),
    ("Rumble", "rtmp://rtmp.rumble.com/live"),
    ("Restream", "rtmp://live.restream.io/live"),
];

#[derive(Debug, Clone, PartialEq)]
pub struct Service {
    pub name: String,
    pub url: String,
}

impl Service {
    /// What its key is called in the password store.
    pub fn secret_name(&self) -> String {
        format!("stream key for {}", self.name)
    }
}

/// All of them, in the order they were added.
pub fn saved(log: &EventLog) -> touchstone_log::Result<Vec<Service>> {
    let mut changes = log.of_type("stream_service.added")?;
    changes.extend(log.of_type("stream_service.removed")?);
    changes.sort_by_key(|change| change.seq);
    let mut services: Vec<Service> = Vec::new();
    for change in changes {
        let text = |key: &str| change.payload[key].as_str().map(String::from);
        let Some(name) = text("name") else { continue };
        let place = services.iter().position(|service| service.name == name);
        match (text("url"), place) {
            (Some(url), Some(place)) => services[place].url = url,
            (Some(url), None) => services.push(Service { name, url }),
            (None, Some(place)) => drop(services.remove(place)),
            (None, None) => {}
        }
    }
    Ok(services)
}

/// The name of the one that was last streamed to.
pub fn last_used(log: &EventLog) -> touchstone_log::Result<Option<String>> {
    let last = log.of_type("live.started")?.pop();
    Ok(last.and_then(|event| event.payload["service"].as_str().map(String::from)))
}

/// `rtmps://host:port/app`, taken apart.
#[derive(Debug, Clone, PartialEq)]
pub struct Address {
    pub secure: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
}

impl Address {
    pub fn parse(url: &str) -> io::Result<Self> {
        let bad =
            |why: &str| io::Error::other(format!("{url} is not an address to stream to: {why}"));
        let (scheme, rest) = url
            .trim()
            .split_once("://")
            .ok_or_else(|| bad("it should start with rtmps:// or rtmp://"))?;
        let secure = match scheme.to_lowercase().as_str() {
            "rtmps" => true,
            "rtmp" => false,
            _ => return Err(bad("it should start with rtmps:// or rtmp://")),
        };
        let (host, app) = rest.split_once('/').unwrap_or((rest, ""));
        let (host, port) = match host.rsplit_once(':') {
            Some((host, port)) => (
                host,
                port.parse().map_err(|_| bad("the port is no number"))?,
            ),
            None => (host, if secure { 443 } else { 1935 }),
        };
        if host.is_empty() {
            return Err(bad("it names no server"));
        }
        // Kick shows its address without the last part, which is always the same.
        let app = match app.trim_matches('/') {
            "" if host.ends_with(".live-video.net") => "app",
            "" => return Err(bad("something like /live should follow the server")),
            app => app,
        };
        Ok(Self {
            secure,
            host: host.into(),
            port,
            app: app.into(),
        })
    }

    pub fn url(&self) -> String {
        let scheme = if self.secure { "rtmps" } else { "rtmp" };
        format!("{scheme}://{}:{}/{}", self.host, self.port, self.app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn addresses_are_understood() {
        for (_, url) in KNOWN {
            Address::parse(url).unwrap();
        }
        let youtube = Address::parse(" rtmps://a.rtmps.youtube.com/live2/ ").unwrap();
        assert_eq!(youtube.url(), "rtmps://a.rtmps.youtube.com:443/live2");
        let kick = Address::parse("rtmps://fa7.global-contribute.live-video.net").unwrap();
        assert_eq!(kick.app, "app");
        assert_eq!(Address::parse("rtmp://x.com/a/b").unwrap().port, 1935);
        for bad in [
            "",
            "youtube.com",
            "https://x.com/live",
            "rtmp://x.com",
            "rtmp:///a",
            "rtmp://x:y/a",
        ] {
            assert!(Address::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn services_are_remembered_without_keys() {
        let log = EventLog::in_memory().unwrap();
        let mut at = 0;
        let mut note =
            |kind: &str, payload| at = log.append("services", at, kind, &payload).unwrap();
        note(
            "stream_service.added",
            json!({ "name": "A", "url": "rtmp://a/live" }),
        );
        note(
            "stream_service.added",
            json!({ "name": "B", "url": "rtmp://b/live" }),
        );
        note(
            "stream_service.added",
            json!({ "name": "A", "url": "rtmp://new/live" }),
        );
        note("stream_service.removed", json!({ "name": "B" }));
        note("live.started", json!({ "service": "A" }));
        let expected = Service {
            name: "A".into(),
            url: "rtmp://new/live".into(),
        };
        assert_eq!(saved(&log).unwrap(), [expected]);
        assert_eq!(last_used(&log).unwrap().as_deref(), Some("A"));
    }
}
