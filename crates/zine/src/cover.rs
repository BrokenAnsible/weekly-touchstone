//! The cover of an issue, which is its first page.

use maud::{Html, html};
use touchstone_opinion::Words;

use crate::issue::Article;
use crate::page::{Place, screenshot};
use crate::text;

/// What is on the cover beside the words.
pub enum Art {
    /// A finished picture, which already has the words in it.
    Finished(String),
    Avatar(String),
    /// Without any art, the big story brings a screenshot.
    Screenshot,
}

/// `friend` is a second picture, beside the first.
pub fn cover(place: &Place, art: &Art, friend: Option<&str>) -> Html {
    let (zine, issue, language) = (place.zine, place.issue, place.language);
    let Some((main, others)) = issue.articles.split_first() else {
        return html! {};
    };
    let (title, rest) = title_and_words(main, language);
    // A game without a name has to do with the words.
    let (title, under) = match (&main.headline, &main.about) {
        (Some(headline), _) => (title, Some(headline.promo.clone())),
        (None, None) if !main.is_interview => (text::headline(&rest, 60), None),
        _ => (title, Some(text::headline(&rest, 80))),
    };
    let is_long = text::width(&title) > 48;
    let under = under.filter(|under| !under.is_empty() && !is_long);
    let name = zine.say(&zine.name, language).unwrap_or_default();
    if let Art::Finished(file) = art {
        return html! {
            div.finished {
                h1 { img src=(place.to(file)) alt=(format!("{name}: {title}")); }
            }
        };
    }

    // Every other article first, and then more about all of them.
    let firsts = others.iter().zip(3..).map(|(_, page)| (page, 0));
    let more = issue.articles.iter().zip(2..).flat_map(|(article, page)| {
        let rest = 1..article.pictures.len();
        rest.map(move |i| (page, i))
    });
    let mut stories = firsts.chain(more);
    // A tall box needs the room of the last card, which goes to the right.
    let has_label = main.is_interview || main.headline.is_some();
    let needs_room = |under: &String| has_label || text::width(under) > 50;
    let is_tall = text::width(&title) > 24 || under.as_ref().is_some_and(needs_room);
    let side = stories.next();
    let left: Vec<_> = stories.by_ref().take(if is_tall { 2 } else { 3 }).collect();
    let below = stories.next().filter(|_| is_tall);
    let card = |(page, i): &(usize, usize), longest| {
        let article = &issue.articles[page - 2];
        let words = match (article.is_interview, i) {
            (true, 0) => title_and_words(article, language).0,
            (false, 0) if article.headline.is_some() => title_and_words(article, language).0,
            _ => text::headline(
                &Words::from_markdown(&article.pictures[*i].opinion.words),
                longest,
            ),
        };
        let sideways = language == "ja" && !text::is_japanese(&words);
        html! {
            a.card.sideways[sideways] href=(format!("#{page}-{}", i + 1)) {
                span.label { (label(article, language)) }
                h2 lang=(place.written_in()) { (words) }
            }
        }
    };
    let hours = (issue.seconds + 1800) / 3600;
    let (clips, opinions) = (issue.clips as i64, issue.opinions() as i64);
    let numbers = [
        (hours, text::hours(language, hours)),
        (clips, text::clips(language, clips)),
        (opinions, text::opinions(language, opinions)),
    ];
    html! {
        div.cover {
            (rays())
            header {
                (logo(zine.say(&zine.top, language), name, language))
                p.facts {
                    @if let Some(slogan) = zine.say(&zine.slogan, language) { span { (slogan) } }
                    span {
                        (text::issue(issue.number, language))
                        (if language == "ja" { "　" } else { ", " })
                        (text::day(place.day, language))
                    }
                }
            }
            @match art {
                Art::Avatar(file) => {
                    img.avatar src=(place.to(file))
                        alt=(zine.say(&zine.avatar_is, language).unwrap_or_default());
                }
                _ => {
                    div.shot { (screenshot(place, &main.pictures[0], &title)) }
                }
            }
            @if let Some(friend) = friend { img.friend src=(place.to(friend)) alt=""; }
            a.main.interview[main.is_interview] href="#2" {
                // The game is in the title, unless you wrote another one.
                @if has_label {
                    span.label { (label(main, language)) }
                }
                h1.long[is_long] { (title) }
                @if let Some(under) = &under { p lang=(place.written_in()) { (under) } }
            }
            div.left { @for story in &left { (card(story, 38)) } }
            div.right {
                @if let Some(story) = &side { (card(story, 60)) }
                @if let Some(story) = &below { div.below { (card(story, 38)) } }
            }
            dl.numbers {
                @for (value, what) in numbers.iter().filter(|(value, _)| *value > 0) {
                    div { dt { (what) } dd { (value) } }
                }
            }
        }
    }
}

