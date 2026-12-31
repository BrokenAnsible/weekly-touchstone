//! Whether you are on the air. Nobody is until they say so.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Clones share it.
#[derive(Clone, Default)]
pub struct Mic(Arc<AtomicUsize>);

impl Mic {
    /// Whether you went on the air with the source at this place.
    pub fn is_on(&self, place: usize) -> bool {
        self.0.load(Ordering::Relaxed) == place + 1
    }

    /// Returns whether you are on the air now.
    pub fn toggle(&self, place: usize) -> bool {
        let on = !self.is_on(place);
        self.0
            .store(if on { place + 1 } else { 0 }, Ordering::Relaxed);
        on
    }

    /// Returns whether you were on the air.
    pub fn off(&self) -> bool {
        self.0.swap(0, Ordering::Relaxed) != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_off_until_you_turn_it_on_and_after_you_leave() {
        let mic = Mic::default();
        assert!(!mic.is_on(0) && !mic.is_on(1));
        mic.toggle(1);
        assert!(mic.is_on(1) && !mic.is_on(0));
        mic.off();
        assert!(!mic.is_on(1));
        mic.toggle(1);
        mic.toggle(1);
        assert!(!mic.is_on(1));
    }
}
