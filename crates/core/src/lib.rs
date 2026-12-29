//! What every part of Weekly Touchstone shares. For now, that is the config file.

mod config;

pub use config::{
    Audio, Config, ConfigError, EncoderChoice, Folders, Keys, Kind, Recording, Source, Video,
    save_sources,
};
