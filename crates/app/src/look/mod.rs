// SPDX-License-Identifier: Apache-2.0
//! A theme from a file: finds it, puts it into the windows and follows its changes.

pub mod file;

use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use std::{fs, io};

use hitpad_platform::system;
use slint::{Color, ComponentHandle, Global, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::app::App;
use crate::{ui, with};
use file::Base;

/// A theme is a page of text. What is larger is not one.
const LARGEST: u64 = 256 * 1024;

#[derive(Default)]
pub struct Look {
    /// The last theme that read well: a mistake in the file does not undo it.
    theme: Option<file::Theme>,
    /// Which file it is and when it was written.
    seen: Option<(String, SystemTime, u64)>,
    pub mistake: Option<String>,
    own_icons: Vec<SharedString>,
    /// The themes in the settings, in their order there.
    names: Vec<String>,
    /// Looks after the file while a window is open and shows a theme of the person.
    watch: Option<Timer>,
}

macro_rules! icons {
    ($run:ident) => {
        $run! {
            search get_search set_search,
            close get_close set_close,
            plus get_plus set_plus,
            settings get_settings set_settings,
            grid get_grid set_grid,
            list get_list set_list,
            mic get_mic set_mic,
            mic_off get_mic_off set_mic_off,
            play get_play set_play,
            pause get_pause set_pause,
            stop get_stop set_stop,
            star get_star set_star,
            chevron_down get_chevron_down set_chevron_down,
            chevron_up get_chevron_up set_chevron_up,
            chevron_right get_chevron_right set_chevron_right,
            check get_check set_check,
            warning get_warning set_warning,
            info get_info set_info,
            trash get_trash set_trash,
            edit get_edit set_edit,
            reset get_reset set_reset,
            loop get_loop set_loop,
            volume get_volume set_volume,
            headphones get_headphones set_headphones,
            duck get_duck set_duck,
            duck_off get_duck_off set_duck_off,
            keyboard get_keyboard set_keyboard,
            palette get_palette set_palette,
            app get_app set_app,
            drop get_drop set_drop,
            mini get_mini set_mini,
            grip get_grip set_grip,
            pin get_pin set_pin,
            expand get_expand set_expand,
            more get_more set_more,
        }
    };
}

/// The paths of our own icons, in the order of [`file::ICONS`].
pub fn icons_of(icons: &ui::Icons) -> Vec<SharedString> {
    macro_rules! read {
        ($($name:ident $get:ident $set:ident,)*) => { vec![$(icons.$get()),*] };
    }
    icons!(read)
}

fn set_icons(icons: &ui::Icons, own: &[SharedString], theme: Option<&file::Theme>) {
    let mut own = own.iter();
    let given =
        |name: &str| theme?.icons.iter().find(|(key, _)| *key == name).map(|(_, path)| path.as_str().into());
    macro_rules! write {
        ($($name:ident $get:ident $set:ident,)*) => { $(
            if let Some(ours) = own.next() {
                icons.$set(given(stringify!($name)).unwrap_or_else(|| ours.clone()));
            }
        )* };
    }
    icons!(write);
}

fn set_parts(parts: &ui::Parts, theme: Option<&file::Theme>) {
    macro_rules! write {
        ($($name:ident $set:ident,)*) => { $(
            parts.$set(theme.is_none_or(|theme| !theme.hidden.contains(&stringify!($name))));
        )* };
    }
    write! {
        groups set_groups,
        search set_search,
        list_switch set_list_switch,
        mini_button set_mini_button,
        settings_button set_settings_button,
        add_button set_add_button,
        microphone set_microphone,
        meter set_meter,
        ducking set_ducking,
        my_volume set_my_volume,
        others_volume set_others_volume,
        stop set_stop,
        durations set_durations,
        keys set_keys,
        notice set_notice,
    }
}

fn from_ui(c: &ui::Colors) -> file::Colors {
    file::Colors {
        field: c.field.as_argb_encoded(),
        deep: c.deep.as_argb_encoded(),
        lift: c.lift.as_argb_encoded(),
        line: c.line.as_argb_encoded(),
        ink: c.ink.as_argb_encoded(),
        muted: c.muted.as_argb_encoded(),
        faint: c.faint.as_argb_encoded(),
        solid: c.solid.as_argb_encoded(),
        on_solid: c.on_solid.as_argb_encoded(),
        solid_over: c.solid_over.as_argb_encoded(),
        solid_down: c.solid_down.as_argb_encoded(),
        veil: c.veil.as_argb_encoded(),
    }
}

fn to_ui(c: &file::Colors) -> ui::Colors {
    let color = Color::from_argb_encoded;
    ui::Colors {
        dark: file::light(c.field) < file::light(c.ink),
        field: color(c.field),
        deep: color(c.deep),
        lift: color(c.lift),
        line: color(c.line),
        ink: color(c.ink),
        muted: color(c.muted),
        faint: color(c.faint),
        solid: color(c.solid),
        on_solid: color(c.on_solid),
        solid_over: color(c.solid_over),
        solid_down: color(c.solid_down),
        veil: color(c.veil),
    }
}

fn paint<'a, W>(window: &'a W, own_icons: &mut Vec<SharedString>, theme: Option<&file::Theme>)
where
    W: ComponentHandle,
    ui::Theme<'a>: Global<'a, W>,
    ui::Icons<'a>: Global<'a, W>,
    ui::Parts<'a>: Global<'a, W>,
{
    let (to, icons) = (window.global::<ui::Theme>(), window.global::<ui::Icons>());
    if theme.is_none() && !to.get_custom() {
        return;
    }
    if own_icons.is_empty() {
        // Before the first change, so there is a way back.
        *own_icons = icons_of(&icons);
    }
    set_icons(&icons, own_icons, theme);
    set_parts(&window.global::<ui::Parts>(), theme);
    if let Some(theme) = theme {
        let s = &theme.shape;
        let own = to.get_own_shape();
        to.set_custom_colors(to_ui(&theme.colors));
        to.set_custom_shape(ui::Shape {
            gap: s.gap,
            group: s.group_gap,
            edge: s.group_gap,
            radius: s.radius,
            tile_width: s.tile_width,
            tile_height: s.tile_height,
            // Our titles are in a narrow face. In an ordinary one they would be too wide.
            display_scale: s.text_scale * if s.titles.is_some() { 0.74 } else { 1.0 },
            text_font: s.font.as_deref().map_or(own.text_font.clone(), Into::into),
            display_font: s.titles.as_deref().map_or(own.display_font.clone(), Into::into),
            text_scale: s.text_scale,
            pace: s.motion,
            ..own
        });
    }
    to.set_custom(theme.is_some());
}