/// What a page is called, and what you wrote about its first picture. The first line about an
/// interview is its title.
pub fn title_and_words(article: &Article, language: &str) -> (String, Words) {
    let words = &article.pictures[0].opinion.words;
    let about = article.about.clone();
    match article.is_interview {
        true => {
            let (title, rest) = text::split_title(words);
            let title = title.or(about);
            (
                title.unwrap_or_else(|| text::interview(language).into()),
                rest,
            )
        }
        false => {
            let title = article
                .headline
                .as_ref()
                .map(|headline| headline.title.clone());
            let title = title.or(about);
            let title = title.unwrap_or_else(|| text::no_game(language).into());
            (title, Words::from_markdown(words))
        }
    }
}

/// What kind of article it is, or its game.
pub fn label<'a>(article: &'a Article, language: &'a str) -> &'a str {
    match (&article.about, article.is_interview) {
        (_, true) => text::interview(language),
        (Some(name), _) => name,
        (None, _) => text::no_game(language),
    }
}

/// English has filled letters, and Japanese has an outline.
fn logo(top: Option<&str>, name: &str, language: &str) -> Html {
    let japanese = language == "ja";
    let letters = name.chars().count().max(1) as f64;
    // As big as fits above the picture.
    let (left, room, widest, tallest) = match japanese {
        true => (124., 650., 1., 212.),
        false => (20., 768., 0.47, 190.),
    };
    let size = f64::min(room / letters / widest, tallest);
    let width = (size * widest * letters).round();
    let line = if japanese { 232. } else { 216. };
    let text = |class: &str, by: f64| {
        html! {
            text.(class) x=(left + by) y=(line + by) font-size=(size.round())
                textLength=(width) lengthAdjust="spacingAndGlyphs" { (name) }
        }
    };
    html! {
        svg.logo viewBox="0 0 820 270" role="img"
            aria-label=(format!("{} {name}", top.unwrap_or_default()).trim()) {
            g.name { (text("shade", 7.)) (text("edge", 0.)) (text("gap", 0.)) (text("fill", 0.)) }
            @if let Some(top) = top {
                @if japanese {
                    rect.box x="14" y="62" width="96" height="186" {}
                    @let chars: Vec<char> = top.chars().collect();
                    @let size = f64::min(76., 172. / chars.len() as f64);
                    @let step = 186. / chars.len() as f64;
                    @for (i, letter) in chars.iter().enumerate() {
                        text.boxed x="62" font-size=(size) text-anchor="middle"
                            y=(62. + step * (i as f64 + 0.5) + size * 0.36) { (letter) }
                    }
                } @else {
                    g.top transform="rotate(-6 120 80)" {
                        text.shade x="20" y="84" { (top) }
                        text.fill x="20" y="84" { (top) }
                    }
                }
            }
        }
    }
}

/// Rays from behind the picture, and stripes in two corners.
pub fn rays() -> Html {
    const RAYS: &str = "M950 470L700-40H860ZM950 470L1010-40H1180ZM950 470L1360-40H1640Z\
        M950 470L1640 150V330ZM950 470L1640 500V690ZM950 470L1560 940H1290ZM950 470L1090 940H900Z\
        M950 470L700 940H440ZM950 470L100 940H-40V740ZM950 470L-40 560V380Z\
        M950 470L-40 190V-40H260Z";
    html! {
        svg.rays viewBox="0 0 1600 900" preserveAspectRatio="xMidYMid slice" aria-hidden="true" {
            path.ray d=(RAYS) {}
            g.stripes {
                path.one d="M0 0H395L0 395ZM1600 590V900H1290Z" {}
                path.two d="M418 0H446L0 446V418ZM1600 540V568L1268 900H1240Z" {}
                path.three d="M462 0H484L0 484V462ZM1600 502V524L1224 900H1202Z" {}
            }
        }
    }
}
