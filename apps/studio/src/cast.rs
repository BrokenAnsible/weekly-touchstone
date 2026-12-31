//! Who is on stage: the character that is dressed up, wherever it is shown.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use touchstone_character::Actor;

use crate::news::News;

/// Someone who was off stage for this long goes home. A character takes a lot of memory.
const PATIENCE: Duration = Duration::from_secs(5 * 60);

/// Clones share it.
#[derive(Clone, Default)]
pub struct Cast(Arc<Mutex<State>>);

#[derive(Default)]
struct State {
    actor: Option<Actor>,
    /// Being read now. If another one is asked for meanwhile, this one is not wanted.
    loading: Option<String>,
    /// Ready, but nobody has shown it anywhere yet.
    arrived: Option<Actor>,
    /// The folder of the last one, even after it went home.
    folder: Option<PathBuf>,
    off_since: Option<Instant>,
}

impl Cast {
    pub fn actor(&self) -> Option<Actor> {
        self.0.lock().unwrap().actor.clone()
    }

    /// Reads a character in the background. `take_arrival` then has it.
    pub fn call(&self, folder: &Path, news: &News) {
        let name = touchstone_overlay::name(folder);
        self.0.lock().unwrap().loading = Some(name.clone());
        news.say(format!("Getting {name} ready..."));
        let (cast, folder, news) = (self.clone(), folder.to_path_buf(), news.clone());
        thread::spawn(move || {
            let result = Actor::load(&folder);
            let mut state = cast.0.lock().unwrap();
            if state.loading.as_ref() != Some(&name) {
                return;
            }
            state.loading = None;
            match result {
                Ok(actor) => {
                    state.actor = Some(actor.clone());
                    state.arrived = Some(actor);
                    state.folder = Some(folder);
                    state.off_since = None;
                    news.say(format!("{name} is ready"));
                }
                Err(error) => news.say(format!("Cannot use {name}: {error}")),
            }
        });
    }

    /// The folder of whoever was here last.
    pub fn last(&self) -> Option<PathBuf> {
        self.0.lock().unwrap().folder.clone()
    }

    /// Has to hear regularly whether the character can be seen. Returns whether it just
    /// went home.
    pub fn wait(&self, on_stage: bool) -> bool {
        let mut state = self.0.lock().unwrap();
        let is_busy = on_stage || state.arrived.is_some() || state.actor.is_none();
        if is_busy {
            state.off_since = None;
            return false;
        }
        let gone = state.off_since.get_or_insert_with(Instant::now).elapsed() > PATIENCE;
        if gone {
            state.actor = None;
        }
        gone
    }

    pub fn is_calling(&self) -> bool {
        self.0.lock().unwrap().loading.is_some()
    }

    pub fn take_arrival(&self) -> Option<Actor> {
        self.0.lock().unwrap().arrived.take()
    }

    pub fn say(&self, loud: f32) {
        if let Some(actor) = &self.0.lock().unwrap().actor {
            actor.say(loud);
        }
    }
}
