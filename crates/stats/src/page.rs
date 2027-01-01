//! What the page looks like.

use std::path::Path;

use maud::{DOCTYPE, Html, html};

use crate::chart::{self, thousands};
use crate::streams::{Ending, Stream};
use crate::totals::{Filter, History, Period, Totals, is_same};

/// How many streams are listed before you ask for more.
const FIRST: usize = 15;

/// The page around `content`.
pub fn whole(content: &Html) -> Html {
    html! {
        (DOCTYPE)
        html lang="en" {
            head {
                meta charset="utf-8";
                meta name="viewport" content="width=device-width, initial-scale=1";
                // Nothing in the page may run as a script or bring its own style.
                meta name="htmx-config" content=r#"{"allowEval":false,"includeIndicatorStyles":false,"historyCacheSize":0}"#;
                title { "Weekly Touchstone: your statistics" }
                link rel="icon" href="data:,";
                link rel="stylesheet" href="/style.css";
                script src="/htmx.js" defer {}
            }
            body { main #page { (content) } }
        }
    }
}

pub fn nothing_yet() -> Html {
    html! {
        h1 { "Your statistics" }
        section { p { "Nothing here yet. Record or stream something, then come back." } }
    }
}

/// An address on this page.
fn address(filter: &Filter, all: bool) -> String {
    let mut address = format!("/?period={}", filter.period.key());
    if let Some(tag) = &filter.tag {
        address.push_str("&tag=");
        address.push_str(&encode(tag));
    }
    if all {
        address.push_str("&streams=all");
    }
    address
}

fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' => {
                char::from(byte).to_string()
            }
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

/// A link that swaps the page. It works without a script too.
fn link(to: &str, content: &Html, current: bool, class: Option<&str>) -> Html {
    html! {
        a href=(to) hx-get=(to) hx-target="#page" hx-push-url="true" class=[class]
            aria-current=[current.then_some("true")] { (content) }
    }
}

pub fn content(history: &History, filter: &Filter, all: bool) -> Html {
    let totals = history.totals(filter);
    html! {
        h1 {
            @match &filter.tag {
                Some(tag) => (tag),
                None => "Your statistics",
            }
        }
        nav {
            @for period in Period::EVERY {
                @let to = Filter { period, ..filter.clone() };
                (link(&address(&to, false), &html! { (period.name()) }, period == filter.period, None))
            }
            @if filter.tag.is_some() {
                @let to = Filter { tag: None, ..filter.clone() };
                (link(&address(&to, false), &html! { "Show everything" }, false, Some("tag")))
            }
        }
        (tiles(&totals))
        @if !totals.buckets.is_empty() { (over_time(&totals)) }
        (streams(history, filter, &totals, all))
        @if !totals.tags.is_empty() { (tags(filter, &totals)) }
        @if filter.tag.is_none() { (small_things(&totals)) }
    }
}

fn tiles(totals: &Totals) -> Html {
    let count = totals.streams.len();
    let tiles = [
        (
            "Recorded",
            length(totals.recorded),
            plural(totals.recordings, "recording"),
        ),
        ("Streamed", length(totals.streamed), plural(count, "stream")),
        (
            "Clips",
            thousands(totals.clips as i64),
            format!("{} tossed", totals.tossed),
        ),
        (
            "Screenshots",
            thousands(totals.screenshots as i64),
            String::new(),
        ),
    ];
    html! {
        div.tiles {
            @for (name, value, more) in &tiles {
                div.tile { span.quiet { (name) } b { (value) } span.quiet { (more) } }
            }
        }
    }
}

fn over_time(totals: &Totals) -> Html {
    html! {
        section {
            h2 { "Time" }
            div.legend {
                span { i.a {} "Recorded" }
                span { i.b {} "Streamed" }
            }
            div.scroll { (chart::time(&totals.buckets)) }
            details {
                summary { "As a table" }
                div.scroll { table {
                    thead { tr { th { "When" } th.n { "Recorded" } th.n { "Streamed" } } }
                    tbody {
                        @for bucket in &totals.buckets {
                            tr {
                                td { (bucket.name) }
                                td.n { (length(bucket.recorded)) }
                                td.n { (length(bucket.streamed)) }
                            }
                        }
                    }
                } }
            }
        }
    }
}

