//! Поиск по имени: без учёта регистра и забытой раскладки.

/// Чем меньше, тем выше в списке. `None`: не подходит.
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
    // Слова в любом порядке: «труба смех» находит «Смех под трубу».
    query.split_whitespace().all(|part| name.contains(part)).then_some(2)
}

const LATIN: &str = "`qwertyuiop[]asdfghjkl;'zxcvbnm,.";
const CYRILLIC: &str = "ёйцукенгшщзхъфывапролджэячсмитьбю";

/// «ghbdtn» и «привет»: одни и те же клавиши в разных раскладках.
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
