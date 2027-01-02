//! Your screenshots one by one, and a place to write what you think of them.

use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use rune::tok::{self, type_};
use rune::{
    Block, Chord, Color, El, KeyEvent, Mark, MarkRange, Pixels, RichStyle, SurfaceFit, TextEdit,
    Tx, auto_grow, col, el, row, text_input,
};
use touchstone_library::{INTERVIEW, default_log_path, link_video, parse_tags, reuse_spelling};
use touchstone_log::{EventLog, LogError};
use touchstone_opinion::{
    Command, Headline, Issues, Line, Picture, Run, Stage, Words, is_web_address, pictures, retag,
    tell,
};
use touchstone_record::open_screenshot;

use crate::news::News;
use crate::{Studio, line, sign};

const FIELD: &str = "opinion-field";
const LINK_FIELD: &str = "link-field";
const ANSWER_FIELD: &str = "answer-field";
/// Saves this long after the last change, in seconds.
const PAUSE: f64 = 2.0;
const MOST_LINES: usize = 7;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Ask {
    Tags,
    /// Where others can watch the clip.
    Video,
    /// How the magazine announces the game.
    Title,
    Promo,
}

pub struct Gallery {
    log: EventLog,
    pictures: Vec<Picture>,
    index: usize,
    shown: Pixels,
    /// Counts the pictures asked for, so a slow one cannot replace a later one.
    asked: Arc<AtomicUsize>,
    edit: TextEdit,
    is_writing: bool,
    /// The address of a link while it is being typed.
    link: Option<TextEdit>,
    /// Something about this screenshot while it is being typed.
    answer: Option<(Ask, TextEdit)>,
    /// The headline of the game while it is being written.
    headline: Headline,
    /// The words as they were last seen, and when they changed.
    seen: Words,
    changed_at: Option<f64>,
    /// The last opinion that was deleted, and of which picture.
    deleted: Option<(usize, String)>,
    /// The picture you were warned about before shipping it.
    warned: Option<usize>,
    closed: bool,
}

impl Gallery {
    /// Starts at this screenshot, or at one you have not written about. `None` if there are no
    /// screenshots.
    pub fn open(at: Option<&str>, news: &News) -> Result<Option<Self>, Box<dyn Error>> {
        let path = default_log_path().ok_or("could not find your data folder")?;
        let mut gallery = Self::with(EventLog::open(&path)?, news)?;
        if let Some(gallery) = &mut gallery
            && let Some(name) = at
            && let Some(index) = gallery
                .pictures
                .iter()
                .position(|picture| picture.shot.name == name)
        {
            gallery.index = index;
            gallery.show(news);
        }
        Ok(gallery)
    }

