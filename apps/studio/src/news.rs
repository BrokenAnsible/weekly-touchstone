//! Messages from background threads to the line under the video.

use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

use rune::Waker;

#[derive(Clone)]
pub struct News {
    sender: Sender<String>,
    waker: Arc<OnceLock<Waker>>,
}

impl News {
    pub fn new(sender: Sender<String>) -> Self {
        Self {
            sender,
            waker: Arc::default(),
        }
    }

    pub fn set_waker(&self, waker: Waker) {
        let _ = self.waker.set(waker);
    }

    pub fn say(&self, message: impl Into<String>) {
        // This only fails while the window is closing.
        let _ = self.sender.send(message.into());
        self.wake();
    }

    pub fn wake(&self) {
        if let Some(waker) = self.waker.get() {
            waker();
        }
    }
}
