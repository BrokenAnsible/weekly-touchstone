//! The Weekly Touchstone window: a live preview with keys to capture it.

mod cast;
mod clip_sound;
mod clips;
mod commercials;
mod feed;
mod gallery;
mod level;
mod live_box;
mod mic;
mod music_box;
mod news;
mod placing;
mod playlist;
mod recorder;
mod screenshot;
mod selector;
mod sound;
mod tag_box;
mod viewer;
mod viewer_screen;
mod voice;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use commercials::{Change, CommercialBox, minutes};
use feed::{Feed, Status};
use gallery::Gallery;
use live_box::{Answer, LiveBox};
use music_box::{Choice, MusicBox};
use news::News;
use placing::{Picked, PictureBox, Placed, Placing};
use playlist::{Edited, PlaylistBox};
use recorder::{Command, Progress, Recorder};
use rune::tok::{self, type_};
use rune::{
    App, AppSpec, Chord, Color, Cx, El, KeyEvent, SurfaceFit, Tx, Waker, col, el, row, text,
};
use selector::Selector;
use sound::Sound;
use tag_box::{TagBox, Target};
use touchstone_capture::{Source, sources};
use touchstone_character::{Actor, characters};
use touchstone_core::{Config, Keys, MusicMode};
use touchstone_cover::{Cover, Part, Showing};
use touchstone_curtain::{Spot, intro_of, intro_seconds, videos};
use touchstone_library::{Kind, Look};
use touchstone_live::{AudienceAddress, Phase, Service, Viewers};
use touchstone_log::EventLog;
use touchstone_media::audio_tracks;
use touchstone_music::{Deck, Playing, title};
use touchstone_overlay::{Showing as OverlayShowing, pictures};
use touchstone_record::Behind;
use touchstone_secrets::{SecretStore, System};
use viewer_screen::ViewerScreen;
use voice::{Voice, YOURS};

/// The first two numbers are for these. Devices come after them.
const DRESSING_ROOM: u8 = 1;
const GREEN_ROOM: u8 = 2;
const MESSAGE_SECONDS: f64 = 5.0;
const METER_STEPS: f32 = 40.0;
const METER_WIDTH: f32 = 160.0;

struct Studio {
    config: Config,
    keys: Bindings,
    selector: Selector,
    feed: Feed,
    sound: Sound,
    voice: Voice,
    /// Plays the live background music.
    deck: Deck,
    /// Plays the Green Room's playlist.
    green_deck: Deck,
    /// Plays the sound of commercials.
    commercial_deck: Deck,
    /// The one that can be seen now.
    on_air: Option<PathBuf>,
    /// The device that was on last, which is what the curtain hangs in front of.
    last_device: usize,
    was_down: bool,
    /// The intro waits for a recording to begin, and since when it has been ready.
    record_with_intro: Option<Option<Instant>>,
    playlist_box: Option<PlaylistBox>,
    commercial_box: Option<CommercialBox>,
    live_box: Option<LiveBox>,
    /// How the stream is doing, and what to say about it.
    live: Option<(Phase, String)>,
    video_box: Option<PictureBox>,
    recorder: Recorder,
    /// Taken by the recorder thread when it starts.
    commands: Option<Receiver<Command>>,
    news: News,
    inbox: Receiver<String>,
    /// Open in place of the live preview.
    viewer: Option<ViewerScreen>,
    /// Open in place of the live preview as well.
    gallery: Option<Gallery>,
    /// Open while tags are being typed. Other keys then only type.
    tag_box: Option<TagBox>,
    /// Open while a song is being chosen.
    music_box: Option<MusicBox>,
    /// Open while an overlay is being chosen.
    picture_box: Option<PictureBox>,
    /// While an overlay is being moved.
    placing: Option<Placing>,

    // What the window last showed, so it only rebuilds when something changes.
    status: Status,
    source: usize,
    progress: Option<String>,
    meter: Meter,
    voice_meter: Option<Meter>,
    /// Whether you are on the air.
    is_live: bool,
    moods: Option<String>,
    tags: Vec<String>,
    music: Playing,
    green_music: Playing,
    songs_after: u32,
    blur: Showing,
    overlay: Option<OverlayShowing>,
    message: Option<Message>,
}

#[derive(Default, PartialEq)]
struct Meter {
    label: String,
    /// Loudness in whole steps, so tiny changes do not redraw the window.
    step: u32,
}

/// What each key does.
struct Bindings {
    record: Chord,
    clip: Chord,
    screenshot: Chord,
    clean_screenshot: Chord,
    listen: Chord,
    on_air: Chord,
    go_live: Chord,
    viewer: Chord,
    gallery: Chord,
    tags: Chord,
    music: Chord,
    music_mode: Chord,
    next_song: Chord,
    softer: Chord,
    louder: Chord,
    game_softer: Chord,
    game_louder: Chord,
    voice_softer: Chord,
    voice_louder: Chord,
    playlist: Chord,
    green_room_video: Chord,
    songs_earlier: Chord,
    songs_later: Chord,
    commercials: Chord,
    overlay: Chord,
    overlay_place: Chord,
    blur: [(Chord, Part); 5],
}

impl Bindings {
    fn new(keys: &Keys) -> Result<Self, String> {
        let chord = |action: &str, key: &str| {
            Chord::parse(key).map_err(|error| format!("keys: {action} = \"{key}\": {error}"))
        };
        Ok(Self {
            record: chord("record", &keys.record)?,
            clip: chord("clip", &keys.clip)?,
            screenshot: chord("screenshot", &keys.screenshot)?,
            clean_screenshot: chord("clean_screenshot", &keys.clean_screenshot)?,
            listen: chord("listen", &keys.listen)?,
            on_air: chord("on_air", &keys.on_air)?,
            go_live: chord("go_live", &keys.go_live)?,
            viewer: chord("viewer", &keys.viewer)?,
            gallery: chord("gallery", &keys.gallery)?,
            tags: chord("tags", &keys.tags)?,
            music: chord("music", &keys.music)?,
            music_mode: chord("music_mode", &keys.music_mode)?,
            next_song: chord("next_song", &keys.next_song)?,
            softer: chord("softer", &keys.softer)?,
            louder: chord("louder", &keys.louder)?,
            game_softer: chord("game_softer", &keys.game_softer)?,
            game_louder: chord("game_louder", &keys.game_louder)?,
            voice_softer: chord("voice_softer", &keys.voice_softer)?,
            voice_louder: chord("voice_louder", &keys.voice_louder)?,
            playlist: chord("playlist", &keys.playlist)?,
            green_room_video: chord("green_room_video", &keys.green_room_video)?,
            songs_earlier: chord("songs_earlier", &keys.songs_earlier)?,
            songs_later: chord("songs_later", &keys.songs_later)?,
            commercials: chord("commercials", &keys.commercials)?,
            overlay: chord("overlay", &keys.overlay)?,
            overlay_place: chord("overlay_place", &keys.overlay_place)?,
            blur: [
                (chord("blur_top", &keys.blur_top)?, Part::Top),
                (chord("blur_bottom", &keys.blur_bottom)?, Part::Bottom),
                (chord("blur_right", &keys.blur_right)?, Part::Right),
                (chord("blur_left", &keys.blur_left)?, Part::Left),
                (chord("blur_all", &keys.blur_all)?, Part::Everything),
            ],
        })
    }
}

struct Message {
    text: String,
    shown_at: f64,
}

impl Studio {
    /// Starts with the user's settings, or the defaults and an explanation if the config
    /// file has a mistake in it.
    fn new() -> Self {
        let config = Config::load().map_err(|error| error.to_string());
        match config.and_then(Self::with) {
            Ok(studio) => studio,
            Err(problem) => {
                eprintln!("{problem}");
                let studio = Self::with(Config::default()).expect("the default keys are valid");
                studio.news.say(format!("Using defaults. {problem}"));
                studio
            }
        }
    }

