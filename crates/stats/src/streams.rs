//! Every time you went live, put together from the events about it.

use jiff::Timestamp;
use touchstone_library::LiveTags;
use touchstone_log::{Event, EventLog, Result};

/// A stream is written down every minute. Without a word for this long, it is over.
const SILENT_SECONDS: i64 = 150;

#[derive(Debug, Clone, PartialEq)]
pub enum Ending {
    /// You ended it.
    Chosen,
    /// It ended by itself, and why.
    Failed(String),
    /// The app was gone before the stream ended.
    CutOff,
    /// It is on right now.
    NotYet,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stream {
    /// The place in the log where it started.
    pub id: i64,
    pub at: Timestamp,
    pub service: String,
    pub tags: Vec<String>,
    /// Streams from before these were logged do not have them.
    pub source: Option<String>,
    pub height: Option<i64>,
    pub fps: Option<i64>,
    pub bitrate: Option<i64>,
    /// Whether the service ever took it.
    pub connected: bool,
    pub seconds: i64,
    pub bytes: i64,
    pub average_kbps: Option<i64>,
    /// How often the connection was lost.
    pub drops: usize,
    pub slow_seconds: i64,
    pub silent_seconds: i64,
    pub lost_pictures: i64,
    /// The average of each minute, and when it ended, in seconds from the start.
    pub minutes: Vec<(i64, i64)>,
    /// How many people were watching, if the service said so.
    pub viewers: Vec<(i64, i64)>,
    pub likes: Option<i64>,
    /// The first and the last count of followers.
    pub followers: Option<(i64, i64)>,
    pub ending: Ending,
}

impl Stream {
    /// To one digit behind the point, because with few viewers that matters.
    pub fn average_viewers(&self) -> Option<f64> {
        let sum: i64 = self.viewers.iter().map(|(_, count)| count).sum();
        let average = sum as f64 / self.viewers.len() as f64;
        (!self.viewers.is_empty()).then(|| (average * 10.0).round() / 10.0)
    }

    pub fn most_viewers(&self) -> Option<i64> {
        self.viewers.iter().map(|(_, count)| *count).max()
    }

