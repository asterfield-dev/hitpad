//! Языки интерфейса. Список собирает build.rs из папки lang.

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

/// Язык интерфейса: выбранный в настройках, иначе первый из языков системы, который
/// мы знаем, иначе английский.
pub fn choose(chosen: &str, system: &[String]) -> &'static str {
    let exact = |code: &str| LANGUAGES.iter().map(|(c, _)| *c).find(|c| c.eq_ignore_ascii_case(code));
    exact(chosen).or_else(|| system.iter().find_map(|tag| closest(tag, exact))).unwrap_or("en")
}

/// Для "pt-PT" сгодится "pt_BR": свой язык с другим акцентом понятнее чужого.
fn closest(tag: &str, exact: impl Fn(&str) -> Option<&'static str>) -> Option<&'static str> {
    let tag = tag.split(['.', '@']).next()?.replace('-', "_");
    let primary = |code: &str| code.split('_').next().unwrap_or_default().to_ascii_lowercase();
    let same = |code: &&str| primary(code) == primary(&tag);
    exact(&tag).or_else(|| LANGUAGES.iter().map(|(c, _)| *c).find(same))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn system(tags: &[&str]) -> &'static str {
        choose("", &tags.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn picks_first_known_language() {
        assert_eq!(system(&["ru-UA", "en-US"]), "ru");
        assert_eq!(system(&["en-US", "ru-RU"]), "en");
        assert_eq!(system(&["xx-YY", "ru_RU.UTF-8"]), "ru");
        assert_eq!(system(&["xx"]), "en");
        assert_eq!(system(&[]), "en");
        assert_eq!(choose("ru", &["en-US".into()]), "ru");
        // Язык убрали из новой версии: возвращаемся к системному.
        assert_eq!(choose("xx", &["ru-RU".into()]), "ru");
    }
}