impl Look {
    /// The name of the theme at this place in the settings, empty for one of our own.
    pub fn chosen(&self, at: i32) -> String {
        usize::try_from(at).ok().and_then(|at| self.names.get(at)).cloned().unwrap_or_default()
    }

    /// No window shows the theme any more. `show_theme` begins to follow the file again.
    pub fn stop_following(&mut self) {
        self.watch = None;
    }
}

impl App {
    pub fn themes_dir(&self) -> PathBuf {
        self.lib.dir().join("themes")
    }

    /// The names of the files, without `.json`.
    pub fn themes(&self) -> Vec<String> {
        let files = fs::read_dir(self.themes_dir()).into_iter().flatten().flatten();
        let mut names: Vec<String> = files
            .map(|file| file.path())
            .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
            .filter_map(|path| Some(path.file_stem()?.to_str()?.to_owned()))
            .collect();
        names.sort_by_key(|name| name.to_lowercase());
        names
    }

    pub fn read_theme(&self, name: &str) -> Result<file::Theme, String> {
        let text = self.theme_text(name).map_err(|e| e.to_string())?;
        file::parse(&text, |base| self.own_colors(base))
            .map_err(|list| list.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n"))
    }

    fn theme_text(&self, name: &str) -> io::Result<String> {
        let path = self.themes_dir().join(format!("{name}.json"));
        if fs::metadata(&path)?.len() > LARGEST {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "the file is too large for a theme"));
        }
        fs::read_to_string(path)
    }

    /// Our own sets live in theme.slint, so there is one place with colours.
    fn own_colors(&self, base: Base) -> file::Colors {
        let sets = |theme: ui::Theme| match base {
            Base::Dark => theme.get_dark_colors(),
            Base::Light => theme.get_light_colors(),
            Base::Color => theme.get_mark_colors(),
        };
        // The icon in the tray has the same globals and is there when no window is.
        from_ui(&sets(self.tray.global()))
    }

    /// Puts the chosen theme into the windows. Reads the file again only when it has changed.
    pub fn show_theme(&mut self) {
        let name = self.lib.settings.custom_theme.clone();
        if name.is_empty() || (self.ui.is_none() && self.mini.is_none()) {
            self.look.watch = None;
        } else if self.look.watch.is_none() {
            let timer = Timer::default();
            timer.start(TimerMode::Repeated, Duration::from_secs(1), || with(|a| a.follow_theme()));
            self.look.watch = Some(timer);
        }
        if name.is_empty() {
            (self.look.theme, self.look.seen, self.look.mistake) = (None, None, None);
        } else {
            self.load_theme(&name);
        }
        let Look { theme, own_icons, .. } = &mut self.look;
        if let Some(ui) = &self.ui {
            paint(ui, own_icons, theme.as_ref());
        }
        if let Some(mini) = &self.mini {
            paint(&mini.window, own_icons, theme.as_ref());
        }
        self.show_chrome();
    }

    /// The page of the settings with all themes of the person.
    pub fn show_theme_choice(&mut self) {
        let chosen = self.lib.settings.custom_theme.clone();
        let mut mistake = self.look.mistake.clone().map(|text| format!("{chosen}.json: {text}"));
        let (mut names, mut found) = (Vec::new(), Vec::new());
        for name in self.themes() {
            // The chosen one stays in the list with a mistake too: it is still in the window.
            let look = if name == chosen {
                let last = self.look.theme.as_ref().map(|theme| (theme.name.clone(), theme.colors));
                Ok(last.unwrap_or_else(|| (String::new(), self.own_colors(Base::Dark))))
            } else {
                self.read_theme(&name).map(|theme| (theme.name, theme.colors))
            };
            match look {
                Ok((title, colors)) => {
                    let title = if title.is_empty() { &name } else { &title };
                    found.push(ui::FoundTheme { name: title.into(), colors: to_ui(&colors) });
                    names.push(name);
                }
                Err(text) => mistake = mistake.or_else(|| Some(format!("{name}.json: {text}"))),
            }
        }
        let current = names.iter().position(|name| *name == chosen).map_or(-1, |i| i as i32);
        self.look.names = names;
        let Some(ui) = &self.ui else { return };
        let p = ui.global::<ui::Prefs>();
        p.set_themes(ModelRc::new(VecModel::from(found)));
        p.set_custom_theme(current);
        p.set_theme_error(mistake.unwrap_or_default().into());
    }

    pub fn open_themes_dir(&mut self) {
        let dir = self.themes_dir();
        let result = fs::create_dir_all(&dir).and_then(|()| system::reveal(&dir));
        self.report(result);
    }

    fn load_theme(&mut self, name: &str) -> bool {
        let seen = fs::metadata(self.themes_dir().join(format!("{name}.json")))
            .and_then(|m| Ok((name.to_owned(), m.modified()?, m.len())))
            .ok();
        // A file that is being saved may be missing for a moment. What is on the screen stays.
        if self.look.seen == seen && (seen.is_some() || self.look.mistake.is_some()) {
            return false;
        }
        match self.read_theme(name) {
            Ok(theme) => (self.look.theme, self.look.mistake) = (Some(theme), None),
            Err(mistake) => self.look.mistake = Some(mistake),
        }
        self.look.seen = seen;
        true
    }

    fn follow_theme(&mut self) {
        let name = self.lib.settings.custom_theme.clone();
        if self.load_theme(&name) {
            self.show_theme();
            self.show_theme_choice();
            self.tell_theme_mistake();
        }
    }

    /// Without this a person who edits the file sees only that nothing happens.
    pub fn tell_theme_mistake(&mut self) {
        let Some(mistake) = &self.look.mistake else { return };
        let line = mistake.lines().next().unwrap_or_default().to_owned();
        let name = self.lib.settings.custom_theme.clone();
        self.toast_error(|tr| tr.invoke_theme_broken(name.into(), line.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::file;

    /// The names in the file of a theme are those of the globals, with `_` in place of `-`.
    #[test]
    fn names_match_the_window() {
        let names = |text: &str, from: &str, kind: &str| -> Vec<String> {
            let body = text.split(from).nth(1).and_then(|rest| rest.split("\n}").next()).unwrap_or_default();
            let lines = body.lines().filter_map(|line| line.trim().strip_prefix(kind));
            lines.filter_map(|line| Some(line.split(':').next()?.trim().replace('-', "_"))).collect()
        };
        let icons =
            names(include_str!("../../ui/icons.slint"), "export global Icons {", "in property <string>");
        assert_eq!(icons, file::ICONS);
        let parts =
            names(include_str!("../../ui/state.slint"), "export global Parts {", "in property <bool>");
        assert_eq!(parts, file::PARTS);
    }
}