    fn with(config: Config) -> Result<Self, String> {
        let (sender, inbox) = mpsc::channel();
        let (recorder, commands) = Recorder::new();
        let cover = Cover::new(config.blur.edge, config.blur.lines.clone());
        let mut feed = Feed::new(cover);
        feed.caps = config.blur.webcam_cap;
        let (tape, writer) = (feed.tape.clone(), recorder.clone());
        let deck = Deck::new(
            config.music.folder(),
            config.music.mode,
            config.music.volume,
            move |heard| tape.push_music(&heard),
            move |happened, at| writer.send(Command::Music(happened, at)),
        );
        feed.playlist.set_folder(config.music.green_room_folder());
        let curtain = feed.curtain.clone();
        deck.follow(move || 1.0 - curtain.level());
        let (tape, writer) = (feed.tape.clone(), recorder.clone());
        let green_deck = Deck::new(
            None,
            MusicMode::Playlist,
            config.music.volume,
            move |heard| tape.push_music(&heard),
            move |happened, at| writer.send(Command::Playlist(happened, at)),
        );
        let curtain = feed.curtain.clone();
        // The sound of an intro waits for its picture.
        green_deck.follow(move || match curtain.has_begun() {
            true => curtain.songs_level(),
            false => 0.0,
        });
        let (tape, writer) = (feed.tape.clone(), recorder.clone());
        let commercial_deck = Deck::new(
            None,
            MusicMode::Playlist,
            config.music.volume,
            move |heard| tape.push_music(&heard),
            |_, _| {},
        );
        let curtain = feed.curtain.clone();
        commercial_deck.follow(move || curtain.commercial_level());
        let deck_of_it = commercial_deck.clone();
        feed.curtain.on_commercial(move |spot| match spot {
            // Waits until the commercial can be seen.
            Spot::Coming(video, seconds) => deck_of_it.play_intro(video, seconds),
            Spot::On(video) => writer.send(Command::CommercialPlayed(video, Instant::now())),
        });
        let (curtain, playlist) = (feed.curtain.clone(), feed.playlist.clone());
        green_deck.use_list(move || green_songs(&playlist.songs(), curtain.video()));
        Ok(Self {
            keys: Bindings::new(&config.keys)?,
            selector: Selector::new(with_rooms(
                sources(&config).map_err(|error| error.to_string())?,
            )),
            config,
            feed,
            music: deck.playing(),
            deck,
            green_music: green_deck.playing(),
            songs_after: 0,
            green_deck,
            commercial_deck,
            on_air: None,
            last_device: 0,
            was_down: false,
            record_with_intro: None,
            playlist_box: None,
            commercial_box: None,
            live_box: None,
            live: None,
            video_box: None,
            sound: Sound::default(),
            voice: Voice::default(),
            recorder,
            commands: Some(commands),
            news: News::new(sender),
            inbox,
            viewer: None,
            gallery: None,
            tag_box: None,
            music_box: None,
            picture_box: None,
            placing: None,
            status: Status::Starting,
            source: 0,
            progress: None,
            meter: Meter::default(),
            voice_meter: None,
            is_live: false,
            moods: None,
            tags: Vec::new(),
            blur: Showing::default(),
            overlay: None,
            message: None,
        })
    }
}

/// Gives the devices the numbers after the two rooms. The first device is still what is on
/// when the app starts, so the dressing room goes to the end of the list.
fn with_rooms(sources: Vec<Source>) -> Vec<Source> {
    let mut sources: Vec<_> = sources
        .into_iter()
        .zip(GREEN_ROOM + 1..=9)
        .map(|(mut source, number)| {
            source.number = number;
            source
        })
        .collect();
    if !sources.is_empty() {
        sources.push(Source::dressing_room(DRESSING_ROOM));
    }
    sources
}

/// What plays in the Green Room. Without a playlist, that is the video's own sound.
fn green_songs(playlist: &[PathBuf], video: Option<PathBuf>) -> Vec<PathBuf> {
    match playlist.is_empty() {
        true => video
            .filter(|video| audio_tracks(video).is_ok_and(|count| count > 0))
            .into_iter()
            .collect(),
        false => playlist.to_vec(),
    }
}

/// The Green Room.
impl Studio {
    fn in_green_room(&self) -> bool {
        self.feed.curtain.is_down()
    }

    fn go_to(&mut self, number: u8) {
        let recording = self.recorder.is_busy();
        if number == GREEN_ROOM {
            return self.enter_green_room();
        }
        if !self.in_green_room() || recording && number == DRESSING_ROOM {
            // The recorder knows whether this is allowed right now.
            if !recording && self.selector.find(number) != Some(self.selector.current()) {
                self.go_off_air();
            }
            return self.recorder.send(Command::Choose(number));
        }
        if number == DRESSING_ROOM {
            self.feed.curtain.remove();
            return self.recorder.send(Command::Choose(number));
        }
        let Some(place) = self.selector.find(number) else {
            self.news.say(format!("There is no source {number}"));
            return;
        };
        if place != self.selector.current() {
            if recording {
                self.news.say(match self.recorder.progress().is_some() {
                    true => "Stop recording first, then switch sources",
                    false => "End the stream first, then switch sources",
                });
                return;
            }
            let source = &self.selector.all()[place];
            if source.video_device().is_err() {
                self.news.say(format!("{} is not connected", source.name));
                return;
            }
            self.recorder.send(Command::Choose(number));
        }
        if self.feed.latest_frame(place).is_none() {
            let name = &self.selector.all()[place].name;
            self.news.say(format!(
                "The curtain goes up as soon as {name} has a picture"
            ));
        }
        self.feed.curtain.raise(place);
    }

    /// Asks before anyone can see anything.
    fn ask_about_live(&mut self) {
        if let Some(live) = self.recorder.live() {
            self.live_box = Some(LiveBox::end(live.service));
            return;
        }
        if self.in_dressing_room() {
            return self.news.say("Go to your device or the Green Room first");
        }
        let log = touchstone_library::default_log_path().map(|path| EventLog::open(&path));
        let Some(Ok(log)) = log else { return };
        let services = touchstone_live::saved(&log).unwrap_or_default();
        if services.is_empty() {
            let words = "No service to stream to yet. In a terminal, run: touchstone streams add";
            return self.news.say(words);
        }
        let last = touchstone_live::last_used(&log).ok().flatten();
        self.live_box = Some(LiveBox::choose(services, last.as_deref()));
    }

    fn go_live(&self, service: Service) {
        self.news
            .say(format!("Getting the key for {}...", service.name));
        let (recorder, news) = (self.recorder.clone(), self.news.clone());
        // The password store may ask for its password first.
        thread::spawn(move || match System.find(&service.secret_name()) {
            Ok(Some(key)) => {
                news.say(format!("Connecting to {}...", service.name));
                // Without it the stream is just as good, so a problem with it stops nothing.
                let address = match service.has_audience() {
                    true => System.find(&service.audience_secret_name()),
                    false => Ok(None),
                };
                let address = address.ok().flatten();
                let address = address.and_then(|found| AudienceAddress::parse(found.reveal()).ok());
                recorder.send(Command::GoLive(service, key, address, Instant::now()));
            }
            Ok(None) => news.say(format!(
                "The key for {} is gone. Run: touchstone streams add",
                service.name
            )),
            Err(error) => news.say(format!("Not live: {error}")),
        });
    }

    fn live_box_key(&mut self, event: &KeyEvent) -> bool {
        let Some(live_box) = &mut self.live_box else {
            return false;
        };
        match live_box.on_key(event) {
            Answer::Nothing => return true,
            Answer::Never => {}
            Answer::End => self.recorder.send(Command::EndLive(Instant::now())),
            Answer::Go(service) => self.go_live(service),
        }
        self.live_box = None;
        true
    }

    fn go_off_air(&self) {
        self.feed.mic.off();
    }

    /// Your microphone only ever goes on with this.
    fn toggle_on_air(&self) {
        if self.in_green_room() {
            let words = "Your microphone stays off in the Green Room. Go to your device first";
            return self.news.say(words);
        }
        self.feed.mic.toggle(self.selector.current());
    }

    fn enter_green_room(&mut self) {
        let Some(device) = self.selector.all().get(self.last_device) else {
            return;
        };
        let video = self.feed.curtain.video();
        if video.is_none_or(|video| !video.is_file()) {
            let folder = self.config.folders.green_room().unwrap_or_default();
            let first = videos(&folder).ok().and_then(|all| all.into_iter().next());
            if first.is_none() {
                self.news.say(format!(
                    "No video for the Green Room yet. Put one in {}",
                    folder.display()
                ));
            }
            self.feed.curtain.set_video(first);
        }
        self.go_off_air();
        // Coming back from a break needs no welcome.
        let is_break = self.recorder.is_busy();
        let is_new = !self.in_green_room() && self.feed.curtain.level() == 0.0;
        let with_intro = is_new && self.begin_green_room(!is_break);
        if self.in_dressing_room() {
            self.recorder.send(Command::Choose(device.number));
            self.feed.curtain.lower(true);
        } else {
            self.feed.curtain.lower(false);
        }
        if !with_intro {
            self.play_green_music();
        }
    }

    /// Starts the video, with its intro if it has one. Returns whether it does.
    fn begin_green_room(&self, with_intro: bool) -> bool {
        let video = self.feed.curtain.video().filter(|_| with_intro);
        let intro = video
            .as_deref()
            .and_then(|video| Some((intro_of(video)?, video)));
        self.feed
            .curtain
            .begin(intro.as_ref().map(|(intro, _)| intro.clone()));
        let (opening, seconds) = match (intro, self.opening()) {
            // The songs start when it fades into the video.
            (Some((intro, video)), _) => {
                let seconds = intro_seconds(&intro, video);
                (intro, seconds)
            }
            (None, Some(opening)) if with_intro => opening,
            _ => return false,
        };
        self.green_deck.play_intro(opening, seconds);
        true
    }

