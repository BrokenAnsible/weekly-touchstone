//! Everything in the log, and adding it up.

use std::collections::HashMap;

use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan, ZonedDateTime};
use touchstone_library::{Kind, Session, screenshots};
use touchstone_log::{EventLog, Result};

use crate::streams::{Stream, streams};

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Period {
    Week,
    Month,
    Year,
    #[default]
    All,
}

impl Period {
    pub const EVERY: [Self; 4] = [Self::Week, Self::Month, Self::Year, Self::All];

    pub fn key(self) -> &'static str {
        match self {
            Self::Week => "week",
            Self::Month => "month",
            Self::Year => "year",
            Self::All => "all",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Week => "Last 7 days",
            Self::Month => "Last 30 days",
            Self::Year => "This year",
            Self::All => "All time",
        }
    }

    pub fn from_key(key: &str) -> Self {
        let found = Self::EVERY.into_iter().find(|period| period.key() == key);
        found.unwrap_or_default()
    }

    /// Its first day.
    pub fn from(self, today: Date) -> Option<Date> {
        match self {
            Self::Week => today.checked_sub(6.days()).ok(),
            Self::Month => today.checked_sub(29.days()).ok(),
            Self::Year => Some(today.first_of_year()),
            Self::All => None,
        }
    }
}

/// What to count.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filter {
    pub period: Period,
    pub tag: Option<String>,
}

struct Recording {
    day: Date,
    session: Session,
}

/// Something small that happened, such as a song that was played.
struct Moment {
    day: Date,
    name: String,
}

struct Shot {
    day: Date,
    tags: Vec<String>,
}

