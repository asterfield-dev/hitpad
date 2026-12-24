// SPDX-License-Identifier: Apache-2.0
//! Search by name: case and a forgotten keyboard layout do not matter.

/// The lower, the higher in the list. `None`: does not match.
pub fn rank(name: &str, query: &str) -> Option<u8> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Some(0);
    }
    let name = name.to_lowercase();
    find(&name, &query).or_else(|| find(&name, &swap_layout(&query)).map(|r| r + 3))
}

fn find(name: &str, query: &str) -> Option<u8> {
    if name.starts_with(query) {
        return Some(0);
    }
    if name.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(query)) {
        return Some(1);
    }
    // Words in any order: "horn sad" finds "Sad horn".
    query.split_whitespace().all(|part| name.contains(part)).then_some(2)
}

const LATIN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const CYRILLIC: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю";

/// The same keys in different layouts, as "ghbdtn" for the Russian word for "hello".
fn swap_layout(text: &str) -> String {
    let swap =
        |c: char, from: &str, to: &str| from.chars().position(|x| x == c).and_then(|i| to.chars().nth(i));
    text.chars().map(|c| swap(c, LATIN, CYRILLIC).or_else(|| swap(c, CYRILLIC, LATIN)).unwrap_or(c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_ranks() {
        assert_eq!(rank("Грустный тромбон", ""), Some(0));
        assert_eq!(rank("Грустный тромбон", "ГРУ"), Some(0));
        assert_eq!(rank("Грустный тромбон", "тром"), Some(1));
        assert_eq!(rank("Грустный тромбон", "бон груст"), Some(2));
        assert_eq!(rank("Грустный тромбон", "скрипка"), None);
    }

    #[test]
    fn forgives_wrong_layout() {
        assert_eq!(rank("Привет", "ghbdtn"), Some(3));
        assert_eq!(rank("Airhorn", "фшкрщкт"), Some(3));
        assert_eq!(rank("Бум", ",ev"), Some(3));
    }
}
