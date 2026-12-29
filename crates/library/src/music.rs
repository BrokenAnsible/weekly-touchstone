//! Which music was playing when, and what a clip does with it.

use std::path::PathBuf;

use serde_json::{Value, json};

use crate::Span;

/// A song playing at one volume for a while.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    pub start_ms: i64,
    /// `None` if it went on to the end.
    pub end_ms: Option<i64>,
    pub song: PathBuf,
    pub volume: u8,
}

/// The music during a recording.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionMusic {
    pub stretches: Vec<Stretch>,
}

impl SessionMusic {
    pub(crate) fn apply(&mut self, kind: &str, payload: &Value) {
        let at_ms = payload["at_ms"].as_i64().unwrap_or(0);
        let playing = self.stretches.last_mut().filter(|s| s.end_ms.is_none());
        let song = playing.map(|stretch| {
            stretch.end_ms = Some(at_ms);
            stretch.song.clone()
        });
        let song = match kind {
            "music.started" => payload["song"].as_str().map(PathBuf::from),
            "music.volume" => song,
            _ => None,
        };
        if let Some(song) = song {
            self.stretches.push(Stretch {
                start_ms: at_ms,
                end_ms: None,
                song,
                volume: volume(payload),
            });
        }
    }

    /// The first song heard in this part, and how loud it was.
    fn during(&self, span: Span) -> Option<(PathBuf, u8)> {
        let heard = self.stretches.iter().find(|stretch| {
            let ends_after = stretch.end_ms.is_none_or(|end| end > span.start_ms);
            stretch.start_ms < span.end_ms && ends_after
        });
        heard.map(|stretch| (stretch.song.clone(), stretch.volume))
    }
}

/// What music a clip has.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum ClipMusic {
    /// Whatever was playing, just as it was heard.
    #[default]
    Captured,
    /// Whatever was playing, at another volume.
    CapturedAt(u8),
    /// None, even if some was playing.
    None,
    /// A song added afterwards.
    Song { song: PathBuf, volume: u8 },
}

impl ClipMusic {
    /// The song that can be heard, and its volume.
    pub fn heard(&self, captured: &SessionMusic, span: Span) -> Option<(PathBuf, u8)> {
        match self {
            Self::Captured => captured.during(span),
            Self::CapturedAt(volume) => captured.during(span).map(|(song, _)| (song, *volume)),
            Self::None => None,
            Self::Song { song, volume } => Some((song.clone(), *volume)),
        }
    }

    /// The same music at another volume.
    pub fn at(&self, volume: u8) -> Self {
        match self {
            Self::Captured | Self::CapturedAt(_) => Self::CapturedAt(volume),
            Self::None => Self::None,
            Self::Song { song, .. } => Self::Song {
                song: song.clone(),
                volume,
            },
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Self::Captured => json!({ "kind": "captured" }),
            Self::CapturedAt(volume) => json!({ "kind": "captured", "volume": volume }),
            Self::None => json!({ "kind": "none" }),
            Self::Song { song, volume } => {
                json!({ "kind": "song", "song": song.to_string_lossy(), "volume": volume })
            }
        }
    }

    /// Clips from before there was music say nothing, which means as captured.
    pub fn from_json(value: &Value) -> Self {
        match (value["kind"].as_str(), value["song"].as_str()) {
            (Some("none"), _) => Self::None,
            (Some("song"), Some(song)) => Self::Song {
                song: song.into(),
                volume: volume(value),
            },
            (Some("captured"), _) if value["volume"].is_u64() => Self::CapturedAt(volume(value)),
            _ => Self::Captured,
        }
    }
}

fn volume(value: &Value) -> u8 {
    let volume = value["volume"].as_u64().unwrap_or(100);
    volume.min(100) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_music_survives_the_log() {
        let song = ClipMusic::Song {
            song: "/a b.mp3".into(),
            volume: 50,
        };
        for music in [
            ClipMusic::Captured,
            ClipMusic::CapturedAt(10),
            ClipMusic::None,
            song,
        ] {
            assert_eq!(ClipMusic::from_json(&music.to_json()), music);
        }
        assert_eq!(ClipMusic::from_json(&Value::Null), ClipMusic::Captured);
    }

    #[test]
    fn volume_changes_split_a_song() {
        let mut music = SessionMusic::default();
        music.apply(
            "music.started",
            &json!({ "at_ms": 0, "song": "a", "volume": 25 }),
        );
        music.apply("music.volume", &json!({ "at_ms": 1000, "volume": 75 }));
        music.apply(
            "music.started",
            &json!({ "at_ms": 2000, "song": "b", "volume": 75 }),
        );
        music.apply("music.stopped", &json!({ "at_ms": 3000 }));
        let during = |start_ms, end_ms| music.during(Span { start_ms, end_ms });
        assert_eq!(during(0, 500), Some(("a".into(), 25)));
        assert_eq!(during(1500, 2500), Some(("a".into(), 75)));
        assert_eq!(during(2000, 2500), Some(("b".into(), 75)));
        assert_eq!(during(3000, 4000), None);
    }
}