    fn with(log: EventLog, news: &News) -> Result<Option<Self>, touchstone_log::LogError> {
        let pictures = pictures(&log)?;
        let Some(index) = first(&pictures) else {
            return Ok(None);
        };
        let mut gallery = Self {
            log,
            pictures,
            index,
            shown: Pixels::new(),
            asked: Arc::default(),
            edit: TextEdit::new(""),
            is_writing: false,
            link: None,
            answer: None,
            headline: Headline::default(),
            seen: Words::default(),
            changed_at: None,
            deleted: None,
            warned: None,
            closed: false,
        };
        gallery.show(news);
        Ok(Some(gallery))
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    fn picture(&self) -> &Picture {
        &self.pictures[self.index]
    }

    fn stage(&self) -> Stage {
        self.picture().opinion.stage
    }

    fn show(&mut self, news: &News) {
        self.read_words();
        let path = self.picture().shot.file.clone();
        let turn = self.asked.fetch_add(1, Ordering::Relaxed) + 1;
        let (asked, shown, news) = (self.asked.clone(), self.shown.clone(), news.clone());
        thread::spawn(move || {
            let image = open_screenshot(&path);
            if asked.load(Ordering::Relaxed) != turn {
                return;
            }
            match image {
                Ok(image) => shown.set(image.width(), image.height(), image.into_raw()),
                Err(error) => news.say(format!("Cannot open {}: {error}", path.display())),
            }
        });
    }

    fn read_words(&mut self) {
        self.seen = Words::from_markdown(&self.picture().opinion.words);
        self.edit = to_edit(&self.seen);
        self.changed_at = None;
    }

    /// Returns whether to redraw.
    pub fn poll(&mut self, now: f64, news: &News) -> bool {
        if !self.is_writing {
            return false;
        }
        let words = to_words(&self.edit);
        if words != self.seen {
            self.seen = words;
            self.changed_at = Some(now);
        }
        if self.changed_at.is_some_and(|at| now - at >= PAUSE) {
            self.save(news);
            return true;
        }
        false
    }

    /// Writes down what was typed. Returns whether that worked.
    pub fn save(&mut self, news: &News) -> bool {
        let words = to_words(&self.edit);
        self.seen = words.clone();
        self.changed_at = None;
        match (self.stage(), words.is_empty()) {
            (Stage::Shipped, _) | (Stage::None, true) => true,
            (Stage::None, false) => self.tell(Command::AddOpinion(words.to_markdown()), news),
            (Stage::Draft, true) => self.delete(news),
            (Stage::Draft, false) => self.tell(Command::UpdateOpinion(words.to_markdown()), news),
        }
    }

    fn delete(&mut self, news: &News) -> bool {
        let words = self.picture().opinion.words.clone();
        let done = self.tell(Command::DeleteOpinion, news);
        if done {
            self.deleted = Some((self.index, words));
        }
        done
    }

    fn tell(&mut self, command: Command, news: &News) -> bool {
        match tell(&self.log, &self.picture().name(), &command) {
            Ok(opinion) => {
                self.pictures[self.index].opinion = opinion;
                true
            }
            Err(error) => {
                news.say(error.to_string());
                false
            }
        }
    }

    fn go(&mut self, by: isize, news: &News) {
        let place = self.index.saturating_add_signed(by);
        if place < self.pictures.len() && place != self.index {
            self.index = place;
            self.show(news);
        }
    }

    fn write(&mut self, tx: &mut Tx, news: &News) {
        if self.stage() == Stage::Shipped {
            return news.say("This one is shipped. U undoes that, and then you can change it");
        }
        self.is_writing = true;
        let end = self.edit.text.len();
        self.edit.set_caret(end);
        tx.focus(FIELD, false);
    }

    fn stop_writing(&mut self, tx: &mut Tx, news: &News) {
        if self.save(news) {
            self.is_writing = false;
            tx.blur();
        }
    }

    /// Ships it, and goes on to the next one that is not shipped.
    fn ship(&mut self, tx: &mut Tx, news: &News) {
        if !self.save(news) {
            return;
        }
        let is_risky = self.picture().shot.uncovered && self.stage() == Stage::Draft;
        if is_risky && self.warned != Some(self.index) {
            self.warned = Some(self.index);
            return news
                .say("What you blurred can be seen in this one. Ctrl+Enter again ships it anyway");
        }
        if !self.tell(Command::ShipOpinion, news) {
            return;
        }
        let later = self.pictures.iter().skip(self.index + 1);
        let next = later
            .take_while(|picture| picture.opinion.stage == Stage::Shipped)
            .count()
            + 1;
        if self.index + next < self.pictures.len() {
            news.say("Shipped. Here is the next one");
            self.go(next as isize, news);
        } else {
            news.say("Shipped. That was the last one");
            self.is_writing = false;
            tx.blur();
        }
        if self.is_writing {
            self.write(tx, news);
        }
    }

    /// Takes back shipping, or brings back what was just deleted.
    fn undo(&mut self, tx: &mut Tx, news: &News) {
        match self.stage() {
            Stage::Shipped => {
                if self.tell(Command::UndoShipOpinion, news) {
                    news.say("It is a draft again, so you can change it");
                    // Why else would you undo it?
                    self.write(tx, news);
                }
            }
            Stage::None
                if self
                    .deleted
                    .as_ref()
                    .is_some_and(|last| last.0 == self.index) =>
            {
                let (_, words) = self.deleted.take().expect("just checked");
                if self.tell(Command::AddOpinion(words), news) {
                    self.read_words();
                }
            }
            _ => news.say("There is nothing to undo here"),
        }
    }

    /// Returns whether the key was used.
    pub fn on_key(&mut self, event: &KeyEvent, tx: &mut Tx, news: &News) -> bool {
        if self.is_writing || self.answer.is_some() {
            // The keys belong to the words.
            return false;
        }
        let is = |chord: &str| Chord::parse(chord).is_ok_and(|chord| chord.matches(event));
        if is("j") || is("down") {
            self.go(1, news);
        } else if is("k") || is("up") {
            self.go(-1, news);
        } else if tx.key_repeat() {
            // Holding any of the others counts once.
        } else if is("enter") {
            self.write(tx, news);
        } else if is("ctrl+enter") {
            self.ship(tx, news);
        } else if is("u") {
            self.undo(tx, news);
        } else if is("t") {
            self.ask(Ask::Tags, tx);
        } else if is("l") {
            match self.picture().shot.clip {
                Some(_) => self.ask(Ask::Video, tx),
                None => news.say("Only an article about a clip has a video"),
            }
        } else if is("h") {
            self.ask_headline(tx, news);
        } else if is("x") {
            if self.delete(news) {
                self.read_words();
                news.say("Deleted. U brings it back");
            }
        } else if is("escape") {
            self.closed = true;
        } else {
            return false;
        }
        true
    }

    /// The keys that do more than type.
    fn on_writing_key(&mut self, event: &KeyEvent, tx: &mut Tx, news: &News) -> bool {
        let is = |chord: &str| Chord::parse(chord).is_ok_and(|chord| chord.matches(event));
        if is("ctrl+enter") {
            self.ship(tx, news);
        } else if is("ctrl+t") {
            self.ask(Ask::Tags, tx);
        } else if is("ctrl+k") {
            self.ask_link(tx, news);
        } else if is("ctrl+q") {
            self.edit.toggle_block(Block::Quote);
        } else if is("enter") {
            self.edit.insert("\n");
        } else {
            return false;
        }
        true
    }

    fn ask_link(&mut self, tx: &mut Tx, news: &News) {
        let (start, end) = self.edit.range();
        let mut address = self.edit.active_link().unwrap_or_default().to_string();
        if start == end {
            let marks = self.edit.marks().iter();
            let mut links = marks.filter(|mark| mark.mark.link_url().is_some());
            let word = match links.find(|mark| (mark.start..=mark.end).contains(&start)) {
                Some(link) => {
                    address = link.mark.link_url().unwrap_or_default().into();
                    link.range()
                }
                None => word_at(&self.edit.text, start),
            };
            if self.edit.text[word.clone()].trim().is_empty() {
                return news.say("Select the words for the link first");
            }
            self.edit.set_selection(word.start, word.end);
        }
        let mut field = TextEdit::new(address);
        field.set_caret(field.text.len());
        self.link = Some(field);
        tx.focus(LINK_FIELD, false);
    }

    fn close_link(&mut self, keep: bool, tx: &mut Tx, news: &News) {
        let Some(field) = self.link.take() else {
            return;
        };
        if keep {
            let typed = field.text.trim();
            let address = match typed.contains("://") || typed.is_empty() {
                true => typed.to_string(),
                false => format!("https://{typed}"),
            };
            if address.is_empty() {
                self.edit.set_link(None);
            } else if is_web_address(&address) {
                self.edit.set_link(Some(&address));
            } else {
                news.say("That is not an address on the web");
                self.link = Some(field);
                return;
            }
            let end = self.edit.range().1;
            self.edit.set_caret(end);
        }
        tx.focus(FIELD, false);
    }

    /// Offers to make a new article an interview. Its other tags are those of the clip.
    pub fn ask_kind(&mut self, tx: &mut Tx) {
        self.ask(Ask::Tags, tx);
        if let Some((_, field)) = &mut self.answer
            && !self.pictures[self.index].is_interview()
        {
            let tags = std::mem::take(&mut field.text);
            let with_kind = match tags.is_empty() {
                true => INTERVIEW.to_string(),
                false => format!("{INTERVIEW}, {tags}"),
            };
            *field = TextEdit::new(with_kind);
            field.set_caret(field.text.len());
        }
    }

    /// Asks how the magazine should announce the game of this screenshot.
    fn ask_headline(&mut self, tx: &mut Tx, news: &News) {
        let picture = self.picture();
        if picture.is_interview() {
            return news.say("The title of an interview is the first line you write");
        }
        let Some(game) = picture.about() else {
            return news.say("Say which game this is first. T: tags");
        };
        match Issues::read(&self.log) {
            Ok(issues) => {
                let number = issues.issue_of(&picture.name());
                let headline = issues.headline(number, game).cloned();
                self.headline = headline.unwrap_or_default();
                self.ask(Ask::Title, tx);
            }
            Err(error) => news.say(error.to_string()),
        }
    }

    fn save_headline(&self) -> Result<(), LogError> {
        let picture = self.picture();
        let game = picture.about().cloned().unwrap_or_default();
        let number = Issues::read(&self.log)?.issue_of(&picture.name());
        Issues::write_headline(&self.log, number, &game, &self.headline)
    }

    fn ask(&mut self, what: Ask, tx: &mut Tx) {
        let shot = &self.picture().shot;
        let mut field = TextEdit::new(match what {
            Ask::Tags => shot.tags.join(", "),
            Ask::Video => shot.video.clone().unwrap_or_default(),
            Ask::Title => self.headline.title.clone(),
            Ask::Promo => self.headline.promo.clone(),
        });
        field.set_caret(field.text.len());
        self.answer = Some((what, field));
        tx.focus(ANSWER_FIELD, false);
    }

    fn close_answer(&mut self, keep: bool, tx: &mut Tx, news: &News) {
        let Some((what, field)) = self.answer.take() else {
            return;
        };
        // Browsers often leave out the start.
        let address = match field.text.trim() {
            typed if typed.is_empty() || typed.contains("://") => typed.to_string(),
            typed => format!("https://{typed}"),
        };
        let is_link = is_web_address(&address) && address.contains('.');
        if keep && what == Ask::Video && !address.is_empty() && !is_link {
            news.say("That is not a link. Copy it from YouTube or Rumble");
            self.answer = Some((what, field));
            return;
        }
        let typed = field.text.trim().to_string();
        if keep && matches!(what, Ask::Title | Ask::Promo) {
            match what {
                Ask::Title => self.headline.title = typed,
                _ => self.headline.promo = typed,
            }
            if what == Ask::Title && !self.headline.title.is_empty() {
                return self.ask(Ask::Promo, tx);
            }
            match self.save_headline() {
                Ok(()) if self.headline.title.is_empty() => news.say("No headline"),
                Ok(()) => news.say("That is how the magazine announces it"),
                Err(error) => news.say(error.to_string()),
            }
        }
        tx.instant();
        match self.is_writing {
            true => tx.focus(FIELD, false),
            false => tx.blur(),
        }
        if !keep {
            return;
        }
        let known = self.pictures.iter().flat_map(|picture| &picture.shot.tags);
        let known: Vec<String> = known.cloned().collect();
        let picture = &mut self.pictures[self.index];
        let saved = match what {
            Ask::Tags => {
                let tags = reuse_spelling(parse_tags(&field.text), known.iter());
                retag(&self.log, picture, tags)
            }
            Ask::Video if address == picture.shot.video.as_deref().unwrap_or_default() => Ok(()),
            Ask::Video => link_video(&self.log, &picture.shot.name, &address).map(|()| {
                picture.shot.video = (!address.is_empty()).then_some(address);
            }),
            Ask::Title | Ask::Promo => Ok(()),
        };
        if let Err(error) = saved {
            news.say(error.to_string());
        }
    }

    fn title(&self) -> String {
        let picture = self.picture();
        let taken = picture.at.to_zoned_datetime(jiff::tz::TimeZone::system());
        let what = match picture.shot.clip {
            Some(_) => "Article",
            None => "Screenshot",
        };
        let mut title = format!(
            "{what} {} of {}  |  {}",
            self.index + 1,
            self.pictures.len(),
            taken.strftime("%b %-d, %Y  %-I:%M %p")
        );
        title += &match picture.shot.tags.is_empty() {
            true => "  |  no tags".into(),
            false => format!("  |  {}", picture.shot.tags.join(", ")),
        };
        if let Some((_, at_ms)) = &picture.shot.recording {
            let seconds = at_ms / 1000;
            title += &format!(
                "  |  {}:{:02} into its recording",
                seconds / 60,
                seconds % 60
            );
        }
        if picture.shot.clip.is_some() {
            title += match picture.shot.video {
                Some(_) => "  |  with a video link",
                None => "  |  no video link",
            };
        }
        title
    }

    pub fn view(&self, message: Option<&str>) -> El {
        let theme = tok::theme(true);
        let (words, color) = match self.stage() {
            Stage::None => ("NOTHING YET", None),
            Stage::Draft => ("DRAFT", Some(Color::srgb_u8(150, 105, 0))),
            Stage::Shipped => ("SHIPPED", Some(Color::srgb_u8(22, 130, 70))),
        };
        let can_change = self.stage() != Stage::Shipped;
        let hints = match (self.is_writing, self.stage()) {
            (true, _) => {
                "Ctrl+B: bold    Ctrl+I: italic    Ctrl+K: link    Ctrl+Q: quote    \
                 Ctrl+T: tags    Ctrl+Enter: ship, and next    Esc: stop writing"
            }
            (_, Stage::None) => {
                "Enter: write    T: tags    H: headline    J: next    K: previous    Esc: live view"
            }
            (_, Stage::Draft) => {
                "Enter: write    Ctrl+Enter: ship    X: delete    T: tags    H: headline    J: next    K: previous    \
                 Esc: live view"
            }
            (_, Stage::Shipped) => {
                "U: undo shipping, and change it    T: tags    H: headline    J: next    K: previous    Esc: live view"
            }
        };
        let hints = match self.picture().shot.clip {
            Some(_) if !self.is_writing => format!("L: video link    {hints}"),
            _ => hints.to_string(),
        };
        let status = row()
            .w_full()
            .gap(10.0)
            .items_center()
            .child(sign(words, color).key("stage").label("Stage"))
            .children(self.picture().shot.uncovered.then(|| {
                let words = "What you blurred can be seen in this one";
                line(words.into(), Color::srgb_u8(255, 205, 60))
            }))
            .child(el().grow(1.0))
            .children(self.is_writing.then(|| self.tools()))
            .children(self.picture().shot.clip.map(|_| video_button()))
            .child(tag_button());
        let mut lower = col()
            .w_full()
            .padding(10.0)
            .gap(6.0)
            .child(line(self.title(), theme.text))
            .child(status)
            .child(self.field(can_change));
        lower = match (&self.link, &self.answer) {
            (Some(link), _) => lower.child(link_field(link)),
            (_, Some((what, field))) => lower.child(answer_field(*what, field)),
            _ => lower.child(line(hints, theme.text_secondary)),
        };
        // Always there, so the picture does not jump when a message comes and goes.
        let yellow = Color::srgb_u8(255, 205, 60);
        lower = lower.child(line(message.unwrap_or(" ").into(), yellow));
        col()
            .w_full()
            .h_full()
            .fill(theme.bg)
            .child(
                el().key("screenshot")
                    .label("Screenshot")
                    .w_full()
                    .h(0.0)
                    .grow(1.0)
                    .pixels_fit(&self.shown, SurfaceFit::Fit),
            )
            .child(lower)
    }

    fn field(&self, can_change: bool) -> El {
        let theme = tok::theme(true);
        let placeholder = match self.is_writing {
            true if self.picture().is_interview() => {
                "The first line is the title. Then write about the interview"
            }
            true => "What do you think?",
            false => "Press Enter to write what you think",
        };
        let style = RichStyle {
            link: Color::srgb_u8(110, 170, 255),
            quote_bar: theme.text_secondary,
            ..RichStyle::default()
        };
        let field = text_input(&self.edit, type_::BODY)
            .key(FIELD)
            .label("What you think")
            .w_full()
            .rich_style(style)
            .spellcheck(true)
            .read_only(!self.is_writing)
            .placeholder(placeholder, theme.text_secondary)
            .on_edit(|studio: &mut Studio| &mut gallery(studio).edit);
        // Only while writing. Otherwise it would keep Esc from closing the gallery.
        let field = match self.is_writing {
            true => field
                .on_input_key(|studio: &mut Studio, event, tx| {
                    let news = studio.news.clone();
                    gallery(studio).on_writing_key(event, tx, &news)
                })
                .on_escape(|studio: &mut Studio, tx| {
                    let news = studio.news.clone();
                    gallery(studio).stop_writing(tx, &news);
                }),
            false => field,
        };
        // So you can see whether typing does something.
        let edge = match self.is_writing {
            true => Color::srgb_u8(255, 205, 60),
            false => theme.card,
        };
        let card = el()
            .w_full()
            .padding(10.0)
            .radius(6.0)
            .fill(theme.card)
            .border(1.0, edge)
            .child(auto_grow(field, 3, MOST_LINES));
        match can_change && !self.is_writing {
            true => card.on_press(|studio: &mut Studio, tx: &mut Tx| {
                let news = studio.news.clone();
                gallery(studio).write(tx, &news);
            }),
            false => card,
        }
    }

    /// The same as the keys, and lit up while they apply.
    fn tools(&self) -> El {
        let marks = self.edit.active_marks();
        let has = |mark: Mark| marks.iter().any(|active| active.same_kind(&mark));
        let quote = self.edit.active_block() == Block::Quote;
        let tool = |name: &'static str, on: bool, act: fn(&mut Gallery, &mut Tx, &News)| {
            let theme = tok::theme(true);
            let color = if on { theme.text } else { theme.text_secondary };
            let button = el().px(8.0).py(1.0).radius(4.0).border(1.0, color);
            let button = if on { button.fill(theme.card) } else { button };
            button
                .key(name)
                .label(name)
                .child(line(name.into(), color))
                .on_press(move |studio: &mut Studio, tx: &mut Tx| {
                    let news = studio.news.clone();
                    let open = gallery(studio);
                    tx.focus(FIELD, false);
                    act(open, tx, &news);
                })
        };
        row()
            .gap(6.0)
            .child(tool("Bold", has(Mark::Bold), |open, _, _| {
                open.edit.toggle_mark(Mark::Bold);
            }))
            .child(tool("Italic", has(Mark::Italic), |open, _, _| {
                open.edit.toggle_mark(Mark::Italic);
            }))
            .child(tool("Link", has(link_mark()), Gallery::ask_link))
            .child(tool("Quote", quote, |open, _, _| {
                open.edit.toggle_block(Block::Quote);
            }))
    }
}

