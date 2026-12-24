// SPDX-License-Identifier: Apache-2.0
//! The nearest known word to a mistyped one.

/// `None` when nothing is near enough to be what was meant.
pub fn closest<'a>(word: &str, known: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    let plain = |text: &str| text.trim_start_matches('-').to_lowercase().replace(['-', ' '], "_");
    let word = plain(word);
    let length = word.chars().count();
    let near = known.into_iter().filter_map(|other| {
        let candidate = plain(other);
        // "volume" for "others_volume" is a word forgotten, not a letter mistyped.
        let part = length > 2 && candidate.split('_').any(|piece| piece == word);
        let away = if part { 1 } else { distance(&word, &candidate) };
        (away <= length.div_ceil(3)).then_some((away, other))
    });
    near.min_by_key(|(away, _)| *away).map(|(_, other)| other)
}

/// Letters to add, drop, replace or swap with a neighbour.
fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut before: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let replaced = last[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            let mut best = replaced.min(last[j] + 1).min(row[j - 1] + 1);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(before[j - 2] + 1);
            }
            row.push(best);
        }
        before = std::mem::replace(&mut last, row);
    }
    last[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_what_was_meant() {
        let words = ["play", "stop", "fade_in", "fade_out", "others_volume", "--group"];
        for (typed, meant) in [
            ("paly", Some("play")),
            ("plya", Some("play")),
            ("stopp", Some("stop")),
            ("fade-in", Some("fade_in")),
            ("fadein", Some("fade_in")),
            ("Volume", Some("others_volume")),
            ("--grup", Some("--group")),
            ("dance", None),
            ("x", None),
            ("", None),
        ] {
            assert_eq!(closest(typed, words), meant, "{typed}");
        }
    }
}
