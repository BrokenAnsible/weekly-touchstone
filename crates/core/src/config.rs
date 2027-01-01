//! The settings file, `config.toml`.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use toml_edit::{DocumentMut, Item, Table, value};

/// What `touchstone config init` writes.
const TEMPLATE: &str = include_str!("default.toml");

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Keyed by the number that chooses it, 1 to 9.
    pub sources: BTreeMap<u8, Source>,
    /// From before there were sources. Still read, so older files keep working.
    pub video: Video,
    pub audio: Audio,
    pub folders: Folders,
    pub recording: Recording,
    pub live: Live,
    pub music: Music,
    pub blur: Blur,
    pub voice: Voice,
    pub zine: Zine,
    pub keys: Keys,
}

/// A picture and the sound that goes with it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Source {
    pub name: String,
    pub kind: Kind,
    pub video: String,
    pub audio: String,
    /// Only for boxes with several inputs, such as the Hauppauge HD PVR.
    pub input: Input,
    /// Whether a console on such a box plays in widescreen at standard definition.
    pub wide: bool,
}

/// Which sockets a box with several inputs should use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Input {
    #[default]
    Component,
    SVideo,
    Composite,
}

impl Input {
    pub fn name(self) -> &'static str {
        match self {
            Self::Component => "component",
            Self::SVideo => "s-video",
            Self::Composite => "composite",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Brings its own sound. If that is missing, a microphone would be the wrong one.
    Capture,
    #[default]
    Webcam,
    /// Where a character is tried on. The app adds it by itself.
    #[serde(skip)]
    DressingRoom,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Webcam => "webcam",
            Self::DressingRoom => "dressing room",
        }
    }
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
    overlays: String,
    characters: String,
    green_room: String,
    commercials: String,
    zine: String,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Recording {
    pub encoder: EncoderChoice,
}

/// Streaming.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Live {
    /// Of the picture, in thousands of bits per second.
    pub bitrate: u32,
    /// Of the picture, in pixels. It is always wide.
    pub height: u32,
    pub fps: u32,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            bitrate: 4500,
            height: 720,
            fps: 60,
        }
    }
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

/// How loud music can be, in percent.
pub const VOLUMES: [u8; 5] = [10, 25, 50, 75, 100];

/// Background music.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Music {
    folder: String,
    short_folder: String,
    green_room_folder: String,
    short_seconds: u32,
    pub mode: MusicMode,
    pub volume: u8,
}

impl Default for Music {
    fn default() -> Self {
        Self {
            folder: String::new(),
            short_folder: String::new(),
            green_room_folder: String::new(),
            short_seconds: 15,
            mode: MusicMode::default(),
            volume: 25,
        }
    }
}

impl Music {
    pub fn folder(&self) -> Option<PathBuf> {
        choose(&self.folder, dirs::audio_dir(), "Music")
    }

    /// Short pieces for short clips. Inside the music folder unless set.
    fn short_folder(&self) -> Option<PathBuf> {
        match self.short_folder.is_empty() {
            true => Some(self.folder()?.join("clips")),
            false => choose(&self.short_folder, dirs::audio_dir(), "Music"),
        }
    }

    /// Everything in here plays in the Green Room. Inside the music folder unless set.
    pub fn green_room_folder(&self) -> Option<PathBuf> {
        match self.green_room_folder.is_empty() {
            true => Some(self.folder()?.join("green-room")),
            false => choose(&self.green_room_folder, dirs::audio_dir(), "Music"),
        }
    }

    /// Where to look first for a clip of this length, if not in the music folder.
    pub fn short_folder_for(&self, clip_ms: i64) -> Option<PathBuf> {
        match clip_ms < i64::from(self.short_seconds) * 1000 {
            true => self.short_folder(),
            false => None,
        }
    }
}

/// The same text in several languages, by their codes, such as `en` and `ja`.
pub type Words = BTreeMap<String, String>;

/// Your magazine.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Zine {
    /// You write in the first one.
    pub languages: Vec<String>,
    /// The small word above the name.
    pub top: Words,
    pub name: Words,
    pub slogan: Words,
    /// Describes your avatar to people who cannot see it.
    pub avatar_is: Words,
}

impl Default for Zine {
    fn default() -> Self {
        let both =
            |en: &str, ja: &str| Words::from([("en".into(), en.into()), ("ja".into(), ja.into())]);
        Self {
            languages: vec!["en".into()],
            top: both("Weekly", "週刊"),
            name: both("Touchstone", "試金石"),
            slogan: both("Play it, then say what you think", "遊んで、正直に書く。"),
            avatar_is: both("", ""),
        }
    }
}

