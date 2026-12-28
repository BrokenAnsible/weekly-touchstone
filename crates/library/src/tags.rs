//! Tags are plain words or phrases. They differ only if they read differently, so
//! "elden ring" and "Elden Ring" are the same tag.

/// Reads tags typed on one line with commas between them.
pub fn parse_tags(line: &str) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    for part in line.split(',') {
        let tag = part.split_whitespace().collect::<Vec<_>>().join(" ");
        if !tag.is_empty() && !tags.iter().any(|other| same(other, &tag)) {
            tags.push(tag);
        }
    }
    tags
}

/// Writes each tag the way it was written before, so one tag does not become two.
pub fn reuse_spelling<'a>(
    tags: Vec<String>,
    known: impl Iterator<Item = &'a String> + Clone,
) -> Vec<String> {
    let spell = |tag: String| {
        let before = known.clone().find(|other| same(other, &tag));
        before.cloned().unwrap_or(tag)
    };
    tags.into_iter().map(spell).collect()
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_is_tidied() {
        let tags = parse_tags(" Elden  Ring, Boss Run ,, boss run,");
        assert_eq!(tags, ["Elden Ring", "Boss Run"]);
        assert!(parse_tags("  , ").is_empty());
    }

    #[test]
    fn known_tags_keep_their_spelling() {
        let known = [String::from("Elden Ring"), String::from("elden ring 2")];
        let tags = reuse_spelling(parse_tags("elden ring, Pokémon"), known.iter());
        assert_eq!(tags, ["Elden Ring", "Pokémon"]);
    }
}
