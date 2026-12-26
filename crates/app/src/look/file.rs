// SPDX-License-Identifier: Apache-2.0
//! The file of a theme, see docs/themes.md. It only reads and checks: what the window does with
//! a theme is in `look`.

use serde_json::{Map, Value};

/// 0xAARRGGBB.
pub type Rgba = u32;

/// Letters on a cell are read at this contrast and more, as WCAG has it.
const READABLE: f32 = 4.5;
/// Nobody draws an icon longer than that, and a path is read for every frame.
const LONGEST_ICON: usize = 4000;

/// Parts of the window that can be hidden: the global `Parts` in state.slint.
pub const PARTS: [&str; 15] = [
    "groups",
    "search",
    "list_switch",
    "mini_button",
    "settings_button",
    "add_button",
    "microphone",
    "meter",
    "ducking",
    "my_volume",
    "others_volume",
    "stop",
    "durations",
    "keys",
    "notice",
];

/// The global `Icons` in icons.slint.
pub const ICONS: [&str; 36] = [
    "search",
    "close",
    "plus",
    "settings",
    "grid",
    "list",
    "mic",
    "mic_off",
    "play",
    "pause",
    "stop",
    "star",
    "chevron_down",
    "chevron_up",
    "chevron_right",
    "check",
    "warning",
    "info",
    "trash",
    "edit",
    "reset",
    "loop",
    "volume",
    "headphones",
    "duck",
    "duck_off",
    "keyboard",
    "palette",
    "app",
    "news",
    "drop",
    "mini",
    "grip",
    "pin",
    "expand",
    "more",
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Base {
    #[default]
    Dark,
    Light,
    Color,
}

/// The colours of `Colors` in theme.slint, in the same order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Colors {
    pub field: Rgba,
    pub deep: Rgba,
    pub lift: Rgba,
    pub line: Rgba,
    pub ink: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub solid: Rgba,
    pub on_solid: Rgba,
    pub solid_over: Rgba,
    pub solid_down: Rgba,
    pub veil: Rgba,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub gap: f32,
    pub group_gap: f32,
    pub radius: f32,
    pub tile_width: f32,
    pub tile_height: f32,
    /// `None`: our own fonts. An empty name would be the font of the system.
    pub font: Option<String>,
    pub titles: Option<String>,
    pub text_scale: f32,
    pub motion: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub name: String,
    pub colors: Colors,
    pub shape: Shape,
    pub icons: Vec<(&'static str, String)>,
    pub hidden: Vec<&'static str>,
    /// What works, but reads badly.
    pub warnings: Vec<String>,
}

/// What is wrong, and on which line when that is known.
#[derive(Clone, Debug, PartialEq)]
pub struct Mistake {
    pub line: Option<usize>,
    pub text: String,
}

impl std::fmt::Display for Mistake {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.line {
            Some(line) => write!(f, "line {line}: {}", self.text),
            None => f.write_str(&self.text),
        }
    }
}

/// `sets`: our own colours for each base.
pub fn parse(text: &str, sets: impl Fn(Base) -> Colors) -> Result<Theme, Vec<Mistake>> {
    // An editor on Windows may put a byte order mark at the start.
    let text = text.trim_start_matches('\u{feff}');
    let root: Value = serde_json::from_str(text).map_err(|e| {
        let whole = e.to_string();
        let what = whole.split(" at line ").next().unwrap_or(&whole).to_owned();
        vec![Mistake { line: Some(e.line()), text: what }]
    })?;
    let mut file = File { text, mistakes: Vec::new() };
    let Value::Object(root) = root else {
        return Err(vec![Mistake { line: Some(1), text: "a theme starts with {".into() }]);
    };
    file.known("", &root, &["name", "base", "colors", "shape", "text", "motion", "icons", "hide"]);

    let name = file.string(&root, "name").unwrap_or_default();
    let base = match file.string(&root, "base").as_deref() {
        None | Some("dark") => Base::Dark,
        Some("light") => Base::Light,
        Some("color") => Base::Color,
        Some(_) => {
            file.wrong("base", "base is dark, light or color".into());
            Base::Dark
        }
    };
    let colors = file.colors(&root, base, sets(base));
    let shape = file.shape(&root);
    let icons = file.icons(&root);
    let hidden = file.hidden(&root);
    if !file.mistakes.is_empty() {
        return Err(file.mistakes);
    }
    Ok(Theme { name, warnings: hard_to_read(&colors), colors, shape, icons, hidden })
}