pub struct History {
    pub today: Date,
    zone: TimeZone,
    recordings: Vec<Recording>,
    streams: Vec<Stream>,
    shots: Vec<Shot>,
    songs: Vec<Moment>,
    moods: Vec<Moment>,
    commercials: Vec<Moment>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TagTotal {
    pub name: String,
    pub recorded: i64,
    pub streamed: i64,
    pub clips: usize,
    pub screenshots: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ServiceTotal {
    pub name: String,
    pub streams: usize,
    pub seconds: i64,
    pub bytes: i64,
    pub average_kbps: Option<i64>,
}

/// Seconds recorded and streamed in one day, week or month.
#[derive(Debug, Clone, PartialEq)]
pub struct Bucket {
    pub name: String,
    pub recorded: i64,
    pub streamed: i64,
}

#[derive(Default)]
pub struct Totals {
    pub recordings: usize,
    /// In seconds.
    pub recorded: i64,
    pub streamed: i64,
    pub clips: usize,
    pub tossed: usize,
    pub screenshots: usize,
    /// Those that were on, newest first.
    pub streams: Vec<Stream>,
    /// How often a service never took the stream.
    pub not_connected: usize,
    pub services: Vec<ServiceTotal>,
    /// For the whole period, whatever tag is chosen.
    pub tags: Vec<TagTotal>,
    pub buckets: Vec<Bucket>,
    pub song: Option<(String, usize)>,
    pub mood: Option<(String, usize)>,
    pub commercials: usize,
}

impl History {
    pub fn read(log: &EventLog, now: Timestamp, zone: TimeZone) -> Result<Self> {
        let day = |at: &str| {
            let at: Timestamp = at.parse().ok()?;
            Some(at.to_zoned_datetime(zone.clone()).date())
        };
        let mut recordings = Vec::new();
        for started in log.of_type("recording.started")? {
            let id = started.payload["id"].as_str().unwrap_or_default();
            if let Some(day) = day(&started.at)
                && let Some(session) = Session::load(log, id)?
                && session.finished
            {
                recordings.push(Recording { day, session });
            }
        }
        // The picture of an article was not taken by you.
        let shots = screenshots(log)?
            .into_iter()
            .filter(|shot| shot.clip.is_none());
        let shots = shots.filter_map(|shot| {
            let day = day(&shot.at)?;
            Some(Shot {
                day,
                tags: shot.tags,
            })
        });
        let shots = shots.collect();
        // Recordings have copies of these, which would count twice.
        let moments = |kind: &str, key: &str| -> Result<Vec<Moment>> {
            let events = log.of_type(kind)?;
            let once = events.iter().filter(|event| {
                let resumed = event.payload["song_at_ms"].as_i64().unwrap_or(0) > 0;
                event.stream.starts_with("studio:") && !resumed
            });
            let named = once.filter_map(|event| {
                let (day, name) = (day(&event.at)?, event.payload[key].as_str()?.into());
                Some(Moment { day, name })
            });
            Ok(named.collect())
        };
        Ok(Self {
            today: now.to_zoned_datetime(zone.clone()).date(),
            recordings,
            streams: streams(log, now)?,
            shots,
            songs: moments("music.started", "song")?,
            moods: moments("mood.chosen", "mood")?,
            commercials: moments("commercial.played", "video")?,
            zone,
        })
    }

    pub fn stream(&self, id: i64) -> Option<&Stream> {
        self.streams.iter().find(|stream| stream.id == id)
    }

    /// When a stream started, where you are.
    pub fn local(&self, at: Timestamp) -> ZonedDateTime {
        at.to_zoned_datetime(self.zone.clone())
    }

    pub fn totals(&self, filter: &Filter) -> Totals {
        let from = filter.period.from(self.today);
        let recent = |day: Date| from.is_none_or(|from| day >= from);
        let wanted = |tags: &[String]| {
            let tag = filter.tag.as_ref();
            tag.is_none_or(|wanted| tags.iter().any(|tag| is_same(tag, wanted)))
        };
        let mut totals = Totals::default();
        let mut tags = Tags::default();
        let mut days: Vec<(Date, i64, i64)> = Vec::new();

        for Recording { day, session } in self.recordings.iter().filter(|r| recent(r.day)) {
            // A clip taken on its own is counted as a clip.
            let is_recording = session.kind == Kind::Recording;
            let seconds = session.duration_ms / 1000;
            if is_recording {
                for tag in &session.tags {
                    tags.of(tag).recorded += seconds;
                }
                if wanted(&session.tags) {
                    totals.recordings += 1;
                    totals.recorded += seconds;
                    days.push((*day, seconds, 0));
                }
            }
            for clip in &session.clips {
                let is_wanted = wanted(&clip.tags);
                if clip.tossed {
                    totals.tossed += usize::from(is_wanted);
                    continue;
                }
                totals.clips += usize::from(is_wanted);
                for tag in &clip.tags {
                    tags.of(tag).clips += 1;
                }
            }
        }
        for shot in self.shots.iter().filter(|shot| recent(shot.day)) {
            totals.screenshots += usize::from(wanted(&shot.tags));
            for tag in &shot.tags {
                tags.of(tag).screenshots += 1;
            }
        }
        for stream in self.streams.iter().rev() {
            let day = self.local(stream.at).date();
            if !recent(day) {
                continue;
            }
            if !stream.connected {
                totals.not_connected += usize::from(wanted(&stream.tags));
                continue;
            }
            for tag in &stream.tags {
                tags.of(tag).streamed += stream.seconds;
            }
            if wanted(&stream.tags) {
                totals.streamed += stream.seconds;
                days.push((day, 0, stream.seconds));
                totals.streams.push(stream.clone());
            }
        }
        totals.services = services(&totals.streams);
        totals.tags = tags.sorted();
        totals.buckets = buckets(&days, from, self.today);
        let most = |moments: &[Moment]| {
            let recent = moments.iter().filter(|moment| recent(moment.day));
            most_common(recent.map(|moment| moment.name.as_str()))
        };
        totals.song = most(&self.songs);
        totals.mood = most(&self.moods);
        let played = self.commercials.iter().filter(|played| recent(played.day));
        totals.commercials = played.count();
        totals
    }
}

pub fn is_same(one: &str, other: &str) -> bool {
    one.to_lowercase() == other.to_lowercase()
}

#[derive(Default)]
struct Tags(HashMap<String, TagTotal>);

impl Tags {
    fn of(&mut self, name: &str) -> &mut TagTotal {
        let total = self.0.entry(name.to_lowercase());
        total.or_insert_with(|| TagTotal {
            name: name.into(),
            recorded: 0,
            streamed: 0,
            clips: 0,
            screenshots: 0,
        })
    }

    /// The one with the most time first.
    fn sorted(self) -> Vec<TagTotal> {
        let mut all: Vec<TagTotal> = self.0.into_values().collect();
        all.sort_by(|a, b| {
            let size = |tag: &TagTotal| (tag.recorded.max(tag.streamed), tag.clips);
            size(b).cmp(&size(a)).then_with(|| a.name.cmp(&b.name))
        });
        all
    }
}

fn services(streams: &[Stream]) -> Vec<ServiceTotal> {
    let mut all: Vec<ServiceTotal> = Vec::new();
    // The bits and seconds of streams whose average is known.
    let mut known: HashMap<&str, (i64, i64)> = HashMap::new();
    for stream in streams {
        let place = all.iter().position(|total| total.name == stream.service);
        let place = place.unwrap_or_else(|| {
            all.push(ServiceTotal {
                name: stream.service.clone(),
                streams: 0,
                seconds: 0,
                bytes: 0,
                average_kbps: None,
            });
            all.len() - 1
        });
        all[place].streams += 1;
        all[place].seconds += stream.seconds;
        all[place].bytes += stream.bytes;
        if let Some(kbps) = stream.average_kbps {
            // A long stream says more than a short one.
            let sum = known.entry(&stream.service).or_default();
            sum.0 += kbps * stream.seconds;
            sum.1 += stream.seconds;
        }
    }
    for total in &mut all {
        let sum = known.get(total.name.as_str()).filter(|sum| sum.1 > 0);
        total.average_kbps = sum.map(|(bits, seconds)| bits / seconds);
    }
    all.sort_by_key(|total| std::cmp::Reverse(total.seconds));
    all
}

fn most_common<'a>(names: impl Iterator<Item = &'a str>) -> Option<(String, usize)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for name in names {
        *counts.entry(name).or_default() += 1;
    }
    let most = counts
        .into_iter()
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(a.0)));
    most.map(|(name, count)| (name.into(), count))
}