fn gallery(studio: &mut Studio) -> &mut Gallery {
    let gallery = studio.gallery.as_mut();
    gallery.expect("the field only shows while the gallery is open")
}

fn answer_field(what: Ask, answer: &TextEdit) -> El {
    let theme = tok::theme(true);
    let (question, example) = match what {
        Ask::Tags => (
            "Tags, the game first (Enter: set, Esc: cancel)",
            "Gem Hills, Boss Run",
        ),
        Ask::Video => (
            "Video on YouTube or Rumble (Enter: set, empty: remove, Esc: cancel)",
            "https://",
        ),
        Ask::Title => (
            "Title for this game (Enter: next, empty: none, Esc: cancel)",
            "The boss that took 41 tries",
        ),
        Ask::Promo => (
            "And a line that makes people want to read it (Enter: set, Esc: cancel)",
            "One stubborn week, from first death to last hit",
        ),
    };
    let field = text_input(answer, type_::BODY)
        .key(ANSWER_FIELD)
        .label(question)
        .single_line()
        .grow(1.0)
        .placeholder(example, theme.text_secondary)
        .on_edit(|studio: &mut Studio| {
            let asked = gallery(studio).answer.as_mut();
            &mut asked.expect("the field only shows while it is asked").1
        })
        .on_submit(|studio: &mut Studio, tx| {
            let news = studio.news.clone();
            gallery(studio).close_answer(true, tx, &news);
        })
        .on_escape(|studio: &mut Studio, tx| {
            let news = studio.news.clone();
            gallery(studio).close_answer(false, tx, &news);
        });
    asking(question, field)
}

