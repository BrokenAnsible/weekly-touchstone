//! Words with bold, italic, links and quotes, kept as Markdown. What is read back is always
//! what was written.

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

/// Words that all look the same.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Run {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Line {
    pub quote: bool,
    pub runs: Vec<Run>,
}

/// Lines as they were typed. An empty one starts a new paragraph.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Words(pub Vec<Line>);

#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// `**bold**`, as people write it.
    Stars,
    /// `<strong>bold</strong>`. Stars do not work everywhere, such as in the middle of a word
    /// next to a quotation mark.
    Tags,
}

impl Words {
    pub fn is_empty(&self) -> bool {
        self.0.iter().all(|line| line.text().trim().is_empty())
    }

    pub fn to_markdown(&self) -> String {
        let tidy = self.tidy();
        let stars = tidy.write(Style::Stars);
        match Self::from_markdown(&stars) == tidy {
            true => stars,
            false => tidy.write(Style::Tags),
        }
    }

    pub fn from_markdown(text: &str) -> Self {
        let mut lines: Vec<Line> = Vec::new();
        let mut now = Run::default();
        let (mut quote, mut bold, mut italic) = (false, 0_u32, 0_u32);
        for event in Parser::new(text) {
            match event {
                Event::Start(Tag::BlockQuote(_)) => quote = true,
                Event::End(TagEnd::BlockQuote(_)) => quote = false,
                Event::Start(Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_)) => {
                    // A quote ends by itself. Two paragraphs need something in between.
                    if lines.last().is_some_and(|last| last.quote == quote) {
                        lines.push(Line {
                            quote,
                            ..Line::default()
                        });
                    }
                    lines.push(Line {
                        quote,
                        ..Line::default()
                    });
                }
                Event::Start(Tag::Strong) => bold += 1,
                Event::End(TagEnd::Strong) => bold -= 1,
                Event::Start(Tag::Emphasis) => italic += 1,
                Event::End(TagEnd::Emphasis) => italic -= 1,
                Event::Start(Tag::Link { dest_url, .. }) => now.link = Some(dest_url.into_string()),
                Event::End(TagEnd::Link) => now.link = None,
                Event::InlineHtml(tag) => match &*tag {
                    "<strong>" => bold += 1,
                    "</strong>" => bold = bold.saturating_sub(1),
                    "<em>" => italic += 1,
                    "</em>" => italic = italic.saturating_sub(1),
                    _ => {}
                },
                Event::HardBreak | Event::SoftBreak => lines.push(Line {
                    quote,
                    ..Line::default()
                }),
                Event::Text(text) | Event::Code(text) => {
                    (now.bold, now.italic) = (bold > 0, italic > 0);
                    now.text = text.into_string();
                    if lines.is_empty() {
                        lines.push(Line::default());
                    }
                    lines.last_mut().expect("there is one").push(&now);
                }
                _ => {}
            }
        }
        Self(lines)
    }

    /// Without what nobody can see: spaces at the ends, more than one empty line, and bold or
    /// links on spaces at the edge of a word.
    fn tidy(&self) -> Self {
        let mut lines: Vec<Line> = Vec::new();
        for line in self.0.iter().map(Line::tidy) {
            if line.runs.is_empty() && lines.last().is_none_or(|last| last.runs.is_empty()) {
                continue;
            }
            lines.push(line);
        }
        while lines.last().is_some_and(|last| last.runs.is_empty()) {
            lines.pop();
        }
        // An empty line belongs to what it separates, and a quote needs none around it.
        let mut out: Vec<Line> = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if line.runs.is_empty() {
                let (before, after) = (&lines[index - 1], &lines[index + 1]);
                if before.quote == after.quote {
                    out.push(Line {
                        quote: before.quote,
                        ..Line::default()
                    });
                }
                continue;
            }
            out.push(line.clone());
        }
        Self(out)
    }

    fn write(&self, style: Style) -> String {
        let mut out = String::new();
        let mut before: Option<&Line> = None;
        for line in &self.0 {
            let mark = if line.quote { "> " } else { "" };
            match before {
                None => {}
                // Quotes and other words must not run into each other.
                Some(before) if before.quote != line.quote => out.push_str("\n\n"),
                Some(before) if before.runs.is_empty() || line.runs.is_empty() => out.push('\n'),
                Some(_) => out.push_str("\\\n"),
            }
            out.push_str(match line.runs.is_empty() {
                true => mark.trim_end(),
                false => mark,
            });
            line.write(style, &mut out);
            before = Some(line);
        }
        out
    }
}

