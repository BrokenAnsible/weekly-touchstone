//! Which source is on. The camera and sound threads follow it.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use touchstone_capture::Source;

#[derive(Clone)]
pub struct Selector {
    sources: Arc<Vec<Source>>,
    current: Arc<AtomicUsize>,
    changed: Arc<(Mutex<()>, Condvar)>,
}

impl Selector {
    pub fn new(sources: Vec<Source>) -> Self {
        Self {
            sources: Arc::new(sources),
            current: Arc::default(),
            changed: Arc::default(),
        }
    }

    pub fn all(&self) -> &[Source] {
        &self.sources
    }

    /// The place of the source that is on.
    pub fn current(&self) -> usize {
        self.current.load(Ordering::Relaxed)
    }

    pub fn source(&self) -> Option<Source> {
        self.sources.get(self.current()).cloned()
    }

    /// Finds the place of the source with this number.
    pub fn find(&self, number: u8) -> Option<usize> {
        self.sources.iter().position(|s| s.number == number)
    }

    pub fn select(&self, place: usize) {
        let _guard = self.changed.0.lock().unwrap();
        self.current.store(place, Ordering::Relaxed);
        self.changed.1.notify_all();
    }

    /// Waits before trying a source again, or until another one is chosen.
    pub fn wait_for_change(&self, from: usize, at_most: Duration) {
        let guard = self.changed.0.lock().unwrap();
        let same = |_: &mut ()| self.current() == from;
        drop(self.changed.1.wait_timeout_while(guard, at_most, same));
    }
}