fn link_field(link: &TextEdit) -> El {
    let theme = tok::theme(true);
    let field = text_input(link, type_::BODY)
        .key(LINK_FIELD)
        .label("Link")
        .single_line()
        .grow(1.0)
        .placeholder("https://", theme.text_secondary)
        .on_edit(|studio: &mut Studio| {
            let link = gallery(studio).link.as_mut();
            link.expect("the field only shows while it is typed")
        })
        .on_submit(|studio: &mut Studio, tx| {
            let news = studio.news.clone();
            gallery(studio).close_link(true, tx, &news);
        })
        .on_escape(|studio: &mut Studio, tx| {
            let news = studio.news.clone();
            gallery(studio).close_link(false, tx, &news);
        });
    asking("Link to (Enter: set, empty: remove, Esc: cancel)", field)
}

/// Always there, whether or not it is shipped or being written.
fn tag_button() -> El {
    ask_button("Tags", "Change the tags", Ask::Tags)
}

fn video_button() -> El {
    ask_button(
        "Video link",
        "Change where others can watch this",
        Ask::Video,
    )
}

fn ask_button(name: &'static str, label: &'static str, what: Ask) -> El {
    let theme = tok::theme(true);
    el().px(8.0)
        .py(1.0)
        .radius(4.0)
        .border(1.0, theme.text_secondary)
        .key(name)
        .label(label)
        .child(line(name.into(), theme.text_secondary))
        .on_press(move |studio: &mut Studio, tx: &mut Tx| gallery(studio).ask(what, tx))
}