impl Line {
    pub fn text(&self) -> String {
        self.runs.iter().map(|run| run.text.as_str()).collect()
    }

    /// Adds words, in one piece with what is there if they look the same.
    pub fn push(&mut self, run: &Run) {
        if run.text.is_empty() {
            return;
        }
        match self.runs.last_mut() {
            Some(last)
                if (last.bold, last.italic, &last.link) == (run.bold, run.italic, &run.link) =>
            {
                last.text.push_str(&run.text);
            }
            _ => self.runs.push(run.clone()),
        }
    }

    fn tidy(&self) -> Self {
        let mut letters: Vec<Run> = Vec::new();
        for run in &self.runs {
            letters.extend(run.text.chars().map(|letter| Run {
                text: match letter.is_control() {
                    true => " ".into(),
                    false => letter.into(),
                },
                ..run.clone()
            }));
        }
        let blank = |run: &Run| run.text.trim().is_empty();
        let end = letters.iter().rposition(|run| !blank(run));
        letters.truncate(end.map_or(0, |end| end + 1));
        let start = letters.iter().position(|run| !blank(run));
        letters.drain(..start.unwrap_or(0));
        let is_edge = |letters: &[Run], at: usize, same: &dyn Fn(&Run, &Run) -> bool| {
            let goes_on = |step: isize| {
                let mut place = at as isize;
                loop {
                    place += step;
                    match usize::try_from(place).ok().and_then(|at| letters.get(at)) {
                        Some(next) if !same(next, &letters[at]) => return false,
                        Some(next) if blank(next) => {}
                        Some(_) => return true,
                        None => return false,
                    }
                }
            };
            blank(&letters[at]) && !(goes_on(-1) && goes_on(1))
        };
        let before = letters.clone();
        for (at, letter) in letters.iter_mut().enumerate() {
            if is_edge(&before, at, &|a, b| a.bold == b.bold) {
                letter.bold = false;
            }
            if is_edge(&before, at, &|a, b| a.italic == b.italic) {
                letter.italic = false;
            }
            if is_edge(&before, at, &|a, b| a.link == b.link) {
                letter.link = None;
            }
        }
        let mut line = Self {
            quote: self.quote,
            runs: Vec::new(),
        };
        letters.iter().for_each(|letter| line.push(letter));
        line
    }

    fn write(&self, style: Style, out: &mut String) {
        let (bold, italic) = match style {
            Style::Stars => (["**", "**"], ["*", "*"]),
            Style::Tags => (["<strong>", "</strong>"], ["<em>", "</em>"]),
        };
        let mut is_first = true;
        let mut runs = self.runs.iter().peekable();
        while let Some(run) = runs.next() {
            // A link stays whole, whatever is bold inside it.
            let mut inside = vec![run];
            while run.link.is_some()
                && let Some(next) = runs.next_if(|next| next.link == run.link)
            {
                inside.push(next);
            }
            if run.link.is_some() {
                // Right before a link, this would make it a picture.
                if out.ends_with('!') {
                    out.insert(out.len() - 1, '\\');
                }
                out.push('[');
            }
            for run in inside {
                let marks = [(run.bold, &bold), (run.italic, &italic)];
                marks
                    .iter()
                    .filter(|mark| mark.0)
                    .for_each(|mark| out.push_str(mark.1[0]));
                escape(&run.text, is_first, out);
                let back = marks.iter().rev().filter(|mark| mark.0);
                back.for_each(|mark| out.push_str(mark.1[1]));
                is_first = false;
            }
            if let Some(link) = &run.link {
                out.push_str("](<");
                for letter in link.chars() {
                    if matches!(letter, '<' | '>' | '\\' | '&') {
                        out.push('\\');
                    }
                    out.push(letter);
                }
                out.push_str(">)");
            }
        }
    }
}