    fn note_audience(&mut self, event: &Event) {
        let number = |key: &str| event.payload[key].as_i64();
        if let Some(watching) = number("watching") {
            self.viewers.push((self.seconds, watching));
        }
        self.likes = number("likes").or(self.likes);
        if let Some(now) = number("followers") {
            let first = self.followers.map_or(now, |(first, _)| first);
            self.followers = Some((first, now));
        }
    }
}

/// Every stream in the log, oldest first.
pub fn streams(log: &EventLog, now: Timestamp) -> Result<Vec<Stream>> {
    let mut found = Vec::new();
    let mut runs: Vec<String> = Vec::new();
    for event in log.of_type("live.started")? {
        // If something was being recorded, the recording has a copy.
        if event.stream.starts_with("studio:") && !runs.contains(&event.stream) {
            runs.push(event.stream);
        }
    }
    let live = LiveTags::read(log)?;
    for run in runs {
        read_run(&log.stream(&run)?, &live, now, &mut found);
    }
    found.sort_by_key(|stream| stream.id);
    Ok(found)
}

/// Reads what happened from opening the app to closing it.
fn read_run(events: &[Event], live: &LiveTags, now: Timestamp, found: &mut Vec<Stream>) {
    let mut tags: Vec<String> = Vec::new();
    let mut open: Option<(Stream, Progress)> = None;
    for event in events {
        let number = |key: &str| event.payload[key].as_i64();
        let Ok(at) = event.at.parse::<Timestamp>() else {
            continue;
        };
        match (event.kind.as_str(), &mut open) {
            ("tags.set", open) => {
                tags = read_tags(event);
                if let Some((stream, _)) = open {
                    for tag in &tags {
                        if !stream.tags.contains(tag) {
                            stream.tags.push(tag.clone());
                        }
                    }
                }
            }
            ("live.started", _) => {
                if let Some(cut) = open.take() {
                    found.push(close(cut, now));
                }
                open = Some((
                    start(event, at, &live.at(event.seq, tags.clone())),
                    Progress {
                        heard: at,
                        on: None,
                    },
                ));
            }
            ("live.connected", Some((stream, progress))) => {
                stream.connected = true;
                progress.on.get_or_insert(at);
                progress.heard = at;
            }
            ("live.lost", Some((stream, progress))) => {
                stream.drops += 1;
                progress.heard = at;
            }
            ("live.progress", Some((stream, progress))) => {
                stream.seconds = number("seconds").unwrap_or(stream.seconds);
                stream.bytes = number("bytes").unwrap_or(stream.bytes);
                if let Some(kbps) = number("kbps") {
                    stream.minutes.push((stream.seconds, kbps));
                }
                stream.note_audience(event);
                progress.heard = at;
            }
            ("live.ended", Some(_)) => {
                let Some((mut stream, progress)) = open.take() else {
                    continue;
                };
                stream.seconds = number("seconds").unwrap_or(stream.seconds);
                stream.bytes = number("bytes")
                    .or_else(|| number("megabytes").map(|megabytes| megabytes * 1_000_000))
                    .unwrap_or(stream.bytes);
                stream.slow_seconds = number("connection_slow_seconds").unwrap_or(0);
                stream.silent_seconds = number("device_silent_seconds").unwrap_or(0);
                stream.lost_pictures = number("lost").unwrap_or(0);
                stream.average_kbps =
                    number("average_kbps").or_else(|| average(stream.bytes, progress.on, at));
                stream.note_audience(event);
                stream.ending = match event.payload["why"].as_str() {
                    Some(why) => Ending::Failed(why.into()),
                    None => Ending::Chosen,
                };
                found.push(stream);
            }
            _ => {}
        }
    }
    found.extend(open.map(|open| close(open, now)));
}

struct Progress {
    /// The last time anything was said about it.
    heard: Timestamp,
    /// When it was first connected.
    on: Option<Timestamp>,
}

fn start(event: &Event, at: Timestamp, tags: &[String]) -> Stream {
    let text = |key: &str| event.payload[key].as_str().map(String::from);
    let number = |key: &str| event.payload[key].as_i64();
    Stream {
        id: event.seq,
        at,
        service: text("service").unwrap_or_default(),
        tags: tags.to_vec(),
        source: text("source"),
        height: number("height"),
        fps: number("fps"),
        bitrate: number("bitrate"),
        connected: false,
        seconds: 0,
        bytes: 0,
        average_kbps: None,
        drops: 0,
        slow_seconds: 0,
        silent_seconds: 0,
        lost_pictures: 0,
        minutes: Vec::new(),
        viewers: Vec::new(),
        likes: None,
        followers: None,
        ending: Ending::CutOff,
    }
}

/// For a stream without an end: it is still on, or the app was cut off.
fn close((mut stream, progress): (Stream, Progress), now: Timestamp) -> Stream {
    let is_on = now.as_second() - progress.heard.as_second() < SILENT_SECONDS;
    if is_on {
        stream.ending = Ending::NotYet;
    }
    stream.average_kbps = average(stream.bytes, progress.on, progress.heard);
    let heard = progress.heard.as_second() - stream.at.as_second();
    stream.seconds = stream.seconds.max(heard);
    stream
}

fn average(bytes: i64, from: Option<Timestamp>, to: Timestamp) -> Option<i64> {
    let seconds = to.as_second() - from?.as_second();
    (seconds > 0 && bytes > 0).then(|| bytes * 8 / 1000 / seconds)
}

pub(crate) fn read_tags(event: &Event) -> Vec<String> {
    let tags = event.payload["tags"].as_array().into_iter().flatten();
    tags.filter_map(|tag| tag.as_str().map(String::from))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn event(seq: i64, kind: &str, minute: i64, payload: Value) -> Event {
        Event {
            seq,
            stream: "studio:a".into(),
            version: seq,
            kind: kind.into(),
            schema_version: 1,
            at: Timestamp::from_second(minute * 60).unwrap().to_string(),
            payload,
        }
    }

    fn read(events: &[Event], now_minute: i64) -> Vec<Stream> {
        let mut found = Vec::new();
        let now = Timestamp::from_second(now_minute * 60).unwrap();
        read_run(events, &LiveTags::default(), now, &mut found);
        found
    }

    #[test]
    fn an_older_stream_still_has_an_average() {
        let events = [
            event(1, "tags.set", 0, json!({ "tags": ["Gem Hills"] })),
            event(2, "live.started", 1, json!({ "service": "Twitch" })),
            event(3, "live.connected", 1, json!({})),
            event(4, "tags.set", 2, json!({ "tags": ["Gem Hills", "Boss"] })),
            event(5, "live.lost", 3, json!({})),
            event(6, "live.connected", 3, json!({})),
            event(
                7,
                "live.ended",
                11,
                json!({ "seconds": 600, "megabytes": 300, "why": null }),
            ),
            event(8, "tags.set", 12, json!({ "tags": ["Other"] })),
        ];
        let [stream] = &read(&events, 99)[..] else {
            panic!("not one stream");
        };
        assert_eq!(stream.tags, ["Gem Hills", "Boss"]);
        assert_eq!((stream.seconds, stream.drops), (600, 1));
        assert_eq!(stream.average_kbps, Some(4000));
        assert_eq!(stream.ending, Ending::Chosen);
    }

    #[test]
    fn a_stream_without_an_end_is_on_or_was_cut_off() {
        let events = [
            event(1, "live.started", 0, json!({ "service": "Kick" })),
            event(2, "live.connected", 0, json!({})),
            event(
                3,
                "live.progress",
                1,
                json!({ "seconds": 60, "bytes": 30_000_000, "kbps": 4000 }),
            ),
            event(
                4,
                "live.progress",
                2,
                json!({ "seconds": 120, "bytes": 60_000_000, "kbps": 4000 }),
            ),
        ];
        let on = &read(&events, 3)[0];
        assert_eq!(on.ending, Ending::NotYet);
        let cut = &read(&events, 60)[0];
        assert_eq!(cut.ending, Ending::CutOff);
        assert_eq!((cut.seconds, cut.average_kbps), (120, Some(4000)));
        assert_eq!(cut.minutes, [(60, 4000), (120, 4000)]);
    }

    #[test]
    fn viewers_and_new_followers_are_counted() {
        let minute = |seq, watching: Option<i64>, followers| {
            let details = json!({
                "seconds": seq * 60, "bytes": 1, "kbps": 1,
                "watching": watching, "likes": 3, "followers": followers,
            });
            event(seq, "live.progress", seq, details)
        };
        let events = [
            event(1, "live.started", 1, json!({ "service": "Rumble" })),
            minute(2, None, Some(10)),
            minute(3, Some(1), Some(10)),
            minute(4, Some(4), None),
            event(
                5,
                "live.ended",
                5,
                json!({ "seconds": 290, "watching": 3, "followers": 12 }),
            ),
        ];
        let stream = &read(&events, 9)[0];
        assert_eq!(stream.viewers, [(180, 1), (240, 4), (290, 3)]);
        assert_eq!(stream.average_viewers(), Some(2.7));
        assert_eq!(stream.most_viewers(), Some(4));
        assert_eq!((stream.followers, stream.likes), (Some((10, 12)), Some(3)));
    }

    #[test]
    fn a_stream_made_while_recording_counts_once() {
        let log = EventLog::in_memory().unwrap();
        let details = json!({ "service": "Twitch" });
        log.append("studio:a", 0, "live.started", &details).unwrap();
        log.append("recording:b", 0, "live.started", &details)
            .unwrap();
        assert_eq!(streams(&log, Timestamp::now()).unwrap().len(), 1);
    }
}