    /// The video itself, if its beginning should be heard before the songs, and for how long.
    fn opening(&self) -> Option<(PathBuf, f64)> {
        let has_songs = || !self.feed.playlist.songs().is_empty();
        let video = self.feed.curtain.video()?;
        let seconds = f64::from(self.feed.playlist.start_after(&video));
        (seconds > 0.0 && intro_of(&video).is_none() && has_songs()).then_some((video, seconds))
    }

    /// Lets the songs start a second earlier or later, from the next time on.
    fn move_songs(&mut self, later: bool) {
        let Some(video) = self.feed.curtain.video() else {
            return;
        };
        if intro_of(&video).is_some() {
            self.news
                .say("This video has an intro. The songs start when it ends");
            return;
        }
        let playlist = &self.feed.playlist;
        let before = playlist.start_after(&video);
        playlist.set_start(
            &video,
            match later {
                true => before + 1,
                false => before.saturating_sub(1),
            },
        );
        let after = playlist.start_after(&video);
        if after != before {
            self.recorder.send(Command::GreenRoom(video, after));
        }
    }

    /// Viewers should see the intro from its beginning, so it starts again.
    fn record_with_intro(&mut self) -> bool {
        let video = self.feed.curtain.video();
        let has_intro = video.is_some_and(|video| intro_of(&video).is_some());
        let has_intro = has_intro || self.opening().is_some();
        // Nor should those who watch live see it twice.
        let can = self.in_green_room() && has_intro && !self.recorder.is_busy();
        if can && self.record_with_intro.is_none() {
            self.begin_green_room(true);
            self.feed.curtain.hold();
            self.record_with_intro = Some(None);
        }
        can
    }

    /// Starts from the top, unless it is playing.
    fn play_green_music(&self) {
        let songs = green_songs(&self.feed.playlist.songs(), self.feed.curtain.video());
        let playing = self.green_deck.playing().song;
        match songs.first() {
            _ if self.is_intro(playing.as_deref()) => {}
            Some(first) if playing.is_none_or(|song| !songs.contains(&song)) => {
                self.green_deck.play(first.clone());
            }
            Some(_) => {}
            None => self.green_deck.stop(),
        }
    }

    /// Whether this is the sound of the intro, or the silence while it plays.
    fn is_intro(&self, playing: Option<&Path>) -> bool {
        let intro = self.feed.curtain.video().and_then(|video| intro_of(&video));
        let opening = self.opening().map(|(video, _)| video);
        playing.is_some_and(|playing| intro.or(opening).as_deref() == Some(playing))
    }

    fn say_not_green(&self) {
        self.news.say(format!(
            "That is for the Green Room. Ctrl+{GREEN_ROOM} takes you there"
        ));
    }

    fn edit_playlist(&mut self) {
        let playlist = &self.feed.playlist;
        let list = PlaylistBox::open(playlist.songs(), playlist.all());
        match list.is_empty() {
            true => {
                let folder = self.config.music.green_room_folder().unwrap_or_default();
                self.news.say(format!(
                    "No songs yet. Put music you have the rights to use in {}",
                    folder.display()
                ));
            }
            false => self.playlist_box = Some(list),
        }
    }

    fn edit_commercials(&mut self) {
        let folder = self.config.folders.commercials().unwrap_or_default();
        let curtain = &self.feed.curtain;
        let list = CommercialBox::open(
            curtain.commercials(),
            videos(&folder).unwrap_or_default(),
            curtain.commercials_every().as_secs(),
        );
        match list.is_empty() {
            true => self
                .news
                .say(format!("Put short videos in {}", folder.display())),
            false => self.commercial_box = Some(list),
        }
    }

    fn choose_green_video(&mut self) {
        let folder = self.config.folders.green_room().unwrap_or_default();
        match videos(&folder) {
            Ok(all) if !all.is_empty() => {
                let all = PictureBox::open(all).called("Choose what the Green Room shows");
                self.video_box = Some(all);
            }
            _ => self
                .news
                .say(format!("Put a video in {}", folder.display())),
        }
    }

    /// Returns whether the key was for one of the Green Room's lists.
    fn green_box_key(&mut self, event: &KeyEvent) -> bool {
        if let Some(list) = &mut self.playlist_box {
            match list.on_key(event) {
                Edited::Nothing => {}
                Edited::Changed => {
                    let (songs, skipped) = (list.chosen().to_vec(), list.skipped().to_vec());
                    self.feed.playlist.set(songs.clone(), skipped.clone());
                    self.recorder.send(Command::PlaylistChanged(songs, skipped));
                }
                Edited::Done => {
                    self.playlist_box = None;
                    if self.in_green_room() {
                        self.play_green_music();
                    }
                }
            }
            return true;
        }
        if let Some(list) = &mut self.commercial_box {
            let change = list.on_key(event, &self.keys.commercials);
            self.feed.curtain.set_commercials(list.added().to_vec());
            match change {
                Change::Nothing => {}
                Change::Added(video) => self.recorder.send(Command::CommercialAdded(video)),
                Change::Removed(video) => self.recorder.send(Command::CommercialRemoved(video)),
                Change::Every(seconds) => {
                    let every = Duration::from_secs(seconds);
                    self.feed.curtain.set_commercials_every(every);
                    self.recorder.send(Command::CommercialsEvery(seconds));
                }
                Change::Done => self.commercial_box = None,
            }
            return true;
        }
        let Some(list) = &mut self.video_box else {
            return false;
        };
        match list.on_key(event) {
            Picked::Waiting => return true,
            Picked::Cancelled => {}
            Picked::Picture(video) => {
                self.feed.curtain.set_video(Some(video.clone()));
                let songs_after = self.feed.playlist.start_after(&video);
                self.recorder.send(Command::GreenRoom(video, songs_after));
                let is_recording = self.recorder.progress().is_some();
                if self.in_green_room() && !self.begin_green_room(!is_recording) {
                    self.play_green_music();
                }
            }
        }
        self.video_box = None;
        true
    }
}

impl Studio {
    fn in_dressing_room(&self) -> bool {
        let source = self.selector.source();
        source.is_some_and(|source| source.is_dressing_room())
    }

    /// The character, if it can be seen now.
    fn on_stage(&self) -> Option<Actor> {
        let on_screen = || self.feed.overlay.showing().is_some_and(|on| on.is_moving);
        self.feed
            .cast
            .actor()
            .filter(|_| self.in_dressing_room() || on_screen())
    }

    fn all_characters(&self) -> Vec<PathBuf> {
        let folder = self.config.folders.characters();
        let found = folder.map(|folder| characters(&folder));
        found.and_then(Result::ok).unwrap_or_default()
    }

    /// Someone should be there when you walk in.
    fn enter_dressing_room(&mut self) {
        if self.feed.cast.is_calling() {
            return;
        }
        match self.feed.cast.actor() {
            Some(actor) => self.feed.dress(actor.name(), actor.moving()),
            None => {
                let last = self.feed.cast.last().filter(|folder| folder.is_dir());
                match last.or_else(|| self.all_characters().into_iter().next()) {
                    Some(folder) => self.feed.cast.call(&folder, &self.news),
                    None => self.say_no_characters(),
                }
            }
        }
    }

    fn say_no_characters(&self) {
        let folder = self.config.folders.characters().unwrap_or_default();
        self.news.say(format!(
            "No characters yet. Each one is a folder of clips in {}",
            folder.display()
        ));
    }

    fn change_character(&mut self) {
        let mut all = self.all_characters();
        match all.len() {
            0 => self.say_no_characters(),
            // Reads it again, in case its clips have changed.
            1 => self.feed.cast.call(&all.remove(0), &self.news),
            _ => self.picture_box = Some(PictureBox::open(all)),
        }
    }

    /// Puts a character that is ready where it was wanted.
    fn welcome(&mut self, actor: &Actor) {
        self.recorder
            .send(Command::Character(actor.name().to_string()));
        let on_screen = self.feed.overlay.showing().is_some_and(|on| on.is_moving);
        if self.in_dressing_room() {
            self.feed.dress(actor.name(), actor.moving());
            if on_screen {
                self.feed.overlay.show_moving(actor.name(), actor.moving());
            }
        } else {
            let placed = self.feed.overlay.show_moving(actor.name(), actor.moving());
            self.overlay_is_on(placed);
        }
    }

    fn set_mood(&mut self, number: usize) {
        let Some(actor) = self.on_stage() else {
            let sources = self.selector.all();
            let source = sources.iter().find(|s| usize::from(s.number) == number);
            self.news.say(match source {
                _ if number == usize::from(GREEN_ROOM) => {
                    format!("Ctrl+{number} takes you to the Green Room")
                }
                Some(source) => format!("Ctrl+{number} switches to {}", source.name),
                None => "Numbers change your character's mood, once one is on".into(),
            });
            return;
        };
        if !actor.set_mood(number - 1) {
            let count = actor.moods().count();
            self.news.say(format!("{} has {count} moods", actor.name()));
            return;
        }
        let mood = actor.moods().nth(number - 1).unwrap_or_default();
        let mood = Command::Mood(actor.name().into(), mood.into(), Instant::now());
        self.recorder.send(mood);
    }

