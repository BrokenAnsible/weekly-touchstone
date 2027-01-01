//! Small drawings. What a mark says when you point at it is part of the picture, so there
//! is no script for it.

use maud::{Html, html};

use crate::page::{kbps, length};
use crate::streams::Stream;
use crate::totals::Bucket;

const WIDTH: f64 = 920.0;
const LEFT: f64 = 52.0;
const TOP: f64 = 22.0;
/// The widest a label gets, so that it can stay inside the picture.
const TIP: f64 = 190.0;

/// Bars for the time recorded and streamed.
pub fn time(buckets: &[Bucket]) -> Html {
    const HEIGHT: f64 = 150.0;
    let most = buckets.iter().map(|b| b.recorded.max(b.streamed)).max();
    let (top, step, unit, name) = time_scale(most.unwrap_or(0));
    let slot = (WIDTH - LEFT) / buckets.len().max(1) as f64;
    let bar = ((slot - 8.0) / 2.0).clamp(2.0, 20.0);
    let y = |value: f64| TOP + HEIGHT * (1.0 - value / top);
    // As many names as there is room for.
    let every = (70.0 / slot).ceil().max(1.0) as usize;
    html! {
        svg viewBox=(format!("0 0 {WIDTH} {}", TOP + HEIGHT + 24.0)) role="img"
            aria-label="Time recorded and streamed" {
            @for line in 0..=(top / step).round() as usize {
                @let value = line as f64 * step;
                line.grid x1=(LEFT) x2=(WIDTH) y1=(y(value)) y2=(y(value)) {}
                text x=(LEFT - 8.0) y=(y(value) + 4.0) text-anchor="end" { (value) " " (name) }
            }
            @for (index, bucket) in buckets.iter().enumerate() {
                @let middle = LEFT + slot * (index as f64 + 0.5);
                @let values = [(bucket.recorded, "one", -bar - 1.0), (bucket.streamed, "two", 1.0)];
                g.hit {
                    rect.area x=(middle - slot / 2.0) y=(TOP) width=(slot) height=(HEIGHT) {}
                    @for (seconds, class, offset) in values {
                        @if seconds > 0 {
                            @let tip = y(seconds as f64 / unit).min(TOP + HEIGHT - 2.0);
                            path class=(class) d=(column(middle + offset, tip, bar, TOP + HEIGHT)) {}
                        }
                    }
                    (label(middle, &[
                        &bucket.name,
                        &format!("Recorded {}", length(bucket.recorded)),
                        &format!("Streamed {}", length(bucket.streamed)),
                    ]))
                }
                @if index % every == 0 {
                    text x=(middle) y=(TOP + HEIGHT + 17.0) text-anchor="middle" { (bucket.name) }
                }
            }
        }
    }
}

/// A line with the speed of each minute, and what was asked for.
pub fn speed(stream: &Stream) -> Html {
    let goal = stream.bitrate.filter(|goal| *goal > 0);
    line(
        &stream.minutes,
        "Speed in each minute",
        "",
        goal,
        &|speed| kbps(Some(speed)),
    )
}

/// A line with how many people were watching.
pub fn viewers(stream: &Stream) -> Html {
    let words = |count: i64| format!("{} watching", thousands(count));
    line(&stream.viewers, "People watching", "second", None, &words)
}

