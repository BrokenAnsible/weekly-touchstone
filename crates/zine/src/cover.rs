//! The cover of an issue, which is its first page.

use maud::{Html, html};
use touchstone_opinion::Picture;

use crate::issue::Game;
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

pub fn cover(place: &Place, art: &Art) -> Html {
    let (zine, issue, language) = (place.zine, place.issue, place.language);
    let Some((main, others)) = issue.games.split_first() else {
        return html! {};
    };
    // Without a name, the words have to do.
    let opening = &main.pictures[0].opinion.words;
    let (title, under) = match &main.name {
        Some(name) => (name.clone(), Some(text::headline(opening, 80))),
        None => (text::headline(opening, 60), None),
    };
    let name = zine.say(&zine.name, language).unwrap_or_default();
    if let Art::Finished(file) = art {
        return html! {
            div.finished {
                h1 { img src=(place.to(file)) alt=(format!("{name}: {title}")); }
            }
        };
    }

    // Every other game first, and then more about all of them.
    let first = |game: &'_ Game, page: usize| (page, 0, game.pictures[0].clone());
    let firsts = others.iter().zip(3..).map(|(game, page)| first(game, page));
    let more = issue.games.iter().zip(2..).flat_map(|(game, page)| {
        let rest = game.pictures.iter().enumerate().skip(1);
        rest.map(move |(i, picture)| (page, i, picture.clone()))
    });
    let mut stories = firsts.chain(more);
    let side = stories.next();
    let left: Vec<_> = stories.take(3).collect();
    let card = |(page, i, picture): &(usize, usize, Picture), longest| {
        let words = text::headline(&picture.opinion.words, longest);
        let game = &issue.games[page - 2];
        let sideways = language == "ja" && !text::is_japanese(&words);
        html! {
            a.card.sideways[sideways] href=(format!("#{page}-{}", i + 1)) {
                span.label { (game_name(game, language)) }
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
                    div.shot { (screenshot(place, &main.pictures[0], game_name(main, language))) }
                }
            }
            a.main href="#2" {
                h1 { (title) }
                @if let Some(under) = &under { p lang=(place.written_in()) { (under) } }
            }
            div.left { @for story in &left { (card(story, 38)) } }
            div.right { @if let Some(story) = &side { (card(story, 60)) } }
            dl.numbers {
                @for (value, what) in numbers.iter().filter(|(value, _)| *value > 0) {
                    div { dt { (what) } dd { (value) } }
                }
            }
        }
    }
}

pub fn game_name<'a>(game: &'a Game, language: &'a str) -> &'a str {
    match &game.name {
        Some(name) => name,
        None => text::no_game(language),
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