    fn step_voice_volume(&mut self, louder: bool) {
        if let Some(volume) = self.sound.volumes.step(YOURS, louder) {
            let changed = Command::Volume(YOURS.into(), volume, Instant::now());
            self.recorder.send(changed);
        }
    }
}

impl Studio {
    fn open_tag_box(&mut self, target: Target, tags: &[String], tx: &mut Tx) {
        self.tag_box = Some(TagBox::open(target, tags, tx));
    }

    fn close_tag_box(&mut self, save: bool, tx: &mut Tx) {
        tx.instant();
        tx.blur();
        let Some(tag_box) = self.tag_box.take().filter(|_| save) else {
            return;
        };
        let tags = tag_box.tags();
        if let Some(viewer) = &mut self.viewer {
            viewer.set_tags(&tag_box.target, &tags);
        }
        self.recorder.send(Command::Tag(tag_box.target, tags));
    }
}

impl Studio {
    /// Asks which song to use. Shared by the live view and the clip viewer.
    fn open_music_box(&mut self) {
        let Some(folder) = self.config.music.folder() else {
            self.news.say("Could not find your Music folder");
            return;
        };
        let volume = self.deck.playing().volume;
        let clip_ms = self.viewer.as_ref().map(|viewer| viewer.clip_ms());
        let short = clip_ms.and_then(|ms| self.config.music.short_folder_for(ms));
        if let Some(short) = short {
            match MusicBox::open(&short, volume, &self.news) {
                Ok(Some(music_box)) => {
                    self.music_box = Some(music_box.called("short music"));
                    return;
                }
                Ok(None) => self.news.say(format!(
                    "No short music yet, so this is all of it. Short pieces go in {}",
                    short.display()
                )),
                Err(error) => self.news.say(format!("{}: {error}", short.display())),
            }
        }
        match MusicBox::open(&folder, volume, &self.news) {
            Ok(Some(music_box)) => self.music_box = Some(music_box),
            Ok(None) => self.news.say(format!(
                "No songs yet. Put music you have the rights to use in {}",
                folder.display()
            )),
            Err(error) => self.news.say(format!("{}: {error}", folder.display())),
        }
    }

    fn choose_song(&mut self, event: &KeyEvent) {
        let Some(music_box) = &mut self.music_box else {
            return;
        };
        let song = match music_box.on_key(event) {
            Choice::Waiting => return,
            Choice::Cancelled => None,
            Choice::Song(song) => Some(song),
        };
        self.music_box = None;
        match (song, &mut self.viewer) {
            (None, _) => {}
            (Some(song), Some(viewer)) => {
                let volume = self.config.music.volume;
                viewer.use_song(song, volume, &self.recorder, &self.news);
            }
            (Some(song), None) => self.deck.play(song),
        }
    }
}

impl Studio {
    /// Takes the overlay off, or puts one on. With only one there is nothing to ask.
    fn toggle_overlay(&mut self) {
        if self.feed.overlay.showing().is_some() {
            self.feed.overlay.hide();
            self.recorder.send(Command::OverlayHidden(Instant::now()));
            return;
        }
        let Some(folder) = self.config.folders.overlays() else {
            self.news.say("Could not find your Pictures folder");
            return;
        };
        let found = match pictures(&folder) {
            Ok(found) => found,
            Err(error) => {
                self.news.say(format!("{}: {error}", folder.display()));
                return;
            }
        };
        let mut all = self.all_characters();
        all.extend(found);
        match all.len() {
            0 => self.news.say(format!(
                "No overlays yet. Put PNG or SVG pictures in {}",
                folder.display()
            )),
            1 => self.show_overlay(&all[0]),
            _ => self.picture_box = Some(PictureBox::open(all)),
        }
    }

    /// The first time, it still needs to be put in its place.
    fn show_overlay(&mut self, picture: &Path) {
        if picture.is_dir() {
            let name = touchstone_overlay::name(picture);
            match self.feed.cast.actor().filter(|actor| actor.name() == name) {
                Some(actor) => self.welcome(&actor),
                None => self.feed.cast.call(picture, &self.news),
            }
            return;
        }
        let overlay = &self.feed.overlay;
        match overlay.show(picture) {
            Err(error) => {
                let name = touchstone_overlay::name(picture);
                self.news.say(format!("Cannot use {name}: {error}"));
            }
            Ok(placed_before) => self.overlay_is_on(placed_before),
        }
    }

    fn overlay_is_on(&mut self, placed_before: bool) {
        if let Some(showing) = self.feed.overlay.showing() {
            let shown = Command::Overlay("shown", showing, Instant::now());
            self.recorder.send(shown);
        }
        if !placed_before {
            self.placing = Some(Placing::start(None));
        }
    }

    fn move_overlay(&mut self) {
        match self.feed.overlay.showing() {
            Some(showing) => self.placing = Some(Placing::start(Some(showing.placement))),
            None => self.toggle_overlay(),
        }
    }

    /// Returns whether the key was for placing the overlay.
    fn place_overlay(&mut self, event: &KeyEvent, repeated: bool) -> bool {
        let Some(placing) = &self.placing else {
            return false;
        };
        match placing.on_key(event, repeated, &self.feed.overlay) {
            Placed::Moving => return true,
            Placed::Unused => return false,
            Placed::Kept(showing) => {
                let placed = Command::Overlay("placed", showing, Instant::now());
                self.recorder.send(placed);
            }
            Placed::Removed => self.recorder.send(Command::OverlayHidden(Instant::now())),
            Placed::Cancelled => {}
        }
        self.placing = None;
        true
    }
}

impl Studio {
    fn step_source_volume(&mut self, louder: bool) {
        let Some(source) = self.selector.source() else {
            return;
        };
        if source.is_dressing_room() {
            return self.step_voice_volume(louder);
        }
        if let Some(volume) = self.sound.volumes.step(&source.name, louder) {
            let changed = Command::Volume(source.name, volume, Instant::now());
            self.recorder.send(changed);
        }
    }
}

fn setup(studio: &mut Studio, waker: Waker) {
    studio.news.set_waker(waker.clone());
    let config = studio.config.clone();
    let selector = studio.selector.clone();
    studio.feed.start(selector.clone(), waker);
    if let Some(commands) = studio.commands.take() {
        let (feed, sound) = (studio.feed.clone(), studio.sound.clone());
        sound.start(selector.clone(), feed.clone(), studio.news.clone());
        studio.voice.start(
            &config.voice.device,
            selector.clone(),
            feed.clone(),
            sound.volumes.clone(),
            studio.news.clone(),
        );
        let news = studio.news.clone();
        studio
            .recorder
            .start(config, commands, selector, feed, sound, news);
    }
}