/// A line through values over time, in seconds from the start.
fn line(
    points: &[(i64, i64)],
    about: &str,
    class: &str,
    goal: Option<i64>,
    words: &dyn Fn(i64) -> String,
) -> Html {
    const HEIGHT: f64 = 140.0;
    let most = points.iter().map(|(_, value)| *value).chain(goal).max();
    let most = most.unwrap_or(0).max(1) as f64;
    let step = clean_step(most);
    let top = (most / step).ceil() * step;
    let first = points.first().map_or(0, |first| first.0);
    let last = points.last().map_or(1, |last| last.0);
    let span = (last - first).max(1) as f64;
    let x = |second: i64| LEFT + 8.0 + (WIDTH - LEFT - 16.0) * (second - first) as f64 / span;
    let y = |value: i64| TOP + HEIGHT * (1.0 - value as f64 / top);
    let path: Vec<String> = points
        .iter()
        .map(|(second, value)| format!("{:.1},{:.1}", x(*second), y(*value)))
        .collect();
    let slot = (WIDTH - LEFT - 16.0) / (points.len().max(2) - 1) as f64;
    html! {
        svg class=(class) viewBox=(format!("0 0 {WIDTH} {}", TOP + HEIGHT + 24.0)) role="img"
            aria-label=(about) {
            @for line in 0..=(top / step).round() as i64 {
                @let value = line * step as i64;
                line.grid x1=(LEFT) x2=(WIDTH) y1=(y(value)) y2=(y(value)) {}
                text x=(LEFT - 8.0) y=(y(value) + 4.0) text-anchor="end" { (thousands(value)) }
            }
            @if let Some(goal) = goal {
                line.goal x1=(LEFT) x2=(WIDTH) y1=(y(goal)) y2=(y(goal)) {}
                text x=(WIDTH) y=(y(goal) + 14.0) text-anchor="end" {
                    "picture set to " (thousands(goal))
                }
            }
            polyline.path points=(path.join(" ")) {}
            @for (second, value) in points {
                g.hit {
                    rect.area x=(x(*second) - slot / 2.0) y=(TOP) width=(slot) height=(HEIGHT) {}
                    g.tip {
                        line.cross x1=(x(*second)) x2=(x(*second)) y1=(TOP) y2=(TOP + HEIGHT) {}
                        circle.dot cx=(x(*second)) cy=(y(*value)) r="5" {}
                    }
                    (label(x(*second), &[&format!("{} in", length(*second)), &words(*value)]))
                }
            }
            text x=(LEFT + 8.0) y=(TOP + HEIGHT + 17.0) { (length(first)) }
            text x=(WIDTH) y=(TOP + HEIGHT + 17.0) text-anchor="end" { (length(last)) }
        }
    }
}

/// What shows while you point at something.
fn label(middle: f64, lines: &[&str]) -> Html {
    let left = (middle - TIP / 2.0).clamp(LEFT, WIDTH - TIP);
    let height = lines.len() as f64 * 15.0 + 10.0;
    html! {
        g.tip pointer-events="none" {
            rect.back x=(left) y=(TOP - 16.0) width=(TIP) height=(height) rx="6" {}
            @for (row, line) in lines.iter().enumerate() {
                text x=(left + 10.0) y=(TOP + row as f64 * 15.0) { (line) }
            }
        }
    }
}

/// A bar that is round at the top only.
fn column(x: f64, top: f64, width: f64, bottom: f64) -> String {
    let round = 4.0_f64.min(width / 2.0).min(bottom - top);
    format!(
        "M{x:.1} {bottom:.1}V{:.1}Q{x:.1} {top:.1} {:.1} {top:.1}H{:.1}Q{right:.1} {top:.1} {right:.1} {:.1}V{bottom:.1}Z",
        top + round,
        x + round,
        x + width - round,
        top + round,
        right = x + width,
    )
}

/// The highest line, the distance between lines, and the seconds in one unit and its name.
fn time_scale(most: i64) -> (f64, f64, f64, &'static str) {
    let (unit, name) = match most {
        ..60 => (1.0, "s"),
        60..3600 => (60.0, "min"),
        _ => (3600.0, "h"),
    };
    let most = (most as f64 / unit).max(1.0);
    let step = clean_step(most);
    ((most / step).ceil() * step, step, unit, name)
}

/// 1, 2 or 5 with zeros, for two to five lines.
fn clean_step(most: f64) -> f64 {
    let rough = most / 4.0;
    let size = 10_f64.powf(rough.log10().floor()).max(1.0);
    let found = [1.0, 2.0, 5.0, 10.0].map(|step| step * size);
    found
        .into_iter()
        .find(|step| *step >= rough)
        .unwrap_or(size)
}

pub fn thousands(number: i64) -> String {
    let digits = number.abs().to_string();
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    match number < 0 {
        true => format!("-{out}"),
        false => out,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lines_are_round_numbers() {
        assert_eq!(time_scale(30 * 60), (30.0, 10.0, 60.0, "min"));
        assert_eq!(time_scale(7 * 3600), (8.0, 2.0, 3600.0, "h"));
        assert_eq!(time_scale(0), (1.0, 1.0, 1.0, "s"));
        assert_eq!(clean_step(4700.0), 2000.0);
    }

    #[test]
    fn long_numbers_are_split() {
        assert_eq!(thousands(4513), "4,513");
        assert_eq!(thousands(513), "513");
        assert_eq!(thousands(1_234_567), "1,234,567");
    }
}