impl Zine {
    /// `words` in `language`, or else in the first language that has them.
    pub fn say<'a>(&self, words: &'a Words, language: &str) -> Option<&'a str> {
        let others = self.languages.iter().map(String::as_str);
        let mut all = std::iter::once(language).chain(others);
        all.find_map(|language| words.get(language).filter(|text| !text.trim().is_empty()))
            .map(String::as_str)
    }
}

/// Your own voice, for a character.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Voice {
    /// Part of the microphone's name. Empty means the usual one.
    pub device: String,
}

/// Hiding things from viewers.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Blur {
    /// How far each strip reaches into the picture, in percent.
    pub edge: u32,
    /// One of these is shown while the whole picture is blurred.
    pub lines: Vec<String>,
    /// Whether a webcam starts with everything blurred.
    pub webcam_cap: bool,
}

impl Default for Blur {
    fn default() -> Self {
        let lines = [
            "Nothing to see here",
            "Brb, boss fight IRL",
            "Loading personality...",
            "You can't pause an online game, Mom",
            "Skipping this cutscene",
            "Touching grass",
        ];
        Self {
            edge: 15,
            lines: lines.map(String::from).into(),
            webcam_cap: true,
        }
    }
}

/// What happens when a song ends.
#[derive(Debug, Clone, Copy, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MusicMode {
    /// The same song again.
    #[default]
    Repeat,
    /// The next one in the folder, by name, and then from the top.
    Playlist,
    /// Any other one.
    Random,
}

