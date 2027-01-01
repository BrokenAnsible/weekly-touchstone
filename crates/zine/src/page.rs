//! What is around every page, and the pages after the cover.

use std::io::Read;
use std::path::Path;

use jiff::civil::Date;
use maud::{DOCTYPE, Html, html};
use touchstone_core::Zine;
use touchstone_opinion::{Picture, Run, Words};

use crate::cover::{game_name, rays};
use crate::issue::{Game, Issue};
use crate::text;

/// Which issue this is, and how to get from it to the others. Every link is relative, so that the
/// website works in any folder.
pub struct Place<'a> {
    pub zine: &'a Zine,
    pub issues: &'a [Issue],
    pub issue: &'a Issue,
    pub language: &'a str,
    /// The way from here to the top folder.
    pub up: &'a str,
    pub day: Date,
}

impl Place<'_> {
    pub fn to(&self, file: &str) -> String {
        format!("{}{file}", self.up)
    }

    pub fn picture(&self, picture: &Picture) -> String {
        self.to(&picture_file(&picture.path))
    }

    /// The language you write in.
    pub fn written_in(&self) -> &str {
        &self.zine.languages[0]
    }

    fn is_translated(&self) -> bool {
        self.written_in() == self.language
    }
}

pub fn issue_file(issue: usize, language: &str) -> String {
    format!("{issue}/{language}/index.html")
}