/// Picks up changes from the background threads. Returns whether to redraw.
fn poll(studio: &mut Studio, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;

    let status = studio.feed.status();
    if status != studio.status {
        studio.status = status;
        changed = true;
    }
    if studio.source != studio.selector.current() {
        studio.source = studio.selector.current();
        let on = studio.selector.source();
        if on.is_some_and(|source| !source.is_dressing_room()) {
            studio.last_device = studio.source;
        }
        if studio.in_dressing_room() {
            studio.placing = None;
            studio.enter_dressing_room();
        }
        changed = true;
    }
    let down = studio.in_green_room();
    if let Some(begun) = &mut studio.record_with_intro {
        match begun {
            _ if !down => {
                studio.record_with_intro = None;
                studio.feed.curtain.go_on();
            }
            // By now the first picture has reached the feed, which is where recordings start.
            None if studio.feed.curtain.is_ready() => {
                *begun = Some(Instant::now());
                let at = Instant::now() + Duration::from_millis(100);
                let recorder = studio.recorder.clone();
                thread::spawn(move || {
                    thread::sleep(at.saturating_duration_since(Instant::now()));
                    recorder.send(Command::ToggleRecording(Instant::now()));
                });
            }
            // If it cannot record, the show goes on without it.
            Some(begun)
                if studio.recorder.progress().is_some()
                    || begun.elapsed() > Duration::from_secs(3) =>
            {
                studio.record_with_intro = None;
                studio.feed.curtain.go_on();
            }
            _ => {}
        }
    }
    if down != studio.was_down {
        studio.was_down = down;
        studio.recorder.send(Command::Curtain(down, Instant::now()));
        changed = true;
    }
    if !down && studio.feed.curtain.level() == 0.0 && studio.green_deck.playing().song.is_some() {
        studio.green_deck.stop();
        studio.commercial_deck.stop();
    }
    let video = studio.feed.curtain.video().filter(|_| down);
    let songs_after = video.map_or(0, |video| studio.feed.playlist.start_after(&video));
    if songs_after != studio.songs_after {
        studio.songs_after = songs_after;
        changed = true;
    }
    let on_air = studio.feed.curtain.on_air();
    if on_air != studio.on_air {
        studio.on_air = on_air;
        changed = true;
    }
    let green_music = studio.green_deck.playing();
    if green_music != studio.green_music {
        studio.green_music = green_music;
        changed = true;
    }
    if let Some(actor) = studio.feed.cast.take_arrival() {
        studio.welcome(&actor);
        changed = true;
    }
    let on_stage = studio.on_stage().is_some();
    if studio.feed.cast.wait(on_stage) {
        studio.feed.undress();
    }
    let stream = studio.recorder.live().map(|live| {
        let words = describe_live(&live, Instant::now());
        (live.phase, words)
    });
    if stream != studio.live {
        studio.live = stream;
        changed = true;
    }
    let live = studio.feed.is_on_air(studio.selector.current());
    if live != studio.is_live {
        studio.is_live = live;
        studio.recorder.send(Command::Mic(live, Instant::now()));
        changed = true;
    }
    let voice_meter = studio.voice.heard().map(|heard| Meter {
        label: describe_voice(studio, &heard.name),
        step: (heard.level * METER_STEPS).round() as u32,
    });
    if voice_meter != studio.voice_meter {
        studio.voice_meter = voice_meter;
        changed = true;
    }
    let moods = studio.on_stage().map(|actor| describe_moods(&actor));
    if moods != studio.moods {
        studio.moods = moods;
        changed = true;
    }
    let progress = studio.recorder.progress();
    let progress = progress.map(|p| {
        let behind = studio.feed.tape.behind();
        describe_progress(&p, Instant::now()) + &describe_behind(behind)
    });
    if progress != studio.progress {
        studio.progress = progress;
        changed = true;
    }
    if let Some(ready) = studio.recorder.take_article()
        && let Some(viewer) = &mut studio.viewer
    {
        viewer.close();
        match Gallery::open(Some(&ready.name), &studio.news) {
            Ok(Some(mut gallery)) => {
                (studio.viewer, studio.tag_box, studio.music_box) = (None, None, None);
                if ready.is_new {
                    gallery.ask_kind(tx);
                }
                studio.gallery = Some(gallery);
            }
            Ok(None) => {}
            Err(error) => studio.news.say(format!("Cannot open the gallery: {error}")),
        }
        if studio.gallery.is_none() {
            studio.viewer = None;
            studio.show_live(true);
        }
        changed = true;
    }
    if let Some(viewer) = &mut studio.viewer {
        changed |= viewer.poll();
    }
    if let Some(gallery) = &mut studio.gallery {
        changed |= gallery.poll(now, &studio.news);
    }
    let tags = studio.recorder.tags();
    if tags != studio.tags {
        studio.tags = tags;
        changed = true;
    }
    let music = studio.deck.playing();
    if music != studio.music {
        studio.music = music;
        changed = true;
    }
    let blur = studio.feed.cover.showing();
    if blur != studio.blur {
        studio.blur = blur;
        changed = true;
    }
    let overlay = studio.feed.overlay.showing();
    if overlay != studio.overlay {
        studio.overlay = overlay;
        changed = true;
    }
    if let Some(music_box) = &mut studio.music_box {
        changed |= music_box.poll();
    }
    let meter = Meter {
        label: describe_sound(studio),
        step: (studio.sound.level() * METER_STEPS).round() as u32,
    };
    if meter != studio.meter {
        studio.meter = meter;
        changed = true;
    }

    if let Some(text) = studio.inbox.try_iter().last() {
        studio.message = Some(Message {
            text,
            shown_at: now,
        });
        changed = true;
    } else if let Some(message) = &studio.message
        && now - message.shown_at >= MESSAGE_SECONDS
    {
        studio.message = None;
        changed = true;
    }
    changed
}

/// Returns whether the key was used.
fn on_key(studio: &mut Studio, event: &KeyEvent, tx: &mut Tx) -> bool {
    // Keys act at once. A fade between screens would only get in the way.
    tx.instant();
    if studio.tag_box.is_some() {
        return false;
    }
    if studio.music_box.is_some() {
        studio.choose_song(event);
        return true;
    }
    if studio.live_box_key(event) || studio.green_box_key(event) {
        return true;
    }
    if let Some(picture_box) = &mut studio.picture_box {
        match picture_box.on_key(event) {
            Picked::Waiting => return true,
            Picked::Cancelled => studio.picture_box = None,
            Picked::Picture(picture) => {
                studio.picture_box = None;
                match studio.in_dressing_room() {
                    true => studio.feed.cast.call(&picture, &studio.news),
                    false => studio.show_overlay(&picture),
                }
            }
        }
        return true;
    }
    if let Some(viewer) = &mut studio.viewer {
        let keys = &studio.keys;
        let music_key = [
            (&keys.music, viewer::Key::Music),
            (&keys.softer, viewer::Key::Softer),
            (&keys.louder, viewer::Key::Louder),
        ]
        .into_iter()
        .find(|(chord, _)| chord.matches(event));
        let used = match music_key {
            Some((_, key)) => {
                viewer.press(key, &studio.recorder, &studio.news);
                true
            }
            None => viewer.on_key(event, &studio.recorder, &studio.news),
        };
        if viewer.take_music_request() {
            studio.open_music_box();
            return used;
        }
        if let Some((target, tags)) = viewer.take_tag_request() {
            studio.open_tag_box(target, &tags, tx);
            return used;
        }
        if viewer.is_closed() {
            studio.viewer = None;
            studio.show_live(true);
        }
        return used;
    }
    if let Some(gallery) = &mut studio.gallery {
        let used = gallery.on_key(event, tx, &studio.news);
        if gallery.is_closed() {
            studio.gallery = None;
            studio.show_live(true);
        }
        return used;
    }
    if studio.place_overlay(event, tx.key_repeat()) {
        return true;
    }
    let is = |chord: &Chord| chord.matches(event);
    let number = |before: &str| {
        (1..=9).find(|n: &u8| Chord::parse(&format!("{before}{n}")).is_ok_and(|c| is(&c)))
    };
    // Also while an overlay is moved, since that may be the character.
    if let Some(number) = number("") {
        if !tx.key_repeat() {
            studio.set_mood(number.into());
        }
        return true;
    }
    // Capturing goes on while an overlay is moved. The rest can wait.
    let keys = &studio.keys;
    let capturing = [
        &keys.record,
        &keys.clip,
        &keys.screenshot,
        &keys.clean_screenshot,
    ];
    let blurring = keys.blur.iter().map(|(chord, _)| chord);
    if studio.placing.is_some() && !capturing.into_iter().chain(blurring).any(is) {
        return true;
    }
    if let Some(number) = number("ctrl+") {
        if !tx.key_repeat() {
            studio.go_to(number);
        }
        return true;
    }
    if studio.in_dressing_room() {
        let keys = &studio.keys;
        let no_picture = [
            &keys.record,
            &keys.clip,
            &keys.screenshot,
            &keys.clean_screenshot,
        ];
        if no_picture.into_iter().any(is) {
            let news = "Recording is off in the dressing room. Ctrl and a number takes you out";
            studio.news.say(news);
            return true;
        }
        if is(&studio.keys.overlay) {
            if !tx.key_repeat() {
                studio.change_character();
            }
            return true;
        }
        let mut blurs = studio.keys.blur.iter().map(|(chord, _)| chord);
        // Nobody would see that these did something.
        if is(&studio.keys.overlay_place) || blurs.any(|chord| chord.matches_tx(event, tx)) {
            return true;
        }
    }
    // Follows the keyboard's own layout, since the numbers are not always in the same place.
    let mut blurs = studio.keys.blur.iter();
    if let Some((_, part)) = blurs.find(|(chord, _)| chord.matches_tx(event, tx)) {
        if !tx.key_repeat() {
            let showing = studio.feed.cover.toggle(*part);
            studio
                .recorder
                .send(Command::Cover(showing, Instant::now()));
        }
        return true;
    }
    if is(&studio.keys.tags) {
        let tags = studio.recorder.tags();
        studio.open_tag_box(Target::Live, &tags, tx);
        return true;
    }
    let green = studio.in_green_room();
    let later = is(&studio.keys.songs_later);
    if green && (later || is(&studio.keys.songs_earlier)) {
        // Holding it down goes on.
        studio.move_songs(later);
        return true;
    }
    let action: fn(&mut Studio) = if green && is(&studio.keys.music) || is(&studio.keys.playlist) {
        |studio| match studio.in_green_room() {
            true => studio.edit_playlist(),
            false => studio.say_not_green(),
        }
    } else if is(&studio.keys.green_room_video) {
        |studio| match studio.in_green_room() {
            true => studio.choose_green_video(),
            false => studio.say_not_green(),
        }
    } else if is(&studio.keys.commercials) {
        |studio| match studio.in_green_room() {
            true => studio.edit_commercials(),
            false => studio.say_not_green(),
        }
    } else if green && is(&studio.keys.next_song) {
        |studio| studio.green_deck.next()
    } else if green && is(&studio.keys.softer) {
        |studio| studio.green_deck.step_volume(false)
    } else if green && is(&studio.keys.louder) {
        |studio| studio.green_deck.step_volume(true)
    } else if green && is(&studio.keys.music_mode) {
        |studio| {
            studio
                .news
                .say("The playlist always plays in order, and then again")
        }
    } else if is(&studio.keys.record) {
        |studio| {
            if !studio.record_with_intro() {
                studio
                    .recorder
                    .send(Command::ToggleRecording(Instant::now()));
            }
        }
    } else if is(&studio.keys.clip) {
        |studio| studio.recorder.send(Command::ToggleClip(Instant::now()))
    } else if is(&studio.keys.screenshot) {
        |studio| {
            let folder = studio.config.folders.screenshots();
            let frame = studio.feed.latest_frame(studio.selector.current());
            screenshot::take(folder, frame, Look::AsSeen, &studio.recorder, &studio.news);
        }
    } else if is(&studio.keys.clean_screenshot) {
        take_clean_screenshot
    } else if is(&studio.keys.go_live) {
        |studio| studio.ask_about_live()
    } else if is(&studio.keys.on_air) {
        |studio| studio.toggle_on_air()
    } else if is(&studio.keys.listen) {
        |studio| {
            let on = studio.sound.toggle_listening();
            studio.news.say(match on {
                true => "Listening. Use headphones with a microphone, or it may squeal",
                false => "Not listening",
            });
        }
    } else if is(&studio.keys.music) {
        |studio| match studio.deck.playing().song {
            Some(_) => studio.deck.stop(),
            None => studio.open_music_box(),
        }
    } else if is(&studio.keys.music_mode) {
        |studio| studio.deck.next_mode()
    } else if is(&studio.keys.next_song) {
        |studio| studio.deck.next()
    } else if is(&studio.keys.softer) {
        |studio| studio.deck.step_volume(false)
    } else if is(&studio.keys.louder) {
        |studio| studio.deck.step_volume(true)
    } else if is(&studio.keys.game_softer) {
        |studio| studio.step_source_volume(false)
    } else if is(&studio.keys.game_louder) {
        |studio| studio.step_source_volume(true)
    } else if is(&studio.keys.voice_softer) {
        |studio| studio.step_voice_volume(false)
    } else if is(&studio.keys.voice_louder) {
        |studio| studio.step_voice_volume(true)
    } else if is(&studio.keys.overlay) {
        Studio::toggle_overlay
    } else if is(&studio.keys.overlay_place) {
        Studio::move_overlay
    } else if is(&studio.keys.viewer) {
        open_viewer
    } else if is(&studio.keys.gallery) {
        open_gallery
    } else {
        return false;
    };
    // Holding a key down counts once.
    if !tx.key_repeat() {
        action(studio);
    }
    true
}

