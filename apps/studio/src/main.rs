//! The Weekly Touchstone window: a live preview with keys to capture it.

mod clip_sound;
mod clips;
mod feed;
mod level;
mod music_box;
mod news;
mod placing;
mod recorder;
mod screenshot;
mod selector;
mod sound;
mod tag_box;
mod viewer;
mod viewer_screen;

use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;

use feed::{Feed, Status};
use music_box::{Choice, MusicBox};
use news::News;
use placing::{Picked, PictureBox, Placed, Placing};
use recorder::{Command, Progress, Recorder};
use rune::tok::{self, type_};
use rune::{AppSpec, Chord, Color, Cx, El, KeyEvent, SurfaceFit, Tx, Waker, col, el, row, text};
use selector::Selector;
use sound::Sound;
use tag_box::{TagBox, Target};
use touchstone_capture::sources;
use touchstone_core::{Config, Keys};
use touchstone_cover::{Cover, Part, Showing};
use touchstone_library::Kind;
use touchstone_music::{Deck, Playing, title};
use touchstone_overlay::{Showing as OverlayShowing, pictures};
use viewer_screen::ViewerScreen;

const MESSAGE_SECONDS: f64 = 5.0;
const METER_STEPS: f32 = 40.0;
const METER_WIDTH: f32 = 160.0;

struct Studio {
    config: Config,
    keys: Bindings,
    selector: Selector,
    feed: Feed,
    sound: Sound,
    /// Plays the live background music.
    deck: Deck,
    recorder: Recorder,
    /// Taken by the recorder thread when it starts.
    commands: Option<Receiver<Command>>,
    news: News,
    inbox: Receiver<String>,
    /// Open in place of the live preview.
    viewer: Option<ViewerScreen>,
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
    tags: Vec<String>,
    music: Playing,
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
    listen: Chord,
    viewer: Chord,
    tags: Chord,
    music: Chord,
    music_mode: Chord,
    next_song: Chord,
    softer: Chord,
    louder: Chord,
    game_softer: Chord,
    game_louder: Chord,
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
            listen: chord("listen", &keys.listen)?,
            viewer: chord("viewer", &keys.viewer)?,
            tags: chord("tags", &keys.tags)?,
            music: chord("music", &keys.music)?,
            music_mode: chord("music_mode", &keys.music_mode)?,
            next_song: chord("next_song", &keys.next_song)?,
            softer: chord("softer", &keys.softer)?,
            louder: chord("louder", &keys.louder)?,
            game_softer: chord("game_softer", &keys.game_softer)?,
            game_louder: chord("game_louder", &keys.game_louder)?,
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
        let feed = Feed::new(cover);
        let (tape, writer) = (feed.tape.clone(), recorder.clone());
        let deck = Deck::new(
            config.music.folder(),
            config.music.mode,
            config.music.volume,
            move |heard| tape.push_music(&heard),
            move |happened, at| writer.send(Command::Music(happened, at)),
        );
        Ok(Self {
            keys: Bindings::new(&config.keys)?,
            selector: Selector::new(sources(&config).map_err(|error| error.to_string())?),
            config,
            feed,
            music: deck.playing(),
            deck,
            sound: Sound::default(),
            recorder,
            commands: Some(commands),
            news: News::new(sender),
            inbox,
            viewer: None,
            tag_box: None,
            music_box: None,
            picture_box: None,
            placing: None,
            status: Status::Starting,
            source: 0,
            progress: None,
            meter: Meter::default(),
            tags: Vec::new(),
            blur: Showing::default(),
            overlay: None,
            message: None,
        })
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
        match pictures(&folder) {
            Err(error) => self.news.say(format!("{}: {error}", folder.display())),
            Ok(mut found) if found.len() < 2 => match found.pop() {
                Some(picture) => self.show_overlay(&picture),
                None => self.news.say(format!(
                    "No overlays yet. Put PNG or SVG pictures in {}",
                    folder.display()
                )),
            },
            Ok(found) => self.picture_box = Some(PictureBox::open(found)),
        }
    }

    /// The first time, it still needs to be put in its place.
    fn show_overlay(&mut self, picture: &Path) {
        let overlay = &self.feed.overlay;
        match overlay.show(picture) {
            Err(error) => {
                let name = touchstone_overlay::name(picture);
                self.news.say(format!("Cannot use {name}: {error}"));
            }
            Ok(placed_before) => {
                if let Some(showing) = overlay.showing() {
                    let shown = Command::Overlay("shown", showing, Instant::now());
                    self.recorder.send(shown);
                }
                if !placed_before {
                    self.placing = Some(Placing::start(None));
                }
            }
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
        sound.start(selector.clone(), feed.tape.clone(), studio.news.clone());
        let news = studio.news.clone();
        studio
            .recorder
            .start(config, commands, selector, feed, sound, news);
    }
}

