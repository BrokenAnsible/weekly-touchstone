//! Exports clips in the background, one at a time.

use std::error::Error;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use jiff::Timestamp;
use serde_json::json;
use touchstone_edit::ClipExport;
use touchstone_library::{CLIP_JOB, ClipMusic, is_newest};
use touchstone_log::EventLog;
use touchstone_log::jobs::{self, Claim};
use touchstone_media::Encoder;

use crate::clip_sound;
use crate::news::News;

const LEASE_MS: i64 = 60_000;
const MAX_ATTEMPTS: u32 = 3;
/// How often to look for retries and jobs left by a crash.
const CHECK_EVERY: Duration = Duration::from_secs(10);

/// Starts the exporter. Send to the returned channel when there are new clips.
pub fn start(log_path: PathBuf, encoder: Encoder, news: News) -> Sender<()> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let log = match EventLog::open(&log_path) {
            Ok(log) => log,
            Err(error) => return news.say(format!("Clips are off: {error}")),
        };
        loop {
            if let Err(error) = export_all(&log, &encoder, &news) {
                news.say(format!("Clip export: {error}"));
            }
            if receiver.recv_timeout(CHECK_EVERY) == Err(RecvTimeoutError::Disconnected) {
                return;
            }
        }
    });
    sender
}

fn export_all(log: &EventLog, encoder: &Encoder, news: &News) -> Result<(), Box<dyn Error>> {
    let mut exported = 0;
    let mut folder = None;
    while let Some(claim) = jobs::claim_next(log, CLIP_JOB, now(), LEASE_MS)? {
        let number = claim.payload["number"].as_i64().unwrap_or(0);
        let output = PathBuf::from(claim.payload["output"].as_str().unwrap_or_default());
        if !is_newest(log, &claim.payload)? {
            claim.succeed(log, &json!({ "skipped": "the clip has changed since" }))?;
            continue;
        }
        news.say(format!("Exporting clip {number}..."));
        if export(log, encoder, news, claim, number)? {
            exported += 1;
            folder = output.parent().map(PathBuf::from);
        }
    }
    if let Some(folder) = folder {
        let noun = if exported == 1 { "clip" } else { "clips" };
        news.say(format!("Saved {exported} {noun} to {}", folder.display()));
    }
    Ok(())
}

/// Returns whether the clip was saved.
fn export(
    log: &EventLog,
    encoder: &Encoder,
    news: &News,
    mut claim: Claim,
    number: i64,
) -> Result<bool, Box<dyn Error>> {
    let text = |key: &str| PathBuf::from(claim.payload[key].as_str().unwrap_or_default());
    let time = |key: &str| claim.payload[key].as_i64().unwrap_or(0);
    let music = ClipMusic::from_json(&claim.payload["music"]);
    let separate = claim.payload["separate_tracks"].as_bool() == Some(true);
    let mut clip = ClipExport {
        source: text("source"),
        output: text("output"),
        start_ms: time("start_ms"),
        end_ms: time("end_ms"),
        sound: clip_sound::plan(separate, &music),
    };

    let job = claim.payload.clone();
    let single = job["single"].as_bool().unwrap_or(false);
    if single && !clip.source.exists() {
        // An older single clip, of which only the finished file is left.
        let untouched = text("untouched");
        if !untouched.exists() && music == ClipMusic::Captured {
            // Only brought back after being tossed.
            claim.succeed(log, &json!({ "output": clip.output.to_string_lossy() }))?;
            return Ok(true);
        }
        if !untouched.exists() {
            // Its sound is about to change, so keep it as it was.
            fs::create_dir_all(untouched.parent().unwrap_or(&untouched))?;
            fs::rename(&clip.output, &untouched)?;
        }
        clip.source = untouched;
    }
    // Before recordings were kept, a single clip's was only temporary.
    let temporary = single && !separate && clip.source == text("source");

    let mut renew_at = now() + LEASE_MS / 2;
    let tick = || {
        if now() >= renew_at {
            claim
                .renew(log, now(), LEASE_MS)
                .map_err(io::Error::other)?;
            renew_at = now() + LEASE_MS / 2;
        }
        Ok(())
    };
    let result = match single {
        true => clip.repackage(tick),
        false => clip.run(encoder, tick),
    };
    match result {
        Ok(()) => {
            if temporary {
                // The clip now has everything the temporary file had.
                fs::remove_file(&clip.source)?;
            } else if !single && !is_newest(log, &job)? {
                // Changed or tossed while it was exporting. A newer job makes the right
                // file, if there should be one at all.
                fs::remove_file(&clip.output)?;
                claim.succeed(log, &json!({ "skipped": "the clip changed meanwhile" }))?;
                return Ok(false);
            }
            claim.succeed(log, &json!({ "output": clip.output.to_string_lossy() }))?;
            Ok(true)
        }
        Err(error) => {
            let retry = claim.attempt < MAX_ATTEMPTS;
            let retry_at = retry.then(|| now() + 30_000 * i64::from(claim.attempt));
            news.say(match retry {
                true => format!("Clip {number} failed, will retry: {error}"),
                false => format!("Clip {number} failed: {error}"),
            });
            claim.fail(log, &error.to_string(), retry_at)?;
            Ok(false)
        }
    }
}

fn now() -> i64 {
    Timestamp::now().as_millisecond()
}