struct File<'a> {
    text: &'a str,
    mistakes: Vec<Mistake>,
}

impl File<'_> {
    fn wrong(&mut self, key: &str, text: String) {
        let quoted = format!("\"{key}\"");
        let line = self.text.find(&quoted).map(|at| self.text[..at].matches('\n').count() + 1);
        self.mistakes.push(Mistake { line, text });
    }

    fn known(&mut self, group: &str, map: &Map<String, Value>, keys: &[&str]) {
        for key in map.keys().filter(|key| !keys.contains(&key.as_str())) {
            let place = if group.is_empty() { String::new() } else { format!(" in {group}") };
            self.wrong(key, format!("there is no \"{key}\"{place}, only {}", keys.join(", ")));
        }
    }

    fn string(&mut self, map: &Map<String, Value>, key: &str) -> Option<String> {
        match map.get(key)? {
            Value::String(text) => Some(text.trim().to_owned()),
            // A full file of a theme says so where it keeps what is ours.
            Value::Null => None,
            _ => {
                self.wrong(key, format!("{key} is a text in quotes"));
                None
            }
        }
    }

    fn number(&mut self, map: &Map<String, Value>, key: &str, usual: f32, low: f32, high: f32) -> f32 {
        let Some(value) = map.get(key) else { return usual };
        match value.as_f64() {
            Some(number) if (f64::from(low)..=f64::from(high)).contains(&number) => number as f32,
            _ => {
                self.wrong(key, format!("{key} is a number from {low} to {high}"));
                usual
            }
        }
    }

    fn group<'m>(&mut self, root: &'m Map<String, Value>, key: &str) -> Option<&'m Map<String, Value>> {
        match root.get(key)? {
            Value::Object(map) => Some(map),
            _ => {
                self.wrong(key, format!("{key} is a group in {{ }}"));
                None
            }
        }
    }

    fn colors(&mut self, root: &Map<String, Value>, base: Base, own: Colors) -> Colors {
        const KEYS: [&str; 8] = ["field", "deep", "lift", "line", "ink", "muted", "solid", "on_solid"];
        let Some(map) = self.group(root, "colors") else { return own };
        self.known("colors", map, &KEYS);
        let [field, deep, lift, line, ink, muted, solid, on_solid] = KEYS.map(|key| {
            let text = self.string(map, key)?;
            let color = hex(&text);
            if color.is_none() {
                self.wrong(key, format!("{key} is a color like #1A2B3C, not \"{text}\""));
            }
            color
        });
        let mut c = own;
        c.field = field.unwrap_or(own.field);
        c.ink = ink.unwrap_or(own.ink);
        c.solid = solid.unwrap_or(own.solid);
        if field.is_some() || ink.is_some() {
            // The same steps as in our own themes, see the table in docs/design.md.
            let step = |part| mix(c.field, c.ink, part);
            let steps = match base {
                // Here the cells are darker than the field.
                Base::Color => [mix(c.field, 0xFF00_0000, 0.28), mix(c.field, 0xFF00_0000, 0.15), step(0.13)],
                Base::Dark => [step(0.085), step(0.153), step(0.232)],
                Base::Light => [step(0.10), step(0.18), step(0.27)],
            };
            [c.deep, c.lift, c.line] = steps;
            c.muted = step(0.75);
            let night = if light(c.field) < light(c.ink) { c.field } else { c.ink };
            c.veil = mix(night, 0xFF00_0000, 0.5) & 0x00FF_FFFF | 0xB000_0000;
        }
        if field.is_some() || ink.is_some() || solid.is_some() {
            c.on_solid = if contrast(c.field, c.solid) >= contrast(c.ink, c.solid) { c.field } else { c.ink };
            // Away from its letters, so they never get worse under the pointer.
            let away = if light(c.on_solid) < light(c.solid) { 0xFFFF_FFFF } else { 0xFF00_0000 };
            c.solid_over = mix(c.solid, away, 0.2);
            c.solid_down = mix(c.solid, away, 0.4);
        }
        for (to, given) in [
            (&mut c.deep, deep),
            (&mut c.lift, lift),
            (&mut c.line, line),
            (&mut c.muted, muted),
            (&mut c.on_solid, on_solid),
        ] {
            *to = given.unwrap_or(*to);
        }
        c.faint = c.muted & 0x00FF_FFFF | 0x8C00_0000;
        c
    }

    fn shape(&mut self, root: &Map<String, Value>) -> Shape {
        let none = Map::new();
        let shape = self.group(root, "shape").unwrap_or(&none);
        self.known("shape", shape, &["gap", "group_gap", "radius", "tile_width", "tile_height"]);
        let text = self.group(root, "text").unwrap_or(&none);
        self.known("text", text, &["font", "titles", "scale"]);
        Shape {
            gap: self.number(shape, "gap", 2.0, 0.0, 8.0),
            group_gap: self.number(shape, "group_gap", 12.0, 4.0, 24.0),
            radius: self.number(shape, "radius", 0.0, 0.0, 24.0),
            tile_width: self.number(shape, "tile_width", 160.0, 96.0, 400.0),
            tile_height: self.number(shape, "tile_height", 84.0, 44.0, 240.0),
            font: self.string(text, "font"),
            titles: self.string(text, "titles"),
            text_scale: self.number(text, "scale", 1.0, 0.85, 1.3),
            motion: self.number(root, "motion", 1.0, 0.0, 3.0),
        }
    }

    fn icons(&mut self, root: &Map<String, Value>) -> Vec<(&'static str, String)> {
        let Some(map) = self.group(root, "icons") else { return Vec::new() };
        self.known("icons", map, &ICONS);
        let mut icons = Vec::new();
        for name in ICONS {
            let Some(path) = self.string(map, name) else { continue };
            if path_reads(&path) {
                icons.push((name, path));
            } else {
                self.wrong(name, format!("the icon \"{name}\" is not a path of SVG"));
            }
        }
        icons
    }

    fn hidden(&mut self, root: &Map<String, Value>) -> Vec<&'static str> {
        let list = match root.get("hide") {
            None => return Vec::new(),
            Some(Value::Array(list)) => list,
            Some(_) => {
                self.wrong("hide", "hide is a list in [ ]".into());
                return Vec::new();
            }
        };
        let mut hidden = Vec::new();
        for part in list {
            match PARTS.iter().find(|name| part.as_str() == Some(name)) {
                Some(name) => hidden.push(*name),
                None => {
                    let text = part.as_str().map_or_else(|| part.to_string(), str::to_owned);
                    self.wrong(&text, format!("there is no part \"{text}\", only {}", PARTS.join(", ")));
                }
            }
        }
        hidden
    }
}