/// A question, and the line to answer it in.
fn asking(question: &str, field: El) -> El {
    let theme = tok::theme(true);
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(line(question.into(), Color::srgb_u8(255, 205, 60)))
        .child(
            el().grow(1.0)
                .padding(6.0)
                .radius(6.0)
                .fill(theme.card)
                .child(field),
        )
}

/// Where to begin: the first one of the newest day that you have not written about.
fn first(pictures: &[Picture]) -> Option<usize> {
    let zone = jiff::tz::TimeZone::system();
    let day = |picture: &Picture| picture.at.to_zoned_datetime(zone.clone()).date();
    let newest = day(pictures.last()?);
    let fresh = pictures
        .iter()
        .position(|picture| picture.opinion.stage != Stage::Shipped && day(picture) == newest);
    Some(fresh.unwrap_or(pictures.len() - 1))
}

/// The word around a place in the text, or nothing between two spaces.
fn word_at(text: &str, at: usize) -> std::ops::Range<usize> {
    let start = text[..at].rfind(char::is_whitespace);
    let start = start.map_or(0, |space| {
        space + text[space..].chars().next().map_or(1, char::len_utf8)
    });
    let end = text[at..].find(char::is_whitespace);
    start..end.map_or(text.len(), |space| at + space)
}

fn link_mark() -> Mark {
    Mark::Link(String::new())
}