impl Studio {
    /// Picture and sound make way for the clip viewer and the gallery.
    fn show_live(&self, on: bool) {
        self.sound.hush(!on);
        self.deck.hush(!on);
        self.green_deck.hush(!on);
        self.commercial_deck.hush(!on);
        self.feed.hide(!on);
    }

    /// Whether the live view can go away now. Says why not.
    fn can_leave_live(&self, to: &str) -> bool {
        let first = match (self.recorder.live().is_some(), self.progress.is_some()) {
            (true, _) => "End the stream",
            (_, true) => "Stop recording",
            _ => return true,
        };
        self.news.say(format!("{first} first, then open the {to}"));
        false
    }
}

fn take_clean_screenshot(studio: &mut Studio) {
    let Some(clean) = studio.feed.clean_frame(studio.selector.current()) else {
        let words = "No clean screenshot: the picture is covered, or there is none";
        return studio.news.say(words);
    };
    let look = match clean.uncovered {
        true => Look::Uncovered,
        false => Look::Clean,
    };
    let folder = studio.config.folders.screenshots();
    let frame = Some(clean.frame);
    screenshot::take(folder, frame, look, &studio.recorder, &studio.news);
}

fn open_gallery(studio: &mut Studio) {
    if !studio.can_leave_live("gallery") {
        return;
    }
    match Gallery::open(None, &studio.news) {
        Ok(Some(gallery)) => {
            studio.show_live(false);
            studio.gallery = Some(gallery);
        }
        Ok(None) => {
            let keys = &studio.config.keys;
            studio.news.say(format!(
                "There are no screenshots yet. {} takes one, and {} a clean one",
                keys.screenshot.to_uppercase(),
                keys.clean_screenshot.to_uppercase()
            ));
        }
        Err(error) => studio.news.say(format!("Cannot open the gallery: {error}")),
    }
}

fn open_viewer(studio: &mut Studio) {
    if !studio.can_leave_live("viewer") {
        return;
    }
    match ViewerScreen::open(&studio.recorder.sessions(), &studio.news) {
        Some(viewer) => {
            studio.show_live(false);
            studio.viewer = Some(viewer);
        }
        None => studio.news.say("There are no clips yet"),
    }
}

fn view(studio: &Studio, _: &mut Cx<Studio>) -> El {
    let theme = tok::theme(true);
    let message = studio.message.as_ref().map(|message| message.text.as_str());
    if let Some(viewer) = &studio.viewer {
        let (tag_box, music_box) = (studio.tag_box.as_ref(), studio.music_box.as_ref());
        return viewer.view(message, tag_box, music_box, &studio.config.keys);
    }
    if let Some(gallery) = &studio.gallery {
        return gallery.view(message);
    }
    let capturing = studio.recorder.progress().map(|progress| progress.kind);
    let status = match &studio.progress {
        Some(progress) => line(progress.clone(), Color::srgb_u8(255, 90, 82)),
        None => line(describe(&studio.status), theme.text),
    };
    let dressing = studio.in_dressing_room();
    let chosen = studio.selector.source();
    let on_webcam = chosen.is_some_and(|source| source.kind == touchstone_core::Kind::Webcam);
    let hint = match message {
        Some(message) => message.into(),
        None if dressing => describe_room_keys(&studio.config.keys),
        None => describe_keys(&studio.config.keys, capturing),
    };
    col()
        .w_full()
        .h_full()
        .fill(theme.bg)
        .child(
            el().key("preview")
                .label("Live preview")
                .w_full()
                // Without a height it would take the picture's, and push the text out.
                .h(0.0)
                .grow(1.0)
                .pixels_fit(&studio.feed.picture, SurfaceFit::Fit),
        )
        .child(
            col()
                .w_full()
                .padding(10.0)
                .gap(4.0)
                .child(source_bar(studio))
                .child(status)
                .children(studio.live.as_ref().map(live_row))
                .children(
                    (!dressing && !on_webcam)
                        .then(|| meter("meter", &studio.meter, theme.text_secondary)),
                )
                .child(mic_row(studio, on_webcam))
                .children(studio.moods.clone().map(|moods| line(moods, theme.text)))
                .child(line(tag_box::describe(&studio.tags), theme.text))
                .child(match studio.was_down {
                    true => green_section(studio),
                    false => line(
                        describe_music(&studio.music, &studio.config.keys),
                        theme.text_secondary,
                    ),
                })
                .children((!dressing).then(|| {
                    line(
                        placing::describe(studio.overlay.as_ref(), &studio.config.keys),
                        theme.text_secondary,
                    )
                }))
                .children((!dressing).then(|| {
                    line(
                        describe_blur(&studio.blur, &studio.config.keys),
                        if studio.blur.parts.is_empty() {
                            theme.text_secondary
                        } else {
                            Color::srgb_u8(255, 205, 60)
                        },
                    )
                }))
                .child(if let Some(tag_box) = &studio.tag_box {
                    tag_box.view()
                } else if let Some(music_box) = &studio.music_box {
                    music_box.view()
                } else if let Some(playlist_box) = &studio.playlist_box {
                    playlist_box.view()
                } else if let Some(live_box) = &studio.live_box {
                    live_box.view()
                } else if let Some(commercial_box) = &studio.commercial_box {
                    commercial_box.view()
                } else if let Some(video_box) = &studio.video_box {
                    video_box.view()
                } else if let Some(picture_box) = &studio.picture_box {
                    picture_box.view()
                } else if let Some(placing) = &studio.placing {
                    placing.view()
                } else {
                    line(hint, theme.text_secondary)
                }),
        )
}

/// The sign that says whether anyone can hear you, and how loud you are.
fn mic_row(studio: &Studio, on_webcam: bool) -> El {
    let theme = tok::theme(true);
    let key = studio.config.keys.on_air.to_uppercase();
    let on_air = studio.feed.is_on_air(studio.selector.current());
    let heard = match on_webcam {
        true => Some(&studio.meter),
        false => studio.voice_meter.as_ref(),
    };
    let row = row().gap(10.0).items_center().child(on_air_sign(on_air));
    match heard.filter(|_| on_air) {
        Some(heard) => row
            .child(meter("voice", heard, theme.text_secondary))
            .child(line(
                format!("     {key}: go off air"),
                theme.text_secondary,
            )),
        None if on_air => row.child(line("Opening your microphone...".into(), theme.text)),
        None if studio.was_down => row.child(line(
            "Your microphone stays off in the Green Room".into(),
            theme.text_secondary,
        )),
        None => row.child(line(
            format!("Your microphone is off      {key}: go on air"),
            theme.text_secondary,
        )),
    }
}