/// Writes words so that none of them means anything to Markdown.
fn escape(text: &str, is_first: bool, out: &mut String) {
    // Such as `1. ` at the start of a line, which would be a list.
    let number = text.trim_start_matches(|c: char| c.is_ascii_digit());
    let dot = (is_first && number.len() < text.len()).then(|| text.len() - number.len());
    for (at, letter) in text.char_indices() {
        let always = matches!(letter, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '&');
        let at_start = is_first && at == 0 && matches!(letter, '#' | '+' | '-' | '=' | '~');
        let after_number = dot == Some(at) && matches!(letter, '.' | ')');
        if always || at_start || after_number {
            out.push('\\');
        }
        out.push(letter);
    }
}

/// Whether a link can go on a website. Others could run something on the reader's computer.
pub fn is_web_address(link: &str) -> bool {
    let rest = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"));
    rest.is_some_and(|rest| rest.len() > 3 && rest.contains('.'))
        && !link.contains(|c: char| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str) -> Run {
        Run {
            text: text.into(),
            ..Run::default()
        }
    }

    fn bold(text: &str) -> Run {
        Run {
            bold: true,
            ..run(text)
        }
    }

    fn line(runs: Vec<Run>) -> Line {
        Line { quote: false, runs }
    }

    #[test]
    fn it_reads_like_markdown() {
        let link = Run {
            link: Some("https://example.com/a?b=1&c=2".into()),
            ..run("this clip")
        };
        let words = Words(vec![
            line(vec![run("I "), bold("love "), run("this boss. See "), link]),
            line(vec![run("Second line")]),
            line(vec![]),
            line(vec![run("1. not a list, 5*4_3 <b>")]),
            Line {
                quote: true,
                runs: vec![run("Git gud")],
            },
        ]);
        assert_eq!(
            words.to_markdown(),
            "I **love** this boss. See [this clip](<https://example.com/a?b=1\\&c=2>)\\\n\
             Second line\n\n\
             1\\. not a list, 5\\*4\\_3 \\<b\\>\n\n\
             > Git gud"
        );
    }

    #[test]
    fn nothing_visible_is_nothing() {
        assert!(Words(vec![line(vec![run("  ")]), line(vec![])]).is_empty());
        assert_eq!(Words(vec![line(vec![bold(" ")])]).to_markdown(), "");
        assert_eq!(Words::from_markdown(""), Words::default());
    }

    #[test]
    fn what_is_read_is_what_was_written() {
        let pieces = [
            "a",
            "B",
            " ",
            "  ",
            "*",
            "**",
            "_",
            "\"",
            "'",
            "(",
            ")",
            "!",
            "[",
            "]",
            "<",
            ">",
            "#",
            "# ",
            "-",
            "- ",
            "+ ",
            "1",
            "1. ",
            "2) ",
            "=",
            "---",
            "~~~",
            "`",
            "```",
            "\\",
            "&",
            "&amp;",
            "&#42;",
            "|",
            "é",
            "日本",
            "🎮",
            ".",
            ":",
            "\t",
            "https://a.bc",
            "!",
            "    ",
            "<em>",
            "</strong>",
            "\u{a0}",
            "\u{3000}",
        ];
        let mut random = fastrand::Rng::with_seed(7);
        for _ in 0..40_000 {
            let mut lines = Vec::new();
            for _ in 0..random.usize(0..5) {
                let quote = random.u8(0..4) == 0;
                let runs = (0..random.usize(0..5)).map(|_| Run {
                    text: (0..random.usize(0..5))
                        .map(|_| *random.choice(&pieces).unwrap())
                        .collect(),
                    bold: random.bool(),
                    italic: random.bool(),
                    link: (random.u8(0..5) == 0)
                        .then(|| "https://a.bc/x_(y)*?q=<1>&amp;r\\".to_string()),
                });
                let runs = runs.collect();
                lines.push(Line { quote, runs });
            }
            let words = Words(lines);
            let text = words.to_markdown();
            let read = Words::from_markdown(&text);
            assert_eq!(read, words.tidy(), "{text:?}");
            assert_eq!(read.to_markdown(), text);
        }
    }

    #[test]
    fn only_web_addresses_are_links() {
        assert!(is_web_address("https://youtu.be/abc"));
        for wrong in [
            "javascript:alert(1)",
            "https://",
            "youtu.be/abc",
            "http://a b.c",
        ] {
            assert!(!is_web_address(wrong), "{wrong}");
        }
    }
}
