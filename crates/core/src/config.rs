//! The settings file, `config.toml`.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// What `touchstone config init` writes.
const TEMPLATE: &str = include_str!("default.toml");

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub video: Video,
    pub audio: Audio,
    pub folders: Folders,
    pub recording: Recording,
    pub keys: Keys,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Video {
    pub device: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Audio {
    pub device: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Folders {
    recordings: String,
    screenshots: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    pub encoder: EncoderChoice,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EncoderChoice {
    #[default]
    Auto,
    Nvenc,
    Vaapi,
    X264,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    pub record: String,
    pub clip: String,
    pub screenshot: String,
    pub listen: String,
    pub viewer: String,
    pub tags: String,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            record: "r".into(),
            clip: "c".into(),
            screenshot: "s".into(),
            listen: "m".into(),
            viewer: "v".into(),
            tags: "t".into(),
        }
    }
}

impl Keys {
    /// Each action's name and its key.
    pub fn all(&self) -> [(&'static str, &str); 6] {
        [
            ("record", &self.record),
            ("clip", &self.clip),
            ("screenshot", &self.screenshot),
            ("listen", &self.listen),
            ("viewer", &self.viewer),
            ("tags", &self.tags),
        ]
    }
}

impl Folders {
    /// Where recordings go, or `None` if the system has no Videos folder.
    pub fn recordings(&self) -> Option<PathBuf> {
        choose(&self.recordings, dirs::video_dir(), "Videos")
    }

    pub fn screenshots(&self) -> Option<PathBuf> {
        choose(&self.screenshots, dirs::picture_dir(), "Pictures")
    }
}

fn choose(chosen: &str, system: Option<PathBuf>, name: &str) -> Option<PathBuf> {
    let home = dirs::home_dir();
    if chosen.is_empty() {
        let folder = system.or_else(|| home.map(|home| home.join(name)))?;
        return Some(folder.join("weekly-touchstone"));
    }
    match chosen.strip_prefix('~') {
        Some(rest) => Some(home?.join(rest.trim_start_matches(['/', '\\']))),
        None => Some(chosen.into()),
    }
}

#[derive(Debug)]
pub enum ConfigError {
    Read(PathBuf, io::Error),
    /// The file has a mistake in it.
    Invalid(PathBuf, String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Read(path, error) => write!(f, "{}: {error}", path.display()),
            Self::Invalid(path, problem) => write!(f, "{}: {problem}", path.display()),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Where the file belongs, whether or not it exists.
    pub fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|dir| dir.join("weekly-touchstone").join("config.toml"))
    }

    /// Reads the file, or gives the defaults if there is none.
    pub fn load() -> Result<Self, ConfigError> {
        match Self::path() {
            Some(path) => Self::load_from(&path),
            None => Ok(Self::default()),
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, ConfigError> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(error) => return Err(ConfigError::Read(path.into(), error)),
        };
        Self::parse(&text).map_err(|problem| ConfigError::Invalid(path.into(), problem))
    }

    fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| {
            let line = error
                .span()
                .map(|span| text[..span.start].matches('\n').count() + 1);
            match line {
                Some(line) => format!("line {line}: {}", error.message()),
                None => error.message().to_string(),
            }
        })?;
        let keys = config.keys.all();
        for (index, (action, key)) in keys.iter().enumerate() {
            if let Some((other, _)) = keys[..index].iter().find(|(_, k)| same_key(k, key)) {
                return Err(format!("keys: {other} and {action} both use \"{key}\""));
            }
        }
        Ok(config)
    }

    /// Writes a file with every setting explained. Never replaces one that exists.
    pub fn create(path: &Path) -> io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        let mut file = fs::File::create_new(path)?;
        io::Write::write_all(&mut file, TEMPLATE.as_bytes())
    }
}

fn same_key(a: &str, b: &str) -> bool {
    a.trim().eq_ignore_ascii_case(b.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_written_file_matches_the_defaults() {
        assert_eq!(Config::parse(TEMPLATE).unwrap(), Config::default());
        assert_eq!(Config::parse("").unwrap(), Config::default());
    }

    #[test]
    fn settings_can_be_given_one_at_a_time() {
        let config = Config::parse("[keys]\nclip = \"x\"\n[recording]\nencoder = \"nvenc\"");
        let config = config.unwrap();
        assert_eq!(
            (config.keys.clip.as_str(), config.keys.record.as_str()),
            ("x", "r")
        );
        assert_eq!(config.recording.encoder, EncoderChoice::Nvenc);
    }

    #[test]
    fn mistakes_say_where_they_are() {
        let typo = Config::parse("[keys]\nrecord = \"r\"\nclpi = \"c\"").unwrap_err();
        assert!(
            typo.starts_with("line 3: ") && typo.contains("clpi"),
            "{typo}"
        );
        let twice = Config::parse("[keys]\nclip = \"R\"").unwrap_err();
        assert_eq!(twice, "keys: record and clip both use \"R\"");
    }

    #[test]
    fn folders_can_start_at_home() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(choose("~/Games", None, "Videos"), Some(home.join("Games")));
        assert_eq!(
            choose("/mnt/clips", None, "Videos"),
            Some("/mnt/clips".into())
        );
        assert!(
            choose("", None, "Videos")
                .unwrap()
                .ends_with("Videos/weekly-touchstone")
        );
    }
}
