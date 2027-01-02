//! The tags of the live view. They are for everything captured while the app is open, also for
//! what was captured before you typed them.

use touchstone_log::{Event, EventLog, Result};

use crate::{is_kind, read_tags};

/// Every time tags were set, for each time the app was opened.
#[derive(Default)]
pub struct LiveTags(Vec<Stretch>);

/// From one place in the log until the next stretch: you only added tags, so they are all about
/// the same game. Taking one away starts another.
struct Stretch {
    from: i64,
    tags: Vec<String>,
}

impl LiveTags {
    pub fn read(log: &EventLog) -> Result<Self> {
        let mut events = log.of_type("studio.opened")?;
        events.extend(log.of_type("tags.set")?);
        events.sort_by_key(|event| event.seq);
        let mut stretches: Vec<Stretch> = Vec::new();
        for event in &events {
            // Opening the app starts without tags. That something is an interview does not reach
            // back to what came before.
            let mut tags = read_tags(&event.payload);
            tags.retain(|tag| !is_kind(tag));
            match stretches.last_mut() {
                Some(last)
                    if event.kind == "tags.set"
                        && last.tags.iter().all(|tag| tags.contains(tag)) =>
                {
                    last.tags = tags;
                }
                _ => stretches.push(Stretch {
                    from: event.seq,
                    tags,
                }),
            }
        }
        Ok(Self(stretches))
    }

    /// The tags of something captured at this place in the log, which had `own` tags then.
    pub fn at(&self, seq: i64, own: Vec<String>) -> Vec<String> {
        let after = self.0.partition_point(|stretch| stretch.from <= seq);
        let Some(stretch) = after.checked_sub(1).map(|index| &self.0[index]) else {
            return own;
        };
        // Something that is about another game stays that way.
        let is_other = |tag: &String| !is_kind(tag) && !stretch.tags.contains(tag);
        if own.iter().any(is_other) {
            return own;
        }
        let mut tags = stretch.tags.clone();
        for tag in own {
            if !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        tags
    }

    pub(crate) fn of(&self, event: &Event) -> Vec<String> {
        self.at(event.seq, read_tags(&event.payload))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Activity, Kind, Look, Session, log_screenshot, screenshots};
    use serde_json::json;
    use std::path::Path;

    struct Studio {
        log: EventLog,
        activity: Activity,
        now: Vec<String>,
    }

    impl Studio {
        fn open(log: EventLog, id: &str) -> Self {
            let activity = Activity::open(&log, id, &json!({})).unwrap();
            let now = Vec::new();
            Self { log, activity, now }
        }

        fn tag(&mut self, tags: &[&str]) {
            self.now = tags.iter().map(ToString::to_string).collect();
            let details = json!({ "tags": self.now });
            self.activity.note(&self.log, "tags.set", &details).unwrap();
        }

        fn shot(&self, name: &str) {
            log_screenshot(&self.log, Path::new(name), None, &self.now, Look::AsSeen).unwrap();
        }

        fn tags(&self) -> Vec<String> {
            let all = screenshots(&self.log).unwrap();
            all.iter().map(|shot| shot.tags.join("+")).collect()
        }
    }

    #[test]
    fn screenshots_get_tags_that_came_later() {
        let mut studio = Studio::open(EventLog::in_memory().unwrap(), "1");
        studio.shot("menu");
        assert_eq!(studio.tags(), [""]);
        studio.tag(&["Gem Hills"]);
        studio.shot("valley");
        studio.tag(&["Gem Hills", "Boss"]);
        assert_eq!(studio.tags(), ["Gem Hills+Boss", "Gem Hills+Boss"]);

        // Another game leaves the first one alone.
        studio.tag(&["Moon Kart"]);
        studio.shot("race");
        studio.tag(&[]);
        studio.shot("other menu");
        studio.tag(&["Tiny Tides"]);
        let all = [
            "Gem Hills+Boss",
            "Gem Hills+Boss",
            "Moon Kart",
            "Tiny Tides",
        ];
        assert_eq!(studio.tags(), all);

        // So does another time.
        let mut studio = Studio::open(studio.log, "2");
        studio.shot("next day");
        assert_eq!(studio.tags()[3..], ["Tiny Tides", ""]);

        // Your own choice stays, even if it is none.
        let own = json!({ "tags": [] });
        let log = &studio.log;
        log.append("screenshot:menu", 1, "screenshot.tagged", &own)
            .unwrap();
        studio.tag(&["Lantern Keep"]);
        assert_eq!(studio.tags()[..2], ["", "Gem Hills+Boss"]);
        assert_eq!(studio.tags()[4], "Lantern Keep");
    }

    #[test]
    fn another_game_is_never_replaced() {
        let mut studio = Studio::open(EventLog::in_memory().unwrap(), "1");
        studio.tag(&["Gem Hills"]);
        studio.now = vec!["Moon Kart".into()];
        studio.shot("race");
        assert_eq!(studio.tags(), ["Moon Kart"]);
    }

    #[test]
    fn an_interview_does_not_reach_back() {
        let mut studio = Studio::open(EventLog::in_memory().unwrap(), "1");
        studio.shot("menu");
        studio.tag(&["Gem Hills", "interview"]);
        studio.shot("chat");
        studio.tag(&["Gem Hills"]);
        studio.shot("valley");
        studio.tag(&["Gem Hills", "Boss"]);
        let all = [
            "Gem Hills+Boss",
            "Gem Hills+Boss+interview",
            "Gem Hills+Boss",
        ];
        assert_eq!(studio.tags(), all);
    }

    #[test]
    fn recordings_and_clips_do_too() {
        let mut studio = Studio::open(EventLog::in_memory().unwrap(), "1");
        let video = Path::new("/v/r.mkv");
        for id in ["a", "b"] {
            let log = &studio.log;
            let mut session =
                Session::start(log, id, Kind::Recording, video, 60.0, &studio.now).unwrap();
            session.toggle_clip(log, 1000, &studio.now).unwrap();
            session.toggle_clip(log, 2000, &[]).unwrap();
            session.stop(log, 9000).unwrap();
        }
        let load = |studio: &Studio, id: &str| Session::load(&studio.log, id).unwrap().unwrap();
        let own = ["Mine".to_string()];
        load(&studio, "b").tag_clip(&studio.log, 1, &own).unwrap();
        studio.tag(&["Gem Hills"]);
        let (a, b) = (load(&studio, "a"), load(&studio, "b"));
        assert_eq!(
            (&a.tags[..], &a.clips[0].tags[..]),
            (&studio.now[..], &studio.now[..])
        );
        assert_eq!(
            (&b.tags[..], &b.clips[0].tags[..]),
            (&studio.now[..], &own[..])
        );
        assert_eq!(Session::all(&studio.log).unwrap()[0].tags, studio.now);
    }
}