fn streams(history: &History, filter: &Filter, totals: &Totals, all: bool) -> Html {
    let count = totals.streams.len();
    let shown = if all { count } else { count.min(FIRST) };
    let has_viewers = totals
        .streams
        .iter()
        .any(|stream| !stream.viewers.is_empty());
    html! {
        section {
            h2 { "Streams" }
            @if count == 0 {
                p.quiet { "No streams here." }
            } @else {
                div.scroll { table {
                    thead { tr {
                        th { "Service" } th.n { "Streams" } th.n { "Time" }
                        th.n { "Average speed" } th.n { "Sent" }
                    } }
                    tbody {
                        @for service in &totals.services {
                            tr {
                                td { (service.name) }
                                td.n { (service.streams) }
                                td.n { (length(service.seconds)) }
                                td.n { (kbps(service.average_kbps)) }
                                td.n { (size(service.bytes)) }
                            }
                        }
                    }
                } }
            }
            @if totals.not_connected > 0 {
                p.quiet {
                    (plural(totals.not_connected, "more try")) " never connected, so "
                    (if totals.not_connected == 1 { "it does" } else { "they do" })
                    " not count."
                }
            }
        }
        @if count > 0 {
            section {
                h2 { "Every stream" }
                div.scroll { table {
                    thead { tr {
                        th { "When" } th { "Service" } th.n { "Length" } th.n { "Average speed" }
                        @if has_viewers { th.n { "Viewers" } }
                        th { "Tags" } th { "How it went" } th {}
                    } }
                    tbody {
                        @for stream in &totals.streams[..shown] { (row(history, stream, has_viewers)) }
                    }
                } }
                @if shown < count {
                    p { (link(&address(filter, true), &html! { "Show all " (count) }, false, None)) }
                }
            }
        }
    }
}