fn hex(text: &str) -> Option<Rgba> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let number = u32::from_str_radix(digits, 16).ok()?;
    match digits.len() {
        // #abc is #aabbcc.
        3 => {
            let spread = ((number & 0xF00) << 8) | ((number & 0xF0) << 4) | (number & 0xF);
            Some(0xFF00_0000 | (spread * 0x11))
        }
        6 => Some(0xFF00_0000 | number),
        _ => None,
    }
}

fn channels(color: Rgba) -> [f32; 3] {
    [16, 8, 0].map(|shift| f32::from((color >> shift) as u8))
}

fn mix(from: Rgba, to: Rgba, part: f32) -> Rgba {
    let (from, to) = (channels(from), channels(to));
    let [r, g, b] = [0, 1, 2].map(|i| (from[i] + (to[i] - from[i]) * part).round() as u32);
    0xFF00_0000 | r << 16 | g << 8 | b
}

/// Relative luminance.
pub fn light(color: Rgba) -> f32 {
    let [r, g, b] = channels(color).map(|c| {
        let c = c / 255.0;
        if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn hard_to_read(c: &Colors) -> Vec<String> {
    let pairs = [
        ("ink", c.ink, "field", c.field),
        ("ink", c.ink, "deep", c.deep),
        ("ink", c.ink, "lift", c.lift),
        ("ink", c.ink, "line", c.line),
        ("muted", c.muted, "field", c.field),
        ("muted", c.muted, "deep", c.deep),
        ("on_solid", c.on_solid, "solid", c.solid),
    ];
    let weak = |(text, a, ground, b)| {
        let ratio = contrast(a, b);
        (ratio < READABLE).then(|| {
            format!("{text} on {ground} has a contrast of {ratio:.1}, {READABLE} is the least to read")
        })
    };
    pairs.into_iter().filter_map(weak).collect()
}

/// Whether the path has the right commands with the right count of numbers. A wrong one is drawn
/// as nothing, and nobody would know why.
fn path_reads(path: &str) -> bool {
    if path.len() > LONGEST_ICON || !path.trim_start().starts_with(['M', 'm']) {
        return false;
    }
    let mut rest = path;
    while let Some(command) = rest.trim_start_matches([' ', ',', '\n', '\t']).chars().next() {
        let need = match command.to_ascii_uppercase() {
            'M' | 'L' | 'T' => 2,
            'H' | 'V' => 1,
            'S' | 'Q' => 4,
            'C' => 6,
            'A' => 7,
            'Z' => 0,
            _ => return false,
        };
        rest = &rest.trim_start_matches([' ', ',', '\n', '\t'])[1..];
        let mut count = 0;
        while let Some(after) = number(rest, need == 7 && matches!(count % 7, 3 | 4)) {
            rest = after;
            count += 1;
        }
        if if need == 0 { count != 0 } else { count == 0 || count % need != 0 } {
            return false;
        }
    }
    true
}

/// The text after one number. Numbers may stand without a space: `1.5.5-2`, and the two flags
/// of an arc are one digit each.
fn number(text: &str, flag: bool) -> Option<&str> {
    let text = text.trim_start_matches([' ', ',', '\n', '\t']);
    if flag {
        return text.strip_prefix(['0', '1']);
    }
    let (mut digits, mut dot, mut end) = (false, false, 0);
    let bytes = text.as_bytes();
    while let Some(&b) = bytes.get(end) {
        match b {
            b'0'..=b'9' => digits = true,
            b'.' if !dot => dot = true,
            b'-' | b'+' if end == 0 => {}
            _ => break,
        }
        end += 1;
    }
    digits.then(|| &text[end..])
}

#[cfg(test)]
mod tests {
    use super::*;

    const OWN: Colors = Colors {
        field: 0xFF15_133A,
        deep: 0xFF25_254B,
        lift: 0xFF32_3359,
        line: 0xFF41_4168,
        ink: 0xFFDC_DAF7,
        muted: 0xFFA8_A8C9,
        faint: 0x8CA8_A8C9,
        solid: 0xFFB3_AEEF,
        on_solid: 0xFF15_133A,
        solid_over: 0xFFC7_C3F3,
        solid_down: 0xFFDC_DAF7,
        veil: 0xB80A_0920,
    };

    fn read(text: &str) -> Result<Theme, Vec<Mistake>> {
        parse(text, |_| OWN)
    }

    fn mistake(text: &str) -> String {
        let list = read(text).unwrap_err();
        assert_eq!(list.len(), 1, "{list:?}");
        list[0].to_string()
    }

    #[test]
    fn empty_theme_is_ours() {
        let theme = read("{}").unwrap();
        assert_eq!(theme.colors, OWN);
        assert_eq!(theme.shape.gap, 2.0);
        assert!(theme.warnings.is_empty() && theme.icons.is_empty() && theme.hidden.is_empty());
    }

    #[test]
    fn example_from_the_docs() {
        let docs = include_str!("../../../../docs/themes.md");
        let example = docs.split("```json").nth(1).unwrap().split("```").next().unwrap();
        let theme = read(example).unwrap();
        assert_eq!(theme.name, "Night shift");
        assert_eq!(theme.colors.solid, 0xFFFF_B000);
        assert_eq!(theme.hidden, ["search", "meter"]);
        assert!(theme.warnings.is_empty(), "{:?}", theme.warnings);
    }

    #[test]
    fn docs_name_every_key() {
        let docs = include_str!("../../../../docs/themes.md");
        for key in ["gap", "group_gap", "radius", "tile_width", "tile_height"] {
            assert!(docs.contains(&format!("shape.{key}")), "{key}");
        }
    }

    #[test]
    fn steps_follow_field_and_ink() {
        let theme = read(r##"{"colors": {"field": "#000", "ink": "#FFFFFF", "muted": "#ABCDEF"}}"##).unwrap();
        let c = theme.colors;
        assert!(
            light(c.field) < light(c.deep) && light(c.deep) < light(c.lift) && light(c.lift) < light(c.line)
        );
        assert_eq!(c.muted, 0xFFAB_CDEF);
        assert_eq!(c.faint, 0x8CAB_CDEF);
        // Our own steps come out of our own field and ink.
        let same = read(r##"{"colors": {"field": "#15133A"}}"##).unwrap().colors;
        for (a, b) in [(same.deep, OWN.deep), (same.lift, OWN.lift), (same.line, OWN.line)] {
            let far = channels(a).iter().zip(channels(b)).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
            assert!(far <= 3.0, "{a:X} {b:X}");
        }
    }

    #[test]
    fn letters_on_a_solid_block_read() {
        let on = |solid: &str| {
            read(&format!(r##"{{"colors": {{"solid": "{solid}"}}}}"##)).unwrap().colors.on_solid
        };
        assert_eq!(on("#FFB000"), OWN.field);
        assert_eq!(on("#2A1A8A"), OWN.ink);
    }

    #[test]
    fn weak_contrast_is_a_warning() {
        let theme = read(r##"{"colors": {"field": "#444444", "ink": "#777777"}}"##).unwrap();
        assert!(theme.warnings.iter().any(|w| w.starts_with("ink on field")), "{:?}", theme.warnings);
    }

    #[test]
    fn mistakes_name_the_line() {
        assert_eq!(
            mistake("{\n \"shape\": {\n  \"radius\": 99\n }\n}"),
            "line 3: radius is a number from 0 to 24"
        );
        assert_eq!(mistake("{\n\"base\": \"pink\"}"), "line 2: base is dark, light or color");
        assert!(mistake("{\n\n\"colours\": {}}").starts_with("line 3: there is no \"colours\", only name,"));
        assert!(mistake(r#"{"hide": ["serch"]}"#).starts_with("line 1: there is no part \"serch\""));
        assert!(mistake("{\n\"name\": \"a\"\n\"base\": 1}").starts_with("line 3: "));
        assert!(mistake("[]").contains("starts with {"));
        assert!(mistake(r##"{"colors": {"ink": "white"}}"##).contains("#1A2B3C"));
        assert_eq!(read(r##"{"colors": {"ink": "#12"}, "motion": "x"}"##).unwrap_err().len(), 2);
    }

    #[test]
    fn paths() {
        for good in [
            "M4 4 H16 V16 H4 Z",
            "M1 8A7 7 0 1 1 15 8Z",
            "m1.5.5-2-3l4,4",
            "M1 8a7 7 0 1115 8z",
            "M0 0 1 1 2 2Z",
        ] {
            assert!(path_reads(good), "{good}");
        }
        for bad in ["", "Z", "L1 1", "M1", "M1 1 X", "M1 1 C1 1 1 1", "M1 1 Z 5", "<svg>", "M1 1 L 1e"] {
            assert!(!path_reads(bad), "{bad}");
        }
    }
}