/// Such as `00:12  YouTube`.
fn describe_live(live: &recorder::LiveProgress, now: Instant) -> String {
    let seconds = now.saturating_duration_since(live.started).as_secs();
    let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
    let clock = match hours {
        0 => format!("{minutes:02}:{:02}", seconds % 60),
        _ => format!("{hours}:{minutes:02}:{:02}", seconds % 60),
    };
    match &live.phase {
        Phase::Live => {
            let speed = match live.kbps {
                0 => String::new(),
                kbps => format!("   {:.1} Mbit/s", f64::from(kbps) / 1000.0),
            };
            let trouble = match live.trouble {
                None => "",
                Some(recorder::Trouble::Connection) => "   your connection is too slow",
                Some(recorder::Trouble::Device) => "   your device paused, so the picture stays",
            };
            let viewers = match live.viewers {
                Viewers::Waiting => String::new(),
                Viewers::Unknown => "   viewers not known".into(),
                Viewers::Known(audience) => match audience.watching {
                    Some(count) => format!("   {count} watching"),
                    None => String::new(),
                },
            };
            format!("{}   {clock}{speed}{viewers}{trouble}", live.service)
        }
        Phase::Lost(reason) => format!("{}   {clock}   trying to get back: {reason}", live.service),
        Phase::Connecting | Phase::Refused(_) => live.service.clone(),
    }
}

/// Whether people are watching. Only red once the service has said that it takes the stream.
fn live_row((phase, words): &(Phase, String)) -> El {
    let theme = tok::theme(true);
    let sign = match phase {
        Phase::Live => sign("LIVE", Some(Color::srgb_u8(220, 38, 38))),
        Phase::Lost(_) => sign("NOT LIVE", None),
        Phase::Connecting | Phase::Refused(_) => sign("CONNECTING", None),
    };
    row()
        .gap(10.0)
        .items_center()
        .child(sign.key("live-sign").label("Stream"))
        .child(line(words.clone(), theme.text))
}

/// Lit up in a color, or only an outline.
fn sign(words: &str, lit: Option<Color>) -> El {
    let white = Color::srgb_u8(255, 255, 255);
    let sign = el().px(8.0).py(1.0).radius(4.0);
    let sign = match lit {
        Some(color) => sign.fill(color).border(1.0, color),
        None => sign.border(1.0, white),
    };
    sign.child(line(words.into(), white))
}

fn on_air_sign(on: bool) -> El {
    let sign = match on {
        true => sign("ON AIR", Some(Color::srgb_u8(220, 38, 38))),
        false => sign("OFF AIR", None),
    };
    sign.key("on-air").label("Microphone")
}

/// Every place and its number, with the one that is on lit up.
fn source_bar(studio: &Studio) -> El {
    let theme = tok::theme(true);
    let green = studio.was_down;
    let mut places: Vec<(u8, String, bool)> = Vec::new();
    for (place, source) in studio.selector.all().iter().enumerate() {
        let on = place == studio.source;
        // It is on, but only the curtain in front of it is seen.
        let name = match on && green {
            true => format!("[Green Room] {}", source.name),
            false => source.name.clone(),
        };
        places.push((source.number, name, on));
    }
    if !places.is_empty() {
        places.push((GREEN_ROOM, "Green Room".into(), green));
    }
    places.sort_by_key(|(number, _, _)| *number);
    let mut bar = row().w_full().gap(8.0);
    for (number, name, on) in places {
        let color = if on { theme.text } else { theme.text_secondary };
        let mut item = el()
            .key(format!("source-{number}"))
            .px(8.0)
            .py(3.0)
            .radius(5.0)
            .child(line(format!("Ctrl+{number}  {name}"), color));
        if on {
            item = item.fill(match green {
                true => green_color().alpha(0.22),
                false => theme.control_off,
            });
        }
        bar = bar.child(item);
    }
    bar
}

fn green_color() -> Color {
    Color::srgb_u8(90, 200, 120)
}

/// The Green Room's own music and video, set apart from the music for the game.
fn describe_commercials(studio: &Studio) -> String {
    let curtain = &studio.feed.curtain;
    match (&studio.on_air, curtain.commercials().len()) {
        (Some(video), _) => format!("{} is on now", touchstone_overlay::name(video)),
        (None, 0) => "none yet".into(),
        (None, count) => {
            let every = minutes(curtain.commercials_every().as_secs());
            format!("{count}, one every {every}")
        }
    }
}

fn green_section(studio: &Studio) -> El {
    let theme = tok::theme(true);
    let keys = &studio.config.keys;
    let key = |key: &str| key.to_uppercase();
    let video = studio.feed.curtain.video();
    let video = video.map_or("no video".into(), |video| touchstone_overlay::name(&video));
    let songs = studio.feed.playlist.songs();
    let start = match studio.feed.curtain.video() {
        Some(video) if intro_of(&video).is_some() => "songs start after the intro".into(),
        Some(_) => format!(
            "songs start after {} s      {} {}: change",
            studio.songs_after, keys.songs_earlier, keys.songs_later
        ),
        None => String::new(),
    };
    let playing = &studio.green_music;
    let song = match (&playing.song, songs.is_empty()) {
        (song, _) if studio.is_intro(song.as_deref()) => {
            "The video's own sound, then your songs".into()
        }
        (Some(_), true) => "No songs, so you hear the video".into(),
        (None, true) => "No songs yet".into(),
        (None, false) => "Playlist".into(),
        (Some(song), false) => {
            let place = songs.iter().position(|other| other == song);
            let place = place.map_or(String::new(), |n| {
                format!("{} of {}   ", n + 1, songs.len())
            });
            format!("Playlist: {place}{}", title(song))
        }
    };
    col()
        .key("green-room")
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(4.0)
        .radius(6.0)
        .fill(green_color().alpha(0.12))
        .child(line(
            format!(
                "GREEN ROOM   {video}      {}: change      {start}",
                key(&keys.green_room_video)
            ),
            green_color(),
        ))
        .child(line(
            format!(
                "{song}   {}%      {} {}: volume   {}: next song   {}: edit playlist",
                playing.volume,
                key(&keys.softer),
                key(&keys.louder),
                key(&keys.next_song),
                key(&keys.playlist)
            ),
            theme.text,
        ))
        .child(line(
            format!(
                "Commercials: {}      {}: add or change",
                describe_commercials(studio),
                key(&keys.commercials)
            ),
            theme.text,
        ))
}

fn meter(key: &str, meter: &Meter, color: Color) -> El {
    let filled = meter.step as f32 / METER_STEPS * METER_WIDTH;
    let bar = el()
        .key(key.to_string())
        .size(METER_WIDTH, 6.0)
        .radius(3.0)
        .fill(color.alpha(0.25))
        .child(
            el().absolute(0.0, 0.0)
                .size(filled, 6.0)
                .radius(3.0)
                .fill(Color::srgb_u8(90, 200, 120)),
        );
    row()
        .gap(10.0)
        .items_center()
        .child(bar)
        .child(line(meter.label.clone(), color))
}

pub fn line(content: String, color: Color) -> El {
    text(content).font(type_::BODY).color(color)
}

fn describe(status: &Status) -> String {
    match status {
        Status::Starting => "Starting camera...".into(),
        Status::DressingRoom => "Only your character is shown here. Recording is off".into(),
        Status::Live {
            device,
            width,
            height,
            code,
            fps,
        } => format!("{device}  |  {width}x{height} {code}  |  {fps:.0} fps"),
        Status::Failed(reason) => format!("Camera stopped: {reason}"),
    }
}

fn describe_keys(keys: &Keys, capturing: Option<Kind>) -> String {
    let (record, clip, idle) = match capturing {
        None => ("record", "clip", true),
        Some(Kind::Recording) => ("stop", "start or stop a clip", false),
        Some(Kind::Single) => ("record instead", "stop", false),
    };
    let mut hints = vec![
        (&keys.record, record),
        (&keys.clip, clip),
        (&keys.screenshot, "screenshot"),
        (&keys.listen, "listen"),
        (&keys.tags, "tags"),
        (&keys.music, "music"),
    ];
    if idle {
        hints.push((&keys.viewer, "view clips"));
        hints.push((&keys.gallery, "write"));
    }
    let hints: Vec<String> = hints
        .into_iter()
        .map(|(key, what)| format!("{}: {what}", key.to_uppercase()))
        .collect();
    hints.join("   ")
}