fn to_edit(words: &Words) -> TextEdit {
    let (mut text, mut marks, mut blocks) = (String::new(), Vec::new(), Vec::new());
    for (index, line) in words.0.iter().enumerate() {
        if index > 0 {
            text.push('\n');
        }
        blocks.push(match line.quote {
            true => Block::Quote,
            false => Block::Paragraph,
        });
        for run in &line.runs {
            let start = text.len();
            text.push_str(&run.text);
            let mut mark = |mark| marks.push(MarkRange::new(start..text.len(), mark));
            if run.bold {
                mark(Mark::Bold);
            }
            if run.italic {
                mark(Mark::Italic);
            }
            if let Some(link) = &run.link {
                mark(Mark::Link(link.clone()));
            }
        }
    }
    TextEdit::from_parts(text, marks, blocks)
        .allow_marks([Mark::Bold, Mark::Italic, link_mark()])
        .allow_blocks([Block::Quote])
}

fn to_words(edit: &TextEdit) -> Words {
    let (marks, blocks) = (edit.marks(), edit.blocks());
    let mut lines = Vec::new();
    let mut at = 0;
    for (index, text) in edit.text.split('\n').enumerate() {
        let end = at + text.len();
        // Wherever the look of the words can change.
        let edges = marks.iter().flat_map(|mark| [mark.start, mark.end]);
        let mut edges: Vec<usize> = edges.filter(|edge| (at..end).contains(edge)).collect();
        edges.extend([at, end]);
        edges.sort_unstable();
        let mut line = Line {
            quote: blocks.get(index) == Some(&Block::Quote),
            ..Line::default()
        };
        for part in edges.windows(2) {
            let here = || {
                marks
                    .iter()
                    .filter(|m| m.start <= part[0] && part[1] <= m.end)
            };
            let link = here().find_map(|mark| mark.mark.link_url());
            line.push(&Run {
                text: edit.text[part[0]..part[1]].into(),
                bold: here().any(|mark| mark.mark == Mark::Bold),
                italic: here().any(|mark| mark.mark == Mark::Italic),
                // Something pasted can have any address.
                link: link.filter(|link| is_web_address(link)).map(Into::into),
            });
        }
        lines.push(line);
        at = end + 1;
    }
    Words(lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_go_into_the_field_and_back() {
        let text = "I **love *this* boss**, see [a clip](<https://a.bc>)\\\nSecond\n\n> Quoted";
        let words = Words::from_markdown(text);
        let edit = to_edit(&words);
        assert_eq!(edit.text, "I love this boss, see a clip\nSecond\nQuoted");
        assert_eq!(to_words(&edit), words);
    }

    /// A gallery with one clean screenshot of something that was blurred.
    fn open(name: &str, news: &News) -> Gallery {
        let file = format!("touchstone-gallery-{name}-{}.png", std::process::id());
        let here = std::env::temp_dir().join(file);
        std::fs::write(&here, "not a picture").unwrap();
        let log = EventLog::in_memory().unwrap();
        let path = here.to_string_lossy();
        let details = serde_json::json!({ "path": path, "tags": [], "uncovered": true });
        let stream = format!("screenshot:{path}");
        log.append(&stream, 0, "screenshot.taken", &details)
            .unwrap();
        let gallery = Gallery::with(log, news).unwrap().unwrap();
        std::fs::remove_file(&here).unwrap();
        gallery
    }

    #[test]
    fn a_picture_without_its_blur_is_not_shipped_by_accident() {
        let news = News::new(std::sync::mpsc::channel().0);
        let mut gallery = open("ship", &news);
        let mut tx = Tx::default();
        gallery.ship(&mut tx, &news);
        assert_eq!(gallery.stage(), Stage::None);
        gallery.edit.insert("Hello");
        gallery.ship(&mut tx, &news);
        assert_eq!(gallery.stage(), Stage::Draft);
        gallery.ship(&mut tx, &news);
        assert_eq!(gallery.stage(), Stage::Shipped);
    }

    #[test]
    fn escape_stops_writing_and_then_closes() {
        let env = rune::Env {
            system_dark: true,
            scale: 1.0,
        };
        let studio = || {
            let mut studio = Studio::with(touchstone_core::Config::default()).unwrap();
            let mut gallery = open("escape", &studio.news);
            gallery.is_writing = true;
            studio.gallery = Some(gallery);
            studio
        };
        let size = (960.0, 810.0);
        let spec = rune::AppSpec {
            on_key: Some(crate::on_key),
            ..rune::AppSpec::new("Test", size, studio, crate::view)
        };
        let mut window = rune::App::new(spec).headless_runtime(size, env);
        let mut press = |time: f64| {
            window.key(KeyEvent::from(rune::Key::Escape));
            window.frame(time);
            window.state.gallery.as_ref().map(|open| open.is_writing)
        };
        press(0.0);
        assert_eq!(press(0.1), None);
    }

    #[test]
    fn undoing_a_ship_lets_you_change_it_at_once() {
        let news = News::new(std::sync::mpsc::channel().0);
        let mut gallery = open("undo", &news);
        let mut tx = Tx::default();
        gallery.edit.insert("Good");
        assert!(gallery.save(&news) && gallery.tell(Command::ShipOpinion, &news));
        gallery.undo(&mut tx, &news);
        assert_eq!(gallery.stage(), Stage::Draft);
        assert!(gallery.is_writing);
        gallery.edit.insert(" game");
        assert!(gallery.save(&news));
        assert_eq!(gallery.picture().opinion.words, "Good game");
    }

    #[test]
    fn a_word_is_found_around_the_caret() {
        let text = "see  Pokémon\u{3000}now";
        assert_eq!(&text[word_at(text, 7)], "Pokémon");
        assert_eq!(&text[word_at(text, text.len())], "now");
        assert_eq!(&text[word_at(text, 4)], "");
    }

    #[test]
    fn formatting_ends_up_in_the_words() {
        let mut edit = to_edit(&Words::from_markdown("What a boss"));
        edit.set_selection(7, 11);
        edit.toggle_mark(Mark::Bold);
        assert_eq!(to_words(&edit).to_markdown(), "What a **boss**");
        edit.set_link(Some("javascript:alert(1)"));
        assert_eq!(to_words(&edit).to_markdown(), "What a **boss**");
        edit.toggle_block(Block::Quote);
        assert_eq!(to_words(&edit).to_markdown(), "> What a **boss**");
    }
}
