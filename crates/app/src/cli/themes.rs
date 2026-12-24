// SPDX-License-Identifier: Apache-2.0
//! `hitpad theme`: the files of docs/themes.md. What a theme does to the window is in `look`.

use std::fmt::Write as _;
use std::fs;
use std::io::{self, Write as _};

use hitpad_library::model::Theme;
use hitpad_platform::instance::{Answer, Failure, Theme as Command, closest};
use serde_json::{Value, json};
use slint::{Color, ComponentHandle};

use super::client::not_saved;
use super::fields::{number, quoted};
use crate::app::App;
use crate::look::{self, file};
use crate::ui;

const OURS: [(&str, Theme); 4] =
    [("system", Theme::System), ("dark", Theme::Dark), ("light", Theme::Light), ("color", Theme::Color)];

/// A theme by its name.
#[derive(Debug, PartialEq)]
pub enum Known {
    Ours(Theme),
    File(String),
}

fn our_name(theme: Theme) -> &'static str {
    OURS.iter().find(|(_, ours)| *ours == theme).map_or("system", |(name, _)| name)
}

/// The lines of `App::read_theme`: `line 3: …` where the line is known.
fn mistakes(text: &str) -> Vec<Value> {
    let one = |text: &str| {
        let line = text.strip_prefix("line ").and_then(|rest| rest.split_once(": "));
        match line.and_then(|(line, what)| Some((line.parse::<u32>().ok()?, what))) {
            Some((line, what)) => json!({ "line": line, "message": what }),
            None => json!({ "message": text }),
        }
    };
    text.lines().map(one).collect()
}

pub fn broken(name: &str, text: &str) -> Failure {
    let list = mistakes(text);
    let first = text.lines().next().unwrap_or_default();
    let more = if list.len() > 1 { format!(" (and {} more)", list.len() - 1) } else { String::new() };
    Failure::new("bad_value", format!("{name}.json: {first}{more}"))
        .with("field", "theme")
        .with("mistakes", list)
        .hint(format!("hitpad theme check {}", quoted(name)))
}

impl App {
    pub fn theme_command(&mut self, command: Command) -> Answer {
        match command {
            Command::List => self.with_a_window(|a| a.list_themes()),
            Command::Use(name) => {
                let theme = self.find_theme(&name)?;
                if let Known::File(name) = &theme {
                    self.with_a_window(|a| a.read_theme(name))?.map_err(|text| broken(name, &text))?;
                }
                self.use_theme(theme)
            }
            Command::Reset => self.use_theme(Known::Ours(self.lib.settings.theme)),
            Command::New(title) => self.new_theme(&title),
            Command::Check(name) => self.check_theme(name),
            Command::Path => Ok(json!({ "path": self.themes_dir().display().to_string() })),
            Command::Icons => self.with_a_window(|a| {
                let Some(ui) = &a.ui else { return Value::Null };
                let paths = look::icons_of(&ui.global());
                let icons = file::ICONS.iter().zip(paths);
                let icons = icons.map(|(name, path)| json!({ "name": name, "path": path.as_str() }));
                json!({ "icons": icons.collect::<Value>() })
            }),
            Command::Parts => Ok(json!({ "parts": file::PARTS })),
        }
    }

    pub fn find_theme(&self, name: &str) -> Result<Known, Failure> {
        let wanted = name.trim().trim_end_matches(".json").to_lowercase();
        let files = self.themes();
        // Only a file that is in the folder: a name with a path in it leads nowhere.
        if let Some(file) = files.iter().find(|file| file.to_lowercase() == wanted) {
            return Ok(Known::File(file.clone()));
        }
        if let Some((_, theme)) = OURS.iter().find(|(ours, _)| *ours == wanted) {
            return Ok(Known::Ours(*theme));
        }
        let slug = slug(&wanted);
        if let Some(file) = files.iter().find(|file| **file == slug) {
            return Ok(Known::File(file.clone()));
        }
        let known: Vec<&str> =
            OURS.iter().map(|(name, _)| *name).chain(files.iter().map(String::as_str)).collect();
        let near = closest(&wanted, known.iter().copied());
        let near = near.map(|near| format!(", did you mean \"{near}\"?")).unwrap_or_default();
        let failure = Failure::new("not_found", format!("there is no theme \"{name}\"{near}"));
        Err(failure.with("allowed", known).hint("hitpad theme"))
    }

    fn list_themes(&self) -> Value {
        let settings = &self.lib.settings;
        let custom = &settings.custom_theme;
        let ours = OURS.iter().map(|(name, theme)| {
            json!({ "name": name, "ours": true, "current": custom.is_empty() && settings.theme == *theme })
        });
        let files = self.themes().into_iter().map(|name| {
            let mut line = json!({ "name": name, "ours": false, "current": *custom == name });
            match self.read_theme(&name) {
                Ok(theme) => line["title"] = theme.name.into(),
                Err(text) => line["mistakes"] = mistakes(&text).into(),
            }
            line
        });
        json!({ "themes": ours.chain(files).collect::<Value>() })
    }