#[derive(Clone, Copy)]
enum Step {
    Day,
    Week,
    Month,
}

impl Step {
    fn start(self, day: Date) -> Date {
        match self {
            Self::Day => day,
            Self::Week => {
                let since_monday = day.weekday().to_monday_zero_offset();
                day.saturating_sub(i64::from(since_monday).days())
            }
            Self::Month => day.first_of_month(),
        }
    }

    fn next(self, day: Date) -> Date {
        match self {
            Self::Day => day.saturating_add(1.day()),
            Self::Week => day.saturating_add(7.days()),
            Self::Month => day.saturating_add(1.month()),
        }
    }

    fn name(self, day: Date) -> String {
        match self {
            Self::Day => day.strftime("%b %-d").to_string(),
            Self::Week => format!("Week of {}", day.strftime("%b %-d")),
            Self::Month => day.strftime("%b %Y").to_string(),
        }
    }
}

/// Days, weeks or months, whichever keeps it readable. Empty ones are there too.
fn buckets(days: &[(Date, i64, i64)], from: Option<Date>, today: Date) -> Vec<Bucket> {
    let Some(first) = days.iter().map(|(day, ..)| *day).min() else {
        return Vec::new();
    };
    let from = from.unwrap_or(first);
    let length = (today - from).get_days();
    let step = match length {
        ..=31 => Step::Day,
        32..=180 => Step::Week,
        _ => Step::Month,
    };
    let mut buckets = Vec::new();
    let mut at = step.start(from);
    while at <= today {
        let next = step.next(at);
        let inside = days.iter().filter(|(day, ..)| (at..next).contains(day));
        let (recorded, streamed) = inside.fold((0, 0), |sum, day| (sum.0 + day.1, sum.1 + day.2));
        buckets.push(Bucket {
            name: step.name(at),
            recorded,
            streamed,
        });
        if next <= at {
            break;
        }
        at = next;
    }
    buckets
}

