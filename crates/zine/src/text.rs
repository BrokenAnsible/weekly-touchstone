//! What the magazine says by itself, in every language it knows.

use jiff::civil::Date;
use touchstone_opinion::Words;

/// The first is for Japanese, and the second for everything else.
fn pick<'a>(language: &str, japanese: &'a str, other: &'a str) -> &'a str {
    if language == "ja" { japanese } else { other }
}

pub fn hours(language: &str, count: i64) -> &str {
    pick(language, "時間", if count == 1 { "hour" } else { "hours" })
}

pub fn clips(language: &str, count: i64) -> &str {
    pick(
        language,
        "クリップ",
        if count == 1 { "clip" } else { "clips" },
    )
}

pub fn opinions(language: &str, count: i64) -> &str {
    pick(
        language,
        "ひとこと",
        if count == 1 { "opinion" } else { "opinions" },
    )
}

pub fn cover(language: &str) -> &str {
    pick(language, "表紙", "Cover")
}

pub fn contents(language: &str) -> &str {
    pick(language, "目次", "Pages")
}

pub fn before(language: &str) -> &str {
    pick(language, "前のページ", "Previous page")
}

pub fn after(language: &str) -> &str {
    pick(language, "次のページ", "Next page")
}

/// For screenshots without a tag.
pub fn no_game(language: &str) -> &str {
    pick(language, "ノート", "Notes")
}

pub fn not_translated(language: &str) -> &str {
    pick(
        language,
        "このページの文章は、まだ翻訳されていません。",
        "The words on this page are not translated yet.",
    )
}

pub fn screenshot_of(game: &str, language: &str) -> String {
    match language {
        "ja" => format!("{game}のスクリーンショット"),
        _ => format!("Screenshot of {game}"),
    }
}

pub fn issue(number: usize, language: &str) -> String {
    match (language, number) {
        ("ja", 1) => "創刊号".into(),
        ("ja", _) => format!("第{number}号"),
        _ => format!("No. {number}"),
    }
}

pub fn day(date: Date, language: &str) -> String {
    match language {
        "ja" => format!("{}年{}月{}日", date.year(), date.month(), date.day()),
        "en" => date.strftime("%B %-d, %Y").to_string(),
        // Clear in any language.
        _ => date.to_string(),
    }
}

/// What a language calls itself.
pub fn own_name(language: &str) -> &str {
    match language {
        "en" => "English",
        "ja" => "日本語",
        "de" => "Deutsch",
        "es" => "Español",
        "fr" => "Français",
        "pt" => "Português",
        "ko" => "한국어",
        "zh" => "中文",
        other => other,
    }
}

pub fn is_japanese(text: &str) -> bool {
    text.chars()
        .any(|letter| matches!(letter, '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}'))
}

/// The start of an opinion, short enough for a headline: its first sentence, or as many words of
/// it as fit.
pub fn headline(words: &str, longest: usize) -> String {
    let words = Words::from_markdown(words);
    let lines = words.0.iter().map(|line| line.text().trim().to_string());
    let line = lines.into_iter().find(|line| !line.is_empty());
    let line = line.unwrap_or_default();
    let letters: Vec<char> = line.chars().collect();
    let ends = |i: usize| match letters[i] {
        '。' | '！' | '？' => true,
        '.' | '!' | '?' => letters.get(i + 1).is_none_or(|next| next.is_whitespace()),
        _ => false,
    };
    let end = (0..letters.len())
        .find(|i| ends(*i))
        .map_or(letters.len(), |i| i + 1);
    // Japanese letters are twice as wide.
    let width = |i: usize| 1 + usize::from(is_japanese(letters[i].encode_utf8(&mut [0; 4])));
    let mut used = 0;
    let fits = |i: &usize| {
        used += width(*i);
        used <= longest
    };
    let room = (0..end).take_while(fits).count();
    if room == end {
        let sentence: String = letters[..end].iter().collect();
        // Headlines have no full stop, except for three of them.
        let short = sentence.strip_suffix(['.', '。']).unwrap_or(&sentence);
        let is_trailing_off = short.ends_with('.');
        return if is_trailing_off {
            sentence
        } else {
            short.into()
        };
    }
    let space = (room / 2..=room)
        .rev()
        .find(|i| letters[*i].is_whitespace());
    let cut: String = letters[..space.unwrap_or(room)].iter().collect();
    format!("{}…", cut.trim_end_matches([',', ' ', '、']))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headlines_are_short() {
        let of = |words| headline(words, 30);
        assert_eq!(of("**Finally** beat it. After a week!"), "Finally beat it");
        assert_eq!(of("Version 1.5 is better"), "Version 1.5 is better");
        assert_eq!(of("\n\n> What a game!\n\nYes."), "What a game!");
        assert_eq!(of("Well..."), "Well...");
        assert_eq!(
            of("This goes on, and on, and on for ever"),
            "This goes on, and on, and on…"
        );
        assert_eq!(of("やっと勝てた。長かった。"), "やっと勝てた");
        assert_eq!(headline("とても長い文章です", 8), "とても長…");
        assert_eq!(of(""), "");
    }
}