/// Picks up changes from the background threads. Returns whether to redraw.
fn poll(studio: &mut Studio, now: f64, _: &mut Tx) -> bool {
    let mut changed = false;

    let status = studio.feed.status();
    if status != studio.status {
        studio.status = status;
        changed = true;
    }
    if studio.source != studio.selector.current() {
        studio.source = studio.selector.current();
        changed = true;
    }
    let progress = studio.recorder.progress();
    let progress = progress.map(|p| describe_progress(&p, Instant::now()));
    if progress != studio.progress {
        studio.progress = progress;
        changed = true;
    }
    if let Some(viewer) = &mut studio.viewer {
        changed |= viewer.poll();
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
    if let Some(picture_box) = &mut studio.picture_box {
        match picture_box.on_key(event) {
            Picked::Waiting => return true,
            Picked::Cancelled => studio.picture_box = None,
            Picked::Picture(picture) => {
                studio.picture_box = None;
                studio.show_overlay(&picture);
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
            studio.sound.hush(false);
            studio.deck.hush(false);
            studio.feed.hide(false);
        }
        return used;
    }
    if studio.place_overlay(event, tx.key_repeat()) {
        return true;
    }
    let is = |chord: &Chord| chord.matches(event);
    // Capturing goes on while an overlay is moved. The rest can wait.
    let keys = &studio.keys;
    let capturing = [&keys.record, &keys.clip, &keys.screenshot];
    let blurring = keys.blur.iter().map(|(chord, _)| chord);
    if studio.placing.is_some() && !capturing.into_iter().chain(blurring).any(is) {
        return true;
    }
    let number = (1..=9).find(|n: &u8| Chord::parse(&n.to_string()).is_ok_and(|c| is(&c)));
    if let Some(number) = number {
        studio.recorder.send(Command::Choose(number));
        return true;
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
    let action: fn(&mut Studio) = if is(&studio.keys.record) {
        |studio| {
            studio
                .recorder
                .send(Command::ToggleRecording(Instant::now()))
        }
    } else if is(&studio.keys.clip) {
        |studio| studio.recorder.send(Command::ToggleClip(Instant::now()))
    } else if is(&studio.keys.screenshot) {
        |studio| {
            let folder = studio.config.folders.screenshots();
            let frame = studio.feed.latest_frame(studio.selector.current());
            screenshot::take(folder, frame, &studio.recorder, &studio.news);
        }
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
    } else if is(&studio.keys.overlay) {
        Studio::toggle_overlay
    } else if is(&studio.keys.overlay_place) {
        Studio::move_overlay
    } else if is(&studio.keys.viewer) {
        open_viewer
    } else {
        return false;
    };
    // Holding a key down counts once.
    if !tx.key_repeat() {
        action(studio);
    }
    true
}

fn open_viewer(studio: &mut Studio) {
    if studio.progress.is_some() {
        studio
            .news
            .say("Stop recording first, then open the viewer");
        return;
    }
    match ViewerScreen::open(&studio.recorder.sessions(), &studio.news) {
        Some(viewer) => {
            studio.sound.hush(true);
            studio.deck.hush(true);
            studio.feed.hide(true);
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
    let capturing = studio.recorder.progress().map(|progress| progress.kind);
    let status = match &studio.progress {
        Some(progress) => line(progress.clone(), Color::srgb_u8(255, 90, 82)),
        None => line(describe(&studio.status), theme.text),
    };
    let hint = match message {
        Some(message) => message.into(),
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
                .child(meter(&studio.meter, theme.text_secondary))
                .child(line(tag_box::describe(&studio.tags), theme.text))
                .child(line(
                    describe_music(&studio.music, &studio.config.keys),
                    theme.text_secondary,
                ))
                .child(line(
                    placing::describe(studio.overlay.as_ref(), &studio.config.keys),
                    theme.text_secondary,
                ))
                .child(line(
                    describe_blur(&studio.blur, &studio.config.keys),
                    if studio.blur.parts.is_empty() {
                        theme.text_secondary
                    } else {
                        Color::srgb_u8(255, 205, 60)
                    },
                ))
                .child(if let Some(tag_box) = &studio.tag_box {
                    tag_box.view()
                } else if let Some(music_box) = &studio.music_box {
                    music_box.view()
                } else if let Some(picture_box) = &studio.picture_box {
                    picture_box.view()
                } else if let Some(placing) = &studio.placing {
                    placing.view()
                } else {
                    line(hint, theme.text_secondary)
                }),
        )
}

/// Every source and its number, with the one that is on lit up.
fn source_bar(studio: &Studio) -> El {
    let theme = tok::theme(true);
    let mut bar = row().w_full().gap(8.0);
    for (place, source) in studio.selector.all().iter().enumerate() {
        let on = place == studio.source;
        let color = if on { theme.text } else { theme.text_secondary };
        let mut item = el()
            .key(format!("source-{}", source.number))
            .px(8.0)
            .py(3.0)
            .radius(5.0)
            .child(line(format!("{}  {}", source.number, source.name), color));
        if on {
            item = item.fill(theme.control_off);
        }
        bar = bar.child(item);
    }
    bar
}

fn meter(meter: &Meter, color: Color) -> El {
    let filled = meter.step as f32 / METER_STEPS * METER_WIDTH;
    let bar = el()
        .key("meter")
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
    }
    let hints: Vec<String> = hints
        .into_iter()
        .map(|(key, what)| format!("{}: {what}", key.to_uppercase()))
        .collect();
    hints.join("   ")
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
    let volume = match sound.volumes.of(&source.name) {
        0 => "muted".into(),
        volume => format!("{volume}%"),
    };
    let (softer, louder) = (
        keys.game_softer.to_uppercase(),
        keys.game_louder.to_uppercase(),
    );
    format!(
        "{}{listening}   {volume}      {softer} {louder}: volume",
        input.name
    )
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

fn main() {
    rune::run(AppSpec {
        setup: Some(setup),
        poll: Some(poll),
        on_key: Some(on_key),
        ..AppSpec::new("Weekly Touchstone", (960.0, 810.0), Studio::new, view)
    });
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