    fn use_theme(&mut self, theme: Known) -> Answer {
        let old = self.lib.settings.clone();
        let settings = &mut self.lib.settings;
        let name = match theme {
            Known::Ours(theme) => {
                (settings.theme, settings.custom_theme) = (theme, String::new());
                our_name(theme).to_owned()
            }
            Known::File(name) => {
                settings.custom_theme.clone_from(&name);
                name
            }
        };
        let old = if old.custom_theme.is_empty() { our_name(old.theme) } else { &old.custom_theme };
        let answer = json!({ "name": name, "old": old });
        self.show_look();
        self.show_all_settings();
        self.save_now()?;
        Ok(answer)
    }

    fn check_theme(&mut self, name: Option<String>) -> Answer {
        let theme = match name {
            Some(name) => self.find_theme(&name)?,
            None if self.lib.settings.custom_theme.is_empty() => Known::Ours(self.lib.settings.theme),
            None => Known::File(self.lib.settings.custom_theme.clone()),
        };
        match theme {
            Known::Ours(theme) => Ok(json!({ "name": our_name(theme), "ours": true, "warnings": [] })),
            Known::File(name) => {
                let theme = self.with_a_window(|a| a.read_theme(&name))?;
                let theme = theme.map_err(|text| broken(&name, &text))?;
                Ok(json!({ "name": name, "title": theme.name, "warnings": theme.warnings }))
            }
        }
    }

    /// Writes the present look as a file with every key, so there is something to change.
    fn new_theme(&mut self, title: &str) -> Answer {
        let title: String = title.trim().chars().filter(|c| !c.is_control()).take(80).collect();
        let name = slug(&title);
        if name.is_empty() || OURS.iter().any(|(ours, _)| *ours == name) {
            return Err(Failure::new("bad_value", format!("a theme cannot be called \"{title}\"")));
        }
        let dir = self.themes_dir();
        let path = dir.join(format!("{name}.json"));
        if self.themes().iter().any(|known| known.to_lowercase() == name) {
            let why = format!("there is a theme \"{name}\" already: {}", path.display());
            return Err(Failure::new("bad_value", why).hint(format!("hitpad theme use {name}")));
        }
        let text = self.with_a_window(|a| a.present_look(&title))?;
        let write = || -> io::Result<()> {
            fs::create_dir_all(&dir)?;
            fs::OpenOptions::new().write(true).create_new(true).open(&path)?.write_all(text.as_bytes())
        };
        write().map_err(|e| not_saved(&path, &e))?;
        self.show_theme_choice();
        Ok(json!({ "name": name, "title": title, "path": path.display().to_string() }))
    }

    fn present_look(&self, title: &str) -> String {
        let Some(ui) = &self.ui else { return String::new() };
        let settings = &self.lib.settings;
        let theme = ui.global::<ui::Theme>();
        let own = theme.get_own_shape();
        let shape = if theme.get_custom() { theme.get_custom_shape() } else { own.clone() };
        let font = |font: &str, ours: &str| (font != ours).then(|| font.to_owned());
        let written = fs::read_to_string(self.themes_dir().join(format!("{}.json", settings.custom_theme)));
        let written: Value =
            written.ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        let base = match (settings.theme, written["base"].as_str()) {
            _ if settings.custom_theme.is_empty() && settings.theme == Theme::Color => "color",
            (_, Some("color")) if !settings.custom_theme.is_empty() => "color",
            _ if theme.get_dark() => "dark",
            _ => "light",
        };
        let hidden = match settings.custom_theme.as_str() {
            "" => Vec::new(),
            name => self.read_theme(name).map(|theme| theme.hidden).unwrap_or_default(),
        };
        Present {
            title,
            base,
            colors: [
                ("field", theme.get_field()),
                ("deep", theme.get_deep()),
                ("lift", theme.get_lift()),
                ("line", theme.get_line()),
                ("ink", theme.get_ink()),
                ("muted", theme.get_muted()),
                ("solid", theme.get_solid()),
                ("on_solid", theme.get_on_solid()),
            ],
            shape: [
                ("gap", shape.gap),
                ("group_gap", shape.group),
                ("radius", shape.radius),
                ("tile_width", shape.tile_width),
                ("tile_height", shape.tile_height),
            ],
            font: font(&shape.text_font, &own.text_font),
            titles: font(&shape.display_font, &own.display_font),
            text_scale: shape.text_scale,
            motion: shape.pace,
            icons: file::ICONS
                .into_iter()
                .zip(look::icons_of(&ui.global()))
                .map(|(n, p)| (n, p.into()))
                .collect(),
            hidden,
        }
        .write()
    }
}

/// The name of a file: `Night shift` is `night-shift`.
fn slug(title: &str) -> String {
    let words = title.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty());
    words.map(str::to_lowercase).collect::<Vec<_>>().join("-")
}