/// What a screenshot is called on the website. Its own name has the time it was taken.
pub fn picture_file(path: &Path) -> String {
    let bytes = path.as_os_str().as_encoded_bytes();
    // FNV-1a, which is the same on every computer.
    let code = bytes.iter().fold(0xcbf2_9ce4_8422_2325_u64, |code, byte| {
        (code ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    });
    let end = path.extension().and_then(|end| end.to_str());
    format!("pictures/{code:016x}.{}", end.unwrap_or("png"))
}

/// What changes when something is shipped: the cover, a page for each game, and the page numbers.
pub fn issue(place: &Place, cover: &Html) -> Html {
    let language = place.language;
    let titles: Vec<&str> = std::iter::once(text::cover(language))
        .chain(
            place
                .issue
                .games
                .iter()
                .map(|game| game_name(game, language)),
        )
        .collect();
    html! {
        main {
            section.front #1 data-page { (cover) }
            @for (game, number) in place.issue.games.iter().zip(2..) {
                (self::game(place, game, number))
            }
        }
        nav.pages aria-label=(text::contents(language)) {
            details #titles hx-preserve {
                summary aria-label=(text::contents(language)) {
                    svg viewBox="0 0 24 24" aria-hidden="true" { path d="M3 6h18M3 12h18M3 18h18" {} }
                }
            }
            ol {
                @for (title, number) in titles.iter().zip(1..) {
                    li {
                        a href=(format!("#{number}")) title=(title)
                            aria-current=[(number == 1).then_some("page")] {
                            span.number { (number) } span.title { (title) }
                        }
                    }
                }
            }
            p.turn {
                a.before href="#1" aria-label=(text::before(language)) { "‹" }
                span { "1 / " (titles.len()) }
                a.after href="#2" aria-label=(text::after(language)) { "›" }
            }
            @if place.issues.len() > 1 {
                ul.issues {
                    @for other in place.issues.iter().rev() {
                        li {
                            a href=(place.to(&issue_file(other.number, language)))
                                aria-current=[(other.number == place.issue.number)
                                    .then_some("true")] {
                                (text::issue(other.number, language))
                            }
                        }
                    }
                }
            }
            @if place.zine.languages.len() > 1 {
                ul.languages {
                    @for other in &place.zine.languages {
                        li {
                            a href=(place.to(&issue_file(place.issue.number, other)))
                                lang=(other) title=(text::own_name(other))
                                aria-current=[(other == language).then_some("true")] {
                                (other.to_uppercase())
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Everything about one game: each screenshot, with what you think beside it.
fn game(place: &Place, game: &Game, number: usize) -> Html {
    let (language, written) = (place.language, place.written_in());
    let name = game_name(game, language);
    html! {
        section.game #(number) data-page {
            header {
                (rays())
                p { (text::issue(place.issue.number, language)) }
                h2 { (name) }
            }
            @if !place.is_translated() { p.note { (text::not_translated(language)) } }
            @for (picture, i) in game.pictures.iter().zip(1..) {
                @let file = place.picture(picture);
                article #(format!("{number}-{i}")) {
                    a.picture href=(file) { (screenshot(place, picture, name)) }
                    div.words lang=(written) { (words(&picture.opinion.words)) }
                }
            }
        }
    }
}

/// With its size, so that nothing moves when it arrives.
pub fn screenshot(place: &Place, picture: &Picture, game: &str) -> Html {
    let (width, height) = size_of(&picture.path).unzip();
    html! {
        img src=(place.picture(picture)) alt=(text::screenshot_of(game, place.language))
            width=[width] height=[height] loading="lazy";
    }
}

/// How big a PNG is, which is at its start.
fn size_of(path: &Path) -> Option<(u32, u32)> {
    let mut start = [0; 24];
    std::fs::File::open(path)
        .ok()?
        .read_exact(&mut start)
        .ok()?;
    let number = |at: usize| u32::from_be_bytes(start[at..at + 4].try_into().unwrap_or_default());
    start
        .starts_with(b"\x89PNG")
        .then(|| (number(16), number(20)))
}

/// The page around an issue. `live` is where to ask for changes, and what it shows now.
pub fn whole(title: &str, language: &str, up: &str, live: Option<&str>, content: &Html) -> Html {
    html! {
        (DOCTYPE)
        html lang=(language) {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                title { (title) }
                link rel="icon" href="data:,";
                link rel="stylesheet" href=(format!("{up}style.css"));
                @if live.is_some() {
                    // Nothing in the page may run as a script or bring its own style.
                    meta name="htmx-config"
                        content=r#"{"allowEval":false,"includeIndicatorStyles":false}"#;
                    script src=(format!("{up}htmx.js")) defer {}
                }
                script src=(format!("{up}zine.js")) defer {}
            }
            body { (part(live, content)) }
        }
    }
}

/// Asks for itself every two seconds while it is live, and is replaced if something changed.
pub fn part(live: Option<&str>, content: &Html) -> Html {
    html! {
        div #magazine hx-get=[live] hx-trigger=[live.map(|_| "every 2s")]
            hx-swap=[live.map(|_| "outerHTML show:none")] { (content) }
    }
}

/// For when there is nothing to show.
pub fn nothing_yet() -> Html {
    html! {
        main.nothing {
            h1 { "Your first issue starts here" }
            p { "Nothing is shipped yet. In the studio, press " kbd { "G" }
                ", write what you think of a screenshot, and press " kbd { "Ctrl+Enter" }
                " to ship it. It appears here by itself." }
        }
    }
}

fn words(markdown: &str) -> Html {
    let words = Words::from_markdown(markdown);
    // Lines that belong together make one paragraph or quote.
    let mut parts: Vec<(bool, Vec<&[Run]>)> = Vec::new();
    let mut is_new = true;
    for line in &words.0 {
        if line.text().trim().is_empty() {
            is_new = true;
            continue;
        }
        match parts.last_mut() {
            Some((quote, lines)) if !is_new && *quote == line.quote => lines.push(&line.runs),
            _ => parts.push((line.quote, vec![&line.runs])),
        }
        is_new = false;
    }
    html! {
        @for (quote, lines) in &parts {
            @if *quote { blockquote { p { (broken(lines)) } } } @else { p { (broken(lines)) } }
        }
    }
}

fn broken(lines: &[&[Run]]) -> Html {
    html! {
        @for (i, runs) in lines.iter().enumerate() {
            @if i > 0 { br; }
            @for run in *runs { (styled(run)) }
        }
    }
}

fn styled(run: &Run) -> Html {
    let mut content = html! { (run.text) };
    if run.italic {
        content = html! { em { (content) } };
    }
    if run.bold {
        content = html! { strong { (content) } };
    }
    match &run.link {
        Some(link) if touchstone_opinion::is_web_address(link) => {
            html! { a href=(link) rel="noopener" { (content) } }
        }
        _ => content,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_keep_their_look_and_nothing_else() {
        let html = words("**So** \\<b> good\nand\n\n> *quoted*\n\n[here](https://a.example)");
        assert_eq!(
            html.into_string(),
            "<p><strong>So</strong> &lt;b&gt; good<br>and</p>\
             <blockquote><p><em>quoted</em></p></blockquote>\
             <p><a href=\"https://a.example\" rel=\"noopener\">here</a></p>"
        );
        assert!(
            !words("[x](javascript:alert(1))")
                .into_string()
                .contains("href")
        );
    }
}