#[cfg(test)]
mod tests {
    use super::*;
    use jiff::civil::date;
    use serde_json::json;
    use std::path::Path;

    fn strings(tags: &[&str]) -> Vec<String> {
        tags.iter().map(|tag| tag.to_string()).collect()
    }

    fn history() -> History {
        let log = EventLog::in_memory().unwrap();
        let tags = strings(&["Gem Hills", "Boss"]);
        let video = Path::new("/v/one.mkv");
        let mut session = Session::start(&log, "one", Kind::Recording, video, 60.0, &tags).unwrap();
        for at in [1_000, 5_000, 7_000, 9_000] {
            session.toggle_clip(&log, at, &tags).unwrap();
        }
        session.stop(&log, 120_000).unwrap();
        session.set_tossed(&log, 2, true).unwrap();
        let other = strings(&["gem hills"]);
        let mut single = Session::start(&log, "two", Kind::Single, video, 60.0, &other).unwrap();
        single.stop(&log, 8_000).unwrap();
        let shot = json!({ "path": "/p/a.png", "tags": ["Boss"] });
        log.append("screenshot:a", 0, "screenshot.taken", &shot)
            .unwrap();
        let mut version = 0;
        for (kind, details) in [
            (
                "music.started",
                json!({ "song": "/m/a.mp3", "song_at_ms": 0 }),
            ),
            // Coming back from the Green Room is not playing it again.
            (
                "music.started",
                json!({ "song": "/m/a.mp3", "song_at_ms": 900 }),
            ),
            ("live.started", json!({ "service": "Twitch" })),
            ("live.ended", json!({ "seconds": 3, "why": "wrong key" })),
            ("live.started", json!({ "service": "Twitch" })),
            ("live.connected", json!({})),
            (
                "live.ended",
                json!({ "seconds": 300, "bytes": 150_000_000, "average_kbps": 4000, "why": null }),
            ),
        ] {
            version = log.append("studio:a", version, kind, &details).unwrap();
        }
        History::read(&log, Timestamp::now(), TimeZone::UTC).unwrap()
    }

    #[test]
    fn everything_is_added_up() {
        let totals = history().totals(&Filter::default());
        assert_eq!((totals.recordings, totals.recorded), (1, 120));
        assert_eq!((totals.clips, totals.tossed), (2, 1));
        assert_eq!(totals.screenshots, 1);
        assert_eq!((totals.streams.len(), totals.not_connected), (1, 1));
        assert_eq!(totals.streamed, 300);
        assert_eq!(totals.services[0].average_kbps, Some(4000));
        assert_eq!(totals.song, Some(("/m/a.mp3".into(), 1)));
        let names: Vec<_> = totals
            .tags
            .iter()
            .map(|tag| (tag.clips, tag.recorded))
            .collect();
        assert_eq!(names, [(2, 120), (1, 120)]);
    }

    #[test]
    fn a_tag_narrows_it_down_however_it_is_written() {
        let history = history();
        let only = |tag: &str| {
            history.totals(&Filter {
                tag: Some(tag.into()),
                ..Filter::default()
            })
        };
        let gems = only("GEM HILLS");
        assert_eq!((gems.recorded, gems.clips, gems.screenshots), (120, 2, 0));
        assert_eq!(gems.tags.len(), 2);
        let boss = only("boss");
        assert_eq!((boss.clips, boss.screenshots, boss.streamed), (1, 1, 0));
    }

    #[test]
    fn empty_days_are_kept() {
        let today = date(2026, 3, 2);
        let days = [(date(2026, 2, 27), 60, 0), (date(2026, 2, 27), 0, 30)];
        let found = buckets(&days, None, today);
        assert_eq!(found.len(), 4);
        assert_eq!((found[0].recorded, found[0].streamed), (60, 30));
        assert_eq!((found[3].name.as_str(), found[3].recorded), ("Mar 2", 0));
        let year = buckets(&days, Some(date(2025, 3, 31)), today);
        assert_eq!(year.len(), 13);
        assert_eq!(year[11].recorded, 60);
        assert!(buckets(&[], None, today).is_empty());
    }
}