impl MusicMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Repeat => "repeat",
            Self::Playlist => "playlist",
            Self::Random => "random",
        }
    }

    /// The one after this, for a key that steps through them.
    pub fn next(self) -> Self {
        match self {
            Self::Repeat => Self::Playlist,
            Self::Playlist => Self::Random,
            Self::Random => Self::Repeat,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    pub record: String,
    pub clip: String,
    pub screenshot: String,
    pub clean_screenshot: String,
    pub listen: String,
    pub viewer: String,
    pub gallery: String,
    pub tags: String,
    pub music: String,
    pub music_mode: String,
    pub next_song: String,
    pub softer: String,
    pub louder: String,
    pub game_softer: String,
    pub game_louder: String,
    pub voice_softer: String,
    pub voice_louder: String,
    pub on_air: String,
    pub go_live: String,
    pub playlist: String,
    pub green_room_video: String,
    pub songs_earlier: String,
    pub songs_later: String,
    pub commercials: String,
    pub overlay: String,
    pub overlay_place: String,
    pub blur_top: String,
    pub blur_bottom: String,
    pub blur_right: String,
    pub blur_left: String,
    pub blur_all: String,
}

impl Default for Keys {
    fn default() -> Self {
        Self {
            record: "r".into(),
            clip: "c".into(),
            screenshot: "s".into(),
            clean_screenshot: "shift+s".into(),
            listen: "m".into(),
            viewer: "v".into(),
            gallery: "g".into(),
            tags: "t".into(),
            music: "b".into(),
            music_mode: "shift+b".into(),
            next_song: "n".into(),
            softer: "-".into(),
            louder: "=".into(),
            game_softer: "[".into(),
            game_louder: "]".into(),
            voice_softer: "shift+[".into(),
            voice_louder: "shift+]".into(),
            on_air: "o".into(),
            go_live: "shift+l".into(),
            playlist: "e".into(),
            green_room_video: "shift+e".into(),
            songs_earlier: ",".into(),
            songs_later: ".".into(),
            commercials: "a".into(),
            overlay: "p".into(),
            overlay_place: "shift+p".into(),
            blur_top: "shift+5".into(),
            blur_bottom: "shift+6".into(),
            blur_right: "shift+7".into(),
            blur_left: "shift+8".into(),
            blur_all: "shift+0".into(),
        }
    }
}

impl Keys {
    /// Each action's name and its key.
    pub fn all(&self) -> [(&'static str, &str); 31] {
        [
            ("record", &self.record),
            ("clip", &self.clip),
            ("screenshot", &self.screenshot),
            ("clean_screenshot", &self.clean_screenshot),
            ("listen", &self.listen),
            ("viewer", &self.viewer),
            ("gallery", &self.gallery),
            ("tags", &self.tags),
            ("music", &self.music),
            ("music_mode", &self.music_mode),
            ("next_song", &self.next_song),
            ("softer", &self.softer),
            ("louder", &self.louder),
            ("game_softer", &self.game_softer),
            ("game_louder", &self.game_louder),
            ("voice_softer", &self.voice_softer),
            ("voice_louder", &self.voice_louder),
            ("on_air", &self.on_air),
            ("go_live", &self.go_live),
            ("playlist", &self.playlist),
            ("green_room_video", &self.green_room_video),
            ("songs_earlier", &self.songs_earlier),
            ("songs_later", &self.songs_later),
            ("commercials", &self.commercials),
            ("overlay", &self.overlay),
            ("overlay_place", &self.overlay_place),
            ("blur_top", &self.blur_top),
            ("blur_bottom", &self.blur_bottom),
            ("blur_right", &self.blur_right),
            ("blur_left", &self.blur_left),
            ("blur_all", &self.blur_all),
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

    /// Pictures to lay over the game. Next to the screenshots unless set.
    pub fn overlays(&self) -> Option<PathBuf> {
        beside_pictures(&self.overlays, "overlays")
    }

    /// Videos for people to watch while they wait.
    pub fn green_room(&self) -> Option<PathBuf> {
        let folder = choose(&self.green_room, dirs::video_dir(), "Videos")?;
        Some(match self.green_room.is_empty() {
            true => folder.join("green-room"),
            false => folder,
        })
    }

    /// Short videos that are shown in between.
    pub fn commercials(&self) -> Option<PathBuf> {
        let folder = choose(&self.commercials, dirs::video_dir(), "Videos")?;
        Some(match self.commercials.is_empty() {
            true => folder.join("commercials"),
            false => folder,
        })
    }

    /// Your magazine: your art goes in, and the finished website comes out.
    pub fn zine(&self) -> Option<PathBuf> {
        let folder = choose(&self.zine, dirs::document_dir(), "Documents")?;
        Some(match self.zine.is_empty() {
            true => folder.join("zine"),
            false => folder,
        })
    }

    /// A folder of clips for each character. Next to the screenshots unless set.
    pub fn characters(&self) -> Option<PathBuf> {
        beside_pictures(&self.characters, "characters")
    }
}

fn beside_pictures(chosen: &str, name: &str) -> Option<PathBuf> {
    let folder = choose(chosen, dirs::picture_dir(), "Pictures")?;
    Some(match chosen.is_empty() {
        true => folder.join(name),
        false => folder,
    })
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
        for (number, source) in &config.sources {
            if !(1..=9).contains(number) {
                return Err(format!("sources: use the numbers 1 to 9, not {number}"));
            }
            if source.video.is_empty() {
                return Err(format!(
                    "sources.{number}: say which device with video = ..."
                ));
            }
        }
        if !VOLUMES.contains(&config.music.volume) {
            return Err("music: volume must be 10, 25, 50, 75 or 100".into());
        }
        if !(500..=50_000).contains(&config.live.bitrate) {
            return Err("live: bitrate must be from 500 to 50000".into());
        }
        if ![480, 720, 1080, 1440, 2160].contains(&config.live.height) {
            return Err("live: height must be 480, 720, 1080, 1440 or 2160".into());
        }
        if ![30, 60].contains(&config.live.fps) {
            return Err("live: fps must be 30 or 60".into());
        }
        if !(5..=50).contains(&config.blur.edge) {
            return Err("blur: edge must be from 5 to 50".into());
        }
        // They become part of addresses.
        let is_code = |code: &String| {
            !code.is_empty() && code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        };
        let languages = &config.zine.languages;
        if languages.is_empty() || !languages.iter().all(is_code) {
            return Err(r#"zine: languages needs codes, such as ["en", "ja"]"#.into());
        }
        let keys = config.keys.all();
        let is_number = |key: &str| {
            let key = key.trim().to_lowercase();
            let key = key.strip_prefix("ctrl+").unwrap_or(&key);
            matches!(key.as_bytes(), [b'1'..=b'9'])
        };
        if let Some((action, key)) = keys.iter().find(|(_, key)| is_number(key)) {
            return Err(format!(
                "keys: {action} uses \"{key}\", but numbers choose moods and sources"
            ));
        }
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

/// Writes `sources` into the file, leaving every other setting and comment alone.
/// Creates the file if there is none.
pub fn save_sources(path: &Path, sources: &BTreeMap<u8, Source>) -> Result<(), ConfigError> {
    let read = |error| ConfigError::Read(path.into(), error);
    let invalid = |problem: String| ConfigError::Invalid(path.into(), problem);
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Config::create(path).map_err(read)?;
            TEMPLATE.into()
        }
        Err(error) => return Err(read(error)),
    };
    // Never write over a file with a mistake in it.
    Config::parse(&text).map_err(invalid)?;

    let mut file: DocumentMut = text.parse().map_err(|e| invalid(format!("{e}")))?;
    // Sources replace these.
    file.remove("video");
    file.remove("audio");
    file.remove("sources");
    let mut all = Table::new();
    all.set_implicit(true);
    for (number, source) in sources {
        let mut table = Table::new();
        table["name"] = value(&source.name);
        table["kind"] = value(source.kind.name());
        table["video"] = value(&source.video);
        table["audio"] = value(&source.audio);
        if source.input != Input::default() {
            table["input"] = value(source.input.name());
        }
        if source.wide {
            table["wide"] = value(true);
        }
        all.insert(&number.to_string(), Item::Table(table));
    }
    file.insert("sources", Item::Table(all));

    let text = file.to_string();
    Config::parse(&text).map_err(invalid)?;
    // Swap the new file in, so a crash cannot leave half of one.
    let partial = path.with_extension("partial");
    fs::write(&partial, text).map_err(read)?;
    fs::rename(&partial, path).map_err(read)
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
    fn a_zine_has_the_words_of_another_language_if_need_be() {
        let zine = Config::parse("[zine]\nlanguages = ['ja', 'en']\nname = { ja = '試金石' }");
        let zine = zine.unwrap().zine;
        assert_eq!(zine.say(&zine.name, "en"), Some("試金石"));
        assert_eq!(zine.say(&zine.top, "en"), Some("Weekly"));
        assert_eq!(zine.say(&zine.avatar_is, "en"), None);
        for wrong in ["[]", "['../x']"] {
            assert!(Config::parse(&format!("[zine]\nlanguages = {wrong}")).is_err());
        }
    }

    #[test]
    fn sources_are_checked() {
        let config = Config::parse("[sources.2]\nname = \"Switch\"\nvideo = \"HD\"").unwrap();
        assert_eq!(config.sources[&2].kind, Kind::Webcam);
        for (text, problem) in [
            ("[sources.10]\nvideo = \"x\"", "1 to 9"),
            ("[sources.1]\nname = \"x\"", "sources.1"),
            ("[keys]\nclip = \"3\"", "numbers choose moods"),
            ("[keys]\nclip = \"Ctrl+3\"", "numbers choose moods"),
            ("[blur]\nedge = 90", "5 to 50"),
            ("[live]\nbitrate = 6", "500 to 50000"),
            ("[live]\nheight = 900", "720"),
            ("[live]\nfps = 15", "30 or 60"),
        ] {
            let error = Config::parse(text).unwrap_err();
            assert!(error.contains(problem), "{error}");
        }
    }

    #[test]
    fn saving_sources_keeps_everything_else() {
        let path = std::env::temp_dir().join(format!("touchstone-src-{}.toml", std::process::id()));
        // The older layout, with a comment and a changed key.
        let old = "[video]\ndevice = \"Cam\"\n[audio]\n[keys]\n# my key\nrecord = \"f5\"\n";
        fs::write(&path, old).unwrap();
        let source = Source {
            name: "Switch".into(),
            kind: Kind::Capture,
            video: "USB \"HD\" Video".into(),
            audio: String::new(),
            input: Input::SVideo,
            wide: true,
        };
        let sources = BTreeMap::from([(1, source)]);
        save_sources(&path, &sources).unwrap();
        save_sources(&path, &sources).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let config = Config::load_from(&path).unwrap();

        fs::write(&path, "[keys]\nrecrod = 1").unwrap();
        let refused = save_sources(&path, &sources);
        let untouched = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();

        assert_eq!(
            (&config.sources, config.keys.record.as_str()),
            (&sources, "f5")
        );
        assert_eq!(config.video, Video::default());
        assert!(
            text.contains("# my key") && text.contains("[sources.1]"),
            "{text}"
        );
        assert!(refused.is_err() && untouched.contains("recrod"));
    }

    #[test]
    fn short_clips_have_their_own_music() {
        let music = Config::parse("[music]\nfolder = \"/m\"").unwrap().music;
        assert_eq!(music.short_folder_for(14_999), Some("/m/clips".into()));
        assert_eq!(music.short_folder_for(15_000), None);
        let text = "[music]\nshort_folder = \"/stings\"\nshort_seconds = 30";
        let music = Config::parse(text).unwrap().music;
        assert_eq!(music.short_folder_for(20_000), Some("/stings".into()));
        // Zero turns it off.
        let music = Config::parse("[music]\nshort_seconds = 0").unwrap().music;
        assert_eq!(music.short_folder_for(1000), None);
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
