// SPDX-License-Identifier: Apache-2.0
//! Languages of the interface. build.rs gathers the list from the lang folder.

include!(concat!(env!("OUT_DIR"), "/languages.rs"));

/// The language of the interface: the one chosen in settings, else the first of the system's
/// languages that we know, else English.
pub fn choose(chosen: &str, system: &[String]) -> &'static str {
    let exact = |code: &str| LANGUAGES.iter().map(|(c, _)| *c).find(|c| c.eq_ignore_ascii_case(code));
    exact(chosen).or_else(|| system.iter().find_map(|tag| closest(tag, exact))).unwrap_or("en")
}

/// "pt_BR" will do for "pt-PT": one's own language with another accent is clearer than a foreign one.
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
        // A new version dropped the language: back to the system one.
        assert_eq!(choose("xx", &["ru-RU".into()]), "ru");
    }
}