/// All that a file of a theme can say, in the order of docs/themes.md.
struct Present<'a> {
    title: &'a str,
    base: &'a str,
    colors: [(&'static str, Color); 8],
    shape: [(&'static str, f32); 5],
    font: Option<String>,
    titles: Option<String>,
    text_scale: f32,
    motion: f32,
    icons: Vec<(&'static str, String)>,
    hidden: Vec<&'static str>,
}

impl Present<'_> {
    fn write(&self) -> String {
        let short = |x: f32| number(f64::from(x));
        let group = |lines: Vec<(&str, Value)>| {
            let lines: Vec<String> =
                lines.iter().map(|(key, value)| format!("    \"{key}\": {value}")).collect();
            format!("{{\n{}\n  }}", lines.join(",\n"))
        };
        let hex = |c: &Color| json!(format!("#{:02X}{:02X}{:02X}", c.red(), c.green(), c.blue()));
        let mut text = format!("{{\n  \"name\": {},\n  \"base\": \"{}\",\n", json!(self.title), self.base);
        for (key, lines) in [
            ("colors", self.colors.iter().map(|(name, color)| (*name, hex(color))).collect()),
            ("shape", self.shape.iter().map(|(name, size)| (*name, short(*size))).collect()),
            (
                "text",
                vec![
                    ("font", json!(self.font)),
                    ("titles", json!(self.titles)),
                    ("scale", short(self.text_scale)),
                ],
            ),
        ] {
            let _ = writeln!(text, "  \"{key}\": {},", group(lines));
        }
        let icons = self.icons.iter().map(|(name, path)| (*name, json!(path))).collect();
        let (motion, hidden) = (short(self.motion), json!(self.hidden));
        let _ = write!(
            text,
            "  \"motion\": {motion},\n  \"icons\": {},\n  \"hide\": {hidden}\n}}\n",
            group(icons)
        );
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_files() {
        assert_eq!(slug("Night shift"), "night-shift");
        assert_eq!(slug("  ../../etc/Passwd "), "etc-passwd");
        assert_eq!(slug("Ночь 2"), "ночь-2");
        assert_eq!(slug("..."), "");
    }

    /// What `theme new` writes has every key and reads back as the same look.
    #[test]
    fn a_new_file_is_the_same_look() {
        let color = |rgb: u32| Color::from_argb_encoded(0xFF00_0000 | rgb);
        let colors = [0x15133A, 0x25254B, 0x323359, 0x414168, 0xDCDAF7, 0xA8A8C9, 0xB3AEEF, 0x15133A];
        let names = ["field", "deep", "lift", "line", "ink", "muted", "solid", "on_solid"];
        let mut at = 0;
        let present = Present {
            title: "Say \"hi\"",
            base: "dark",
            colors: names.map(|name| {
                at += 1;
                (name, color(colors[at - 1]))
            }),
            shape: [
                ("gap", 2.0),
                ("group_gap", 12.0),
                ("radius", 0.0),
                ("tile_width", 160.0),
                ("tile_height", 84.0),
            ],
            font: None,
            titles: None,
            text_scale: 1.0,
            motion: 1.0,
            icons: file::ICONS.into_iter().map(|name| (name, "M0 0 H1 V1 Z".to_owned())).collect(),
            hidden: vec!["search"],
        };
        let text = present.write();
        // Other colours below: nothing may come from there but what the file does not say.
        let zero = file::Colors {
            field: 0,
            deep: 0,
            lift: 0,
            line: 0,
            ink: 0,
            muted: 0,
            faint: 0,
            solid: 0,
            on_solid: 0,
            solid_over: 0,
            solid_down: 0,
            veil: 0,
        };
        let theme = file::parse(&text, |_| zero).unwrap_or_else(|e| panic!("{e:?}\n{text}"));
        let c = theme.colors;
        let read = [c.field, c.deep, c.lift, c.line, c.ink, c.muted, c.solid, c.on_solid];
        assert_eq!(read, colors.map(|rgb| 0xFF00_0000 | rgb));
        assert_eq!((theme.name.as_str(), theme.hidden), ("Say \"hi\"", vec!["search"]));
        assert_eq!(
            (theme.shape.tile_width, theme.shape.font, theme.icons.len()),
            (160.0, None, file::ICONS.len())
        );
        let keys: Value = serde_json::from_str(&text).unwrap();
        for key in ["name", "base", "colors", "shape", "text", "motion", "icons", "hide"] {
            assert!(keys.get(key).is_some(), "{key}");
        }
    }

    #[test]
    fn lines_of_mistakes() {
        let list = mistakes("line 3: radius is a number\nno such file");
        assert_eq!(
            list,
            [json!({ "line": 3, "message": "radius is a number" }), json!({ "message": "no such file" })]
        );
        assert_eq!(broken("a", "line 1: x\nline 2: y").message, "a.json: line 1: x (and 1 more)");
    }
}