fn row(history: &History, stream: &Stream, has_viewers: bool) -> Html {
    let place = format!("stream-{}", stream.id);
    html! {
        tr {
            td { (history.local(stream.at).strftime("%b %-d, %Y  %-I:%M %p").to_string()) }
            td { (stream.service) }
            td.n { (length(stream.seconds)) }
            td.n { (kbps(stream.average_kbps)) }
            @if has_viewers {
                td.n { @if let Some(average) = stream.average_viewers() { (average) } }
            }
            td.wide { (stream.tags.join(", ")) }
            td.wide { (how_it_went(stream)) }
            td {
                a href=(format!("/stream/{}", stream.id)) hx-get=(format!("/stream/{}", stream.id))
                    hx-target=(format!("#{place}")) { "Details" }
            }
        }
        tr { td #(place) colspan="8" {} }
    }
}

fn how_it_went(stream: &Stream) -> Html {
    let mut notes = Vec::new();
    if stream.drops > 0 {
        notes.push(format!("lost the connection {}", times(stream.drops)));
    }
    if stream.slow_seconds > 0 {
        notes.push(format!(
            "connection too slow for {}",
            length(stream.slow_seconds)
        ));
    }
    if stream.silent_seconds > 0 {
        notes.push(format!(
            "device paused for {}",
            length(stream.silent_seconds)
        ));
    }
    if stream.lost_pictures > 0 {
        notes.push(format!("{} pictures lost", thousands(stream.lost_pictures)));
    }
    let notes = notes.join(", ");
    html! {
        @match &stream.ending {
            Ending::NotYet => { span.live { "LIVE" } " " }
            Ending::CutOff => { span.bad { "The app stopped before it ended" } " " }
            Ending::Failed(why) => { span.bad { "Ended by itself: " (why) } " " }
            Ending::Chosen => {}
        }
        @if !notes.is_empty() {
            span.quiet { (first_up(&notes)) }
        } @else if stream.ending == Ending::Chosen {
            span.quiet { "Good" }
        }
    }
}

/// More about one stream.
pub fn details(stream: &Stream) -> Html {
    let quality = stream.height.zip(stream.fps);
    let speeds = || stream.minutes.iter().map(|(_, kbps)| *kbps);
    html! {
        div.facts {
            @if let Some(source) = &stream.source { span { span.quiet { "Started on " } (source) } }
            @if let Some((height, fps)) = quality {
                span { span.quiet { "Quality " } (height) "p, " (fps) " fps" }
            }
            span { span.quiet { "Sent " } (size(stream.bytes)) }
            @if let (Some(least), Some(most)) = (speeds().min(), speeds().max()) {
                span { span.quiet { "Slowest minute " } (kbps(Some(least))) }
                span { span.quiet { "Fastest minute " } (kbps(Some(most))) }
            }
            @if let Some((average, most)) = stream.average_viewers().zip(stream.most_viewers()) {
                span { span.quiet { "Viewers " } (average) " on average, " (most) " at most" }
            }
            @if let Some(likes) = stream.likes { span { span.quiet { "Likes " } (likes) } }
            @if let Some((before, after)) = stream.followers {
                span { span.quiet { "Followers " } (after) " (" (format!("{:+}", after - before)) ")" }
            }
            a href="/" hx-get="/close" hx-target=(format!("#stream-{}", stream.id)) { "Close" }
        }
        @if stream.minutes.len() > 1 {
            p.quiet { "Speed in each minute, in kbit/s" }
            div.scroll { (chart::speed(stream)) }
            @if stream.viewers.len() > 1 {
                p.quiet { "People watching" }
                div.scroll { (chart::viewers(stream)) }
            }
        } @else if stream.height.is_none() {
            p.quiet { "This stream is from before the speed of each minute was saved." }
        } @else {
            p.quiet { "It was too short for a picture of its speed." }
        }
    }
}

fn tags(filter: &Filter, totals: &Totals) -> Html {
    html! {
        section {
            h2 { "Your tags" }
            div.scroll { table {
                thead { tr {
                    th { "Tag" } th.n { "Recorded" } th.n { "Streamed" } th.n { "Clips" }
                    th.n { "Screenshots" }
                } }
                tbody {
                    @for tag in &totals.tags {
                        @let current = filter.tag.as_ref().is_some_and(|name| is_same(name, &tag.name));
                        @let to = Filter { tag: Some(tag.name.clone()), ..filter.clone() };
                        tr {
                            td {
                                @if current { b { (tag.name) } }
                                @else { (link(&address(&to, false), &html! { (tag.name) }, false, None)) }
                            }
                            td.n { (length(tag.recorded)) }
                            td.n { (length(tag.streamed)) }
                            td.n { (tag.clips) }
                            td.n { (tag.screenshots) }
                        }
                    }
                }
            } }
        }
    }
}

fn small_things(totals: &Totals) -> Html {
    if totals.song.is_none() && totals.mood.is_none() && totals.commercials == 0 {
        return html! {};
    }
    html! {
        section {
            h2 { "Small things" }
            div.facts {
                @if let Some((song, count)) = &totals.song {
                    @let name = Path::new(song).file_stem().unwrap_or_default().to_string_lossy();
                    span { span.quiet { "Most played song " } (name) ", " (times(*count)) }
                }
                @if let Some((mood, count)) = &totals.mood {
                    span { span.quiet { "Favorite mood " } (mood) ", " (times(*count)) }
                }
                @if totals.commercials > 0 {
                    span { span.quiet { "Commercials played " } (totals.commercials) }
                }
            }
        }
    }
}

/// Such as `14 h 20 min`.
pub fn length(seconds: i64) -> String {
    match (seconds / 3600, seconds / 60 % 60) {
        (0, 0) if seconds == 0 => "0 min".into(),
        (0, 0) => format!("{seconds} s"),
        (0, minutes) => format!("{minutes} min"),
        (hours, 0) => format!("{hours} h"),
        (hours, minutes) => format!("{} h {minutes} min", thousands(hours)),
    }
}

pub fn kbps(speed: Option<i64>) -> String {
    match speed {
        Some(speed) => format!("{} kbit/s", thousands(speed)),
        None => "not known".into(),
    }
}

fn size(bytes: i64) -> String {
    match bytes {
        ..1_000_000_000 => format!("{} MB", bytes / 1_000_000),
        _ => format!("{:.1} GB", bytes as f64 / 1e9),
    }
}

fn plural(count: usize, what: &str) -> String {
    match (count, what.strip_suffix('y')) {
        (1, _) => format!("1 {what}"),
        (_, Some(start)) => format!("{count} {start}ies"),
        _ => format!("{count} {what}s"),
    }
}

fn times(count: usize) -> String {
    match count {
        1 => "once".into(),
        2 => "twice".into(),
        _ => format!("{count} times"),
    }
}

fn first_up(text: &str) -> String {
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_reads_well() {
        assert_eq!(length(45), "45 s");
        assert_eq!(length(0), "0 min");
        assert_eq!(length(3600), "1 h");
        assert_eq!(length(51_600), "14 h 20 min");
        assert_eq!(kbps(Some(4513)), "4,513 kbit/s");
        assert_eq!(size(2_140_000_000), "2.1 GB");
        assert_eq!(plural(2, "more try"), "2 more tries");
    }

    #[test]
    fn a_tag_cannot_break_out_of_the_page() {
        let filter = Filter {
            tag: Some("<b>\"&x".into()),
            ..Filter::default()
        };
        assert_eq!(address(&filter, false), "/?period=all&tag=%3Cb%3E%22%26x");
        let shown = link("/", &html! { "<b>" }, false, None).into_string();
        assert!(shown.contains("&lt;b&gt;"));
    }
}