fn describe_room_keys(keys: &Keys) -> String {
    let key = |key: &str| key.to_uppercase();
    format!(
        "{}: change character   {}: music   {}: view clips",
        key(&keys.overlay),
        key(&keys.music),
        key(&keys.viewer)
    )
}

/// Such as `Robin: smile      1 idle   2 smile`.
fn describe_moods(actor: &Actor) -> String {
    let names: Vec<_> = actor.moods().collect();
    let now = names.get(actor.mood()).copied().unwrap_or_default();
    let numbered = names
        .iter()
        .zip(1..=9)
        .map(|(mood, n)| format!("{n} {mood}"));
    let talking = if actor.is_talking() { ", talking" } else { "" };
    let numbered = numbered.collect::<Vec<_>>().join("   ");
    format!("{}: {now}{talking}      {numbered}", actor.name())
}

fn describe_volume(volume: u8) -> String {
    match volume {
        0 => "muted".into(),
        volume => format!("{volume}%"),
    }
}

fn describe_voice(studio: &Studio, name: &str) -> String {
    let keys = &studio.config.keys;
    format!(
        "Your voice: {name}   {}      {} {}: volume",
        describe_volume(studio.sound.volumes.of(YOURS)),
        keys.voice_softer.to_uppercase(),
        keys.voice_louder.to_uppercase()
    )
}

/// Such as `Music: theme   25%   repeat`, with the keys that change it.
fn describe_music(music: &Playing, keys: &Keys) -> String {
    let (volume, mode) = (music.volume, music.mode.name());
    let key = |key: &str| key.to_uppercase();
    match &music.song {
        None => format!("Music off   {volume}%   {mode}"),
        Some(song) => format!(
            "Music: {}   {volume}%   {mode}      {} {}: volume   {}: next song   {}: mode",
            title(song),
            key(&keys.softer),
            key(&keys.louder),
            key(&keys.next_song),
            key(&keys.music_mode)
        ),
    }
}

/// Such as `Blurred: bottom, left`, with the keys that change it.
fn describe_blur(showing: &Showing, keys: &Keys) -> String {
    if showing.is_cap {
        let key = keys.blur_all.to_uppercase();
        return format!("The cap is on your webcam      {key}: take it off");
    }
    let now = match showing.parts.is_empty() {
        true => "Blur off".into(),
        false => {
            let names: Vec<_> = showing.parts.iter().map(|part| part.name()).collect();
            format!("Blurred: {}", names.join(", "))
        }
    };
    let all = [
        &keys.blur_top,
        &keys.blur_bottom,
        &keys.blur_right,
        &keys.blur_left,
        &keys.blur_all,
    ];
    let hints: Vec<_> = all
        .iter()
        .zip(Part::ALL)
        .map(|(key, part)| format!("{}: {}", key.to_uppercase(), part.name()))
        .collect();
    format!("{now}      {}", hints.join("   "))
}

/// Such as `Switch (listening)   50%      [ ]: volume`.
fn describe_sound(studio: &Studio) -> String {
    let (sound, keys) = (&studio.sound, &studio.config.keys);
    let Some((input, source)) = sound.input().zip(studio.selector.source()) else {
        return "No sound input".into();
    };
    let listening = match sound.is_listening() {
        true => " (listening)",
        false => "",
    };
    let volume = describe_volume(sound.volumes.of(&source.name));
    let (softer, louder) = (
        keys.game_softer.to_uppercase(),
        keys.game_louder.to_uppercase(),
    );
    format!(
        "{}{listening}   {volume}      {softer} {louder}: volume",
        input.name
    )
}

/// Empty as long as the recorder keeps up.
fn describe_behind(behind: Behind) -> String {
    let mut line = String::new();
    // A few always wait. Tens are enough to see where it is going.
    let waiting = behind.waiting / 10 * 10;
    if waiting >= 30 {
        line += &format!("  |  {waiting} pictures waiting");
    }
    if behind.lost > 0 {
        line += &format!("  |  {} pictures lost", behind.lost);
    }
    line
}

fn describe_progress(progress: &Progress, now: Instant) -> String {
    let clock = |since: Instant| {
        let seconds = now.saturating_duration_since(since).as_secs();
        let (hours, minutes) = (seconds / 3600, seconds / 60 % 60);
        match hours {
            0 => format!("{minutes:02}:{:02}", seconds % 60),
            _ => format!("{hours}:{minutes:02}:{:02}", seconds % 60),
        }
    };
    if progress.kind == Kind::Single {
        return format!("CLIP {}", clock(progress.started));
    }
    let mut line = format!("REC {}", clock(progress.started));
    if let Some(started) = progress.clip_started {
        line += &format!("  |  CLIP {} {}", progress.clips + 1, clock(started));
    } else if progress.clips > 0 {
        line += &format!("  |  clips marked: {}", progress.clips);
    }
    line
}

/// Pictures take megabytes and come and go all the time. Unless told otherwise, glibc keeps
/// the memory of many of them after they are gone.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
fn give_pictures_back() {
    const BIG: libc::c_int = 256 * 1024;
    // SAFETY: this only changes a setting of the allocator, before other threads start.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, BIG);
    }
}

fn main() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    give_pictures_back();
    let spec = AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Weekly Touchstone", (960.0, 810.0), Studio::new, view)
    };
    App::new(spec)
        .on_quit(|studio, _| {
            if let Some(gallery) = &mut studio.gallery {
                gallery.save(&studio.news);
            }
            studio.recorder.finish_live();
        })
        .run();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn preview_takes_the_space_above_the_status_line() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut window = Runtime::new(
            Studio::with(Config::default()).unwrap(),
            view,
            (960.0, 630.0),
            env,
        );
        window.frame(0.0);
        let [_, _, width, height] = window.presented("preview").unwrap().0;
        assert_eq!(width, 960.0);
        assert!(height > 410.0 && height < 630.0, "got {height}");
    }

    #[test]
    fn text_stays_visible_in_a_small_window() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let studio = Studio::with(Config::default()).unwrap();
        studio.feed.picture.set(16, 9, vec![255; 16 * 9 * 4]);
        let mut window = Runtime::new(studio, view, (960.0, 400.0), env);
        window.frame(0.0);
        let [_, _, _, height] = window.presented("preview").unwrap().0;
        assert!(height < 330.0, "got {height}");
    }

    #[test]
    fn progress_shows_the_recording_and_the_open_clip() {
        let started = Instant::now();
        let after = |seconds| started + std::time::Duration::from_secs(seconds);
        let mut progress = Progress {
            kind: Kind::Recording,
            started,
            clips: 2,
            clip_started: None,
        };
        let line = describe_progress(&progress, after(65));
        assert_eq!(line, "REC 01:05  |  clips marked: 2");
        progress.clip_started = Some(after(60));
        let line = describe_progress(&progress, after(3665));
        assert_eq!(line, "REC 1:01:05  |  CLIP 3 1:00:05");
        progress.kind = Kind::Single;
        assert_eq!(describe_progress(&progress, after(7)), "CLIP 00:07");
    }

    #[test]
    fn falling_behind_is_shown() {
        let line = |waiting, lost| {
            describe_behind(Behind {
                waiting,
                lost,
                filled: 0,
            })
        };
        assert_eq!(line(12, 0), "");
        assert_eq!(line(57, 0), "  |  50 pictures waiting");
        assert_eq!(
            line(180, 4),
            "  |  180 pictures waiting  |  4 pictures lost"
        );
    }

    #[test]
    fn keys_come_from_the_config() {
        let mut keys = Keys {
            record: "ctrl+shift+r".into(),
            ..Keys::default()
        };
        assert!(Bindings::new(&keys).is_ok());
        let hints = describe_keys(&keys, Some(Kind::Recording));
        assert_eq!(
            hints,
            "CTRL+SHIFT+R: stop   C: start or stop a clip   S: screenshot   M: listen   T: tags   B: music"
        );

        keys.clip = "ctrl+nonsense".into();
        let problem = Bindings::new(&keys).err().unwrap();
        assert!(
            problem.starts_with("keys: clip = \"ctrl+nonsense\""),
            "{problem}"
        );
    }

    #[test]
    fn shifted_numbers_blur_instead_of_switching_sources() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let studio = Studio::with(Config::default()).unwrap();
        let keys = &studio.keys;
        for (chord, _) in &keys.blur {
            assert!(chord.has(rune::ChordMod::Shift));
        }
        let cover = studio.feed.cover.clone();
        let mut window = Runtime::new(studio, view, (960.0, 790.0), env);
        window.frame(0.0);
        cover.toggle(Part::Bottom);
        cover.toggle(Part::Everything);
        let line = describe_blur(&cover.showing(), &Keys::default());
        assert!(
            line.starts_with("Blurred: bottom, everything      SHIFT+5: top"),
            "{line}"
        );
    }

    #[test]
    fn a_failure_says_why() {
        let status = Status::Failed("No video device found".into());
        assert_eq!(describe(&status), "Camera stopped: No video device found");
    }
}
