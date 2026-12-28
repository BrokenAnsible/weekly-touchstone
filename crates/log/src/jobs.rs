//! Work to do later, tracked entirely through events.
//!
//! requested -> claimed (-> renewed) -> succeeded or failed

use serde_json::{Value, json};

use crate::{Event, EventLog, LogError, Result};

/// The right to work on a job until its lease runs out.
#[derive(Debug)]
pub struct Claim {
    pub id: String,
    pub payload: Value,
    /// 1 on the first try.
    pub attempt: u32,
    version: i64,
}

#[derive(Debug, PartialEq)]
enum State {
    /// Can be claimed from this time on (milliseconds since 1970).
    Ready {
        from: i64,
    },
    Finished,
}

/// Adds a job. Asking twice for the same id is harmless and returns `false`.
pub fn request(log: &EventLog, id: &str, kind: &str, payload: &Value) -> Result<bool> {
    let event = json!({ "kind": kind, "payload": payload });
    match log.append(id, 0, "job.requested", &event) {
        Ok(_) => Ok(true),
        Err(LogError::Conflict) => Ok(false),
        Err(error) => Err(error),
    }
}

/// Claims the oldest job of this kind that is ready, if there is one.
pub fn claim_next(log: &EventLog, kind: &str, now: i64, lease_ms: i64) -> Result<Option<Claim>> {
    for requested in log.of_type("job.requested")? {
        if requested.payload["kind"] != kind {
            continue;
        }
        let events = log.stream(&requested.stream)?;
        let version = events.last().map_or(0, |event| event.version);
        match state(&events) {
            State::Ready { from } if from <= now => {}
            _ => continue,
        }
        let lease = json!({ "until": now + lease_ms });
        match log.append(&requested.stream, version, "job.claimed", &lease) {
            Ok(version) => {
                let earlier = events.iter().filter(|e| e.kind == "job.claimed").count();
                return Ok(Some(Claim {
                    id: requested.stream,
                    payload: requested.payload["payload"].clone(),
                    attempt: earlier as u32 + 1,
                    version,
                }));
            }
            // Another worker got it first. Try the next one.
            Err(LogError::Conflict) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

impl Claim {
    /// Keeps the job for longer. Fails if another worker has taken over.
    pub fn renew(&mut self, log: &EventLog, now: i64, lease_ms: i64) -> Result<()> {
        let lease = json!({ "until": now + lease_ms });
        self.version = log.append(&self.id, self.version, "job.renewed", &lease)?;
        Ok(())
    }

    pub fn succeed(self, log: &EventLog, result: &Value) -> Result<()> {
        log.append(&self.id, self.version, "job.succeeded", result)?;
        Ok(())
    }

    /// Records a failure. With `retry_at` the job runs again; without it, it is over.
    pub fn fail(self, log: &EventLog, error: &str, retry_at: Option<i64>) -> Result<()> {
        let payload = json!({ "error": error, "retry_at": retry_at });
        log.append(&self.id, self.version, "job.failed", &payload)?;
        Ok(())
    }
}

fn state(events: &[Event]) -> State {
    let Some(last) = events.last() else {
        return State::Finished;
    };
    match last.kind.as_str() {
        "job.requested" => State::Ready { from: 0 },
        "job.claimed" | "job.renewed" => match last.payload["until"].as_i64() {
            Some(until) => State::Ready { from: until },
            None => State::Finished,
        },
        "job.failed" => match last.payload["retry_at"].as_i64() {
            Some(from) => State::Ready { from },
            None => State::Finished,
        },
        _ => State::Finished,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log_with_job() -> EventLog {
        let log = EventLog::in_memory().unwrap();
        assert!(request(&log, "job:1", "clip", &json!({"n": 1})).unwrap());
        log
    }

    #[test]
    fn a_job_is_requested_once_and_claimed_once() {
        let log = log_with_job();
        assert!(!request(&log, "job:1", "clip", &json!({"n": 1})).unwrap());
        assert!(claim_next(&log, "upload", 0, 100).unwrap().is_none());

        let claim = claim_next(&log, "clip", 0, 100).unwrap().unwrap();
        assert_eq!((claim.attempt, &claim.payload), (1, &json!({"n": 1})));
        assert!(claim_next(&log, "clip", 99, 100).unwrap().is_none());

        claim.succeed(&log, &json!({})).unwrap();
        assert!(claim_next(&log, "clip", 9999, 100).unwrap().is_none());
    }

    #[test]
    fn an_expired_claim_moves_on_and_the_old_worker_is_refused() {
        let log = log_with_job();
        let old = claim_next(&log, "clip", 0, 100).unwrap().unwrap();
        let new = claim_next(&log, "clip", 100, 100).unwrap().unwrap();
        assert_eq!(new.attempt, 2);
        assert!(matches!(
            old.succeed(&log, &json!({})),
            Err(LogError::Conflict)
        ));
        new.succeed(&log, &json!({})).unwrap();
    }

    #[test]
    fn renewing_keeps_a_claim() {
        let log = log_with_job();
        let mut claim = claim_next(&log, "clip", 0, 100).unwrap().unwrap();
        claim.renew(&log, 90, 100).unwrap();
        assert!(claim_next(&log, "clip", 150, 100).unwrap().is_none());
    }

    #[test]
    fn failures_retry_when_told_to() {
        let log = log_with_job();
        let claim = claim_next(&log, "clip", 0, 100).unwrap().unwrap();
        claim.fail(&log, "disk full", Some(500)).unwrap();
        assert!(claim_next(&log, "clip", 499, 100).unwrap().is_none());
        let claim = claim_next(&log, "clip", 500, 100).unwrap().unwrap();
        claim.fail(&log, "still full", None).unwrap();
        assert!(claim_next(&log, "clip", 9999, 100).unwrap().is_none());
    }
}
