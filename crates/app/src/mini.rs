// SPDX-License-Identifier: Apache-2.0
//! The mini panel: tiles and sliders by the icon in the tray, or pinned above windows.

use std::time::{Duration, Instant};

use hitpad_engine::Playing;
use hitpad_library::model::Sound;
use slint::winit_030::winit::dpi::PhysicalPosition;
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{CloseRequestResponse, ComponentHandle, ModelRc, Timer, VecModel};

use crate::app::App;
use crate::pads::{PadList, bind_presses};
use crate::shell::{self, Anchor};
use crate::window::once_ready;
use crate::{ui, with};

/// How many sounds fit in the menu of the icon.
const TRAY_SOUNDS: usize = 8;

pub struct Mini {
    pub window: ui::MiniWindow,
    pub list: PadList,
    /// Where it opens when it is not pinned.
    anchor: Anchor,
    /// The panel has had focus already. Until then the system may send "lost".
    focused: bool,
    /// Its menu opens together with it.
    menu: bool,
}

impl App {
    /// `anchor`: the icon in the tray was clicked, the panel stands next to it.
    pub fn toggle_mini(&mut self, anchor: Option<Anchor>) {
        if self.mini.is_some() {
            return self.close_mini();
        }
        // A click on the icon first takes focus from the panel and closes it, and
        // then comes here: it must not open a second time.
        if anchor.is_some() && self.mini_closed.is_some_and(|at| at.elapsed() < Duration::from_millis(300)) {
            return;
        }
        if let Err(e) = self.open_mini(anchor) {
            eprintln!("hitpad: cannot open the mini panel: {e}");
        }
    }

    /// The icon was clicked with the right button: the same panel, its menu open at once.
    pub fn show_mini_menu(&mut self, anchor: Anchor) {
        if let Some(mini) = &self.mini {
            mini.window.window().with_winit_window(shell::focus_mini);
            return mini.window.invoke_open_menu();
        }
        if let Err(e) = self.open_mini(Some(anchor)) {
            eprintln!("hitpad: cannot open the mini panel: {e}");
        }
        if let Some(mini) = &mut self.mini {
            mini.menu = true;
        }
    }

    fn open_mini(&mut self, anchor: Option<Anchor>) -> Result<(), slint::PlatformError> {
        self.make_mini(anchor)?;
        if let Some(mini) = &self.mini {
            once_ready(&mini.window, Self::present_mini);
        }
        self.wake_live();
        Ok(())
    }

    /// Makes the panel and fills it, but does not show it.
    pub fn make_mini(&mut self, anchor: Option<Anchor>) -> Result<(), slint::PlatformError> {
        let window = shell::mini(ui::MiniWindow::new)?;
        window.set_corner(shell::MINI_CORNER);
        window.set_edge(shell::MINI_EDGE);
        let list = PadList::default();
        let pads = window.global::<ui::Pads>();
        list.bind(&pads);
        bind_presses(&pads);
        self.bind_update(&window.global::<ui::Update>());
        self.bind_mixer(&window.global::<ui::Mixer>(), |a| Some(a.mini.as_ref()?.window.global()));

        let mini = window.global::<ui::Mini>();
        mini.set_pinned(self.lib.settings.mini_pinned);
        mini.on_pin_toggled(|| with(|a| a.pin_mini()));
        mini.on_open_main(|| with(|a| a.leave_mini(Self::show_window)));
        mini.on_open_settings(|| with(|a| a.leave_mini(Self::open_settings)));
        mini.on_quit(|| with(|a| a.leave()));
        mini.on_close(|| with(|a| a.close_mini()));
        mini.on_drag(|| {
            with(|a| {
                if let Some(mini) = &a.mini {
                    mini.window.window().with_winit_window(|w| w.drag_window());
                }
            });
        });
        window.window().on_close_requested(|| {
            Timer::single_shot(Duration::ZERO, || with(|a| a.close_mini()));
            CloseRequestResponse::KeepWindowShown
        });
        window.window().on_winit_window_event(|_, event| {
            match event {
                WindowEvent::Focused(focused) => {
                    let focused = *focused;
                    with(move |a| a.mini_focused(focused));
                }
                WindowEvent::ModifiersChanged(mods) => {
                    let mods = mods.state();
                    with(move |a| a.modifiers_changed(mods));
                }
                WindowEvent::KeyboardInput { event, is_synthetic, .. } => {
                    crate::with_now(|a| a.shift_event(event, !is_synthetic));
                }
                _ => {}
            }
            EventResult::Propagate
        });
        let anchor = anchor.unwrap_or_else(shell::tray_corner);
        self.mini = Some(Mini { window, list, anchor, focused: false, menu: false });
        self.apply_language();
        self.show_mixer();
        self.show_look();
        self.show_update();
        self.refresh_mini();
        Ok(())
    }

    fn present_mini(&mut self) {
        let Some(mini) = &self.mini else { return };
        let window = mini.window.window();
        let pinned_at = self.lib.settings.mini_at.filter(|_| self.lib.settings.mini_pinned);
        window.with_winit_window(|w| {
            shell::dress_mini(w);
            // The screen where it stood may be gone.
            let pinned_at = pinned_at.map(PhysicalPosition::from).filter(|at| shell::on_screen(*at, w));
            let at = pinned_at.or_else(|| shell::place(&mini.anchor, w));
            if let Some(at) = at {
                w.set_outer_position(at);
            }
        });
        if let Err(e) = mini.window.show() {
            eprintln!("hitpad: cannot show the mini panel: {e}");
        }
        window.with_winit_window(shell::focus_mini);
        if mini.menu {
            mini.window.invoke_open_menu();
        }
    }

    /// The panel has done its job: a pinned one stays, a usual one goes.
    fn leave_mini(&mut self, then: fn(&mut Self)) {
        if !self.lib.settings.mini_pinned {
            self.close_mini();
        }
        then(self);
    }

    pub fn close_mini(&mut self) {
        self.remember_mini();
        if let Some(mini) = self.mini.take() {
            let _ = mini.window.hide();
            self.mini_closed = Some(Instant::now());
            self.rest();
        }
    }

    fn mini_focused(&mut self, focused: bool) {
        if !focused {
            self.unpick();
        }
        let Some(mini) = &mut self.mini else { return };
        let had = std::mem::replace(&mut mini.focused, focused);
        if had && !focused && !self.lib.settings.mini_pinned {
            self.close_mini();
        }
    }

    fn pin_mini(&mut self) {
        let Some(mini) = &self.mini else { return };
        self.lib.settings.mini_pinned = mini.window.global::<ui::Mini>().get_pinned();
        self.remember_mini();
        self.save_settings();
    }

    pub fn remember_mini(&mut self) {
        let Some(mini) = &self.mini else { return };
        let at = mini.window.window().position();
        let at = Some([at.x, at.y]);
        if self.lib.settings.mini_pinned && self.lib.settings.mini_at != at {
            self.lib.settings.mini_at = at;
            self.save_settings();
        }
    }

    pub fn refresh_mini(&mut self) {
        self.show_tray_sounds();
        let Some(mini) = &mut self.mini else { return };
        mini.list.fill(favorites_first(self.lib.sounds()));
        mini.list.play(&self.lib, &self.engine.snapshot().voices);
        mini.list.pick(&self.picked);
        mini.window.global::<ui::Pads>().set_total(self.lib.sounds().len() as i32);
    }

    pub fn show_mini_playing(&mut self, voices: &[Playing]) {
        if let Some(mini) = &mut self.mini {
            mini.list.play(&self.lib, voices);
        }
    }

    /// The menu of the icon: the same where a click cannot open the panel.
    pub fn show_tray_sounds(&self) {
        let sounds: Vec<ui::TraySound> = favorites_first(self.lib.sounds())
            .take(TRAY_SOUNDS)
            .map(|s| ui::TraySound { id: s.id as i32, name: s.name.as_str().into(), playing: false })
            .collect();
        self.tray.set_sounds(ModelRc::new(VecModel::from(sounds)));
    }
}

fn favorites_first(sounds: &[Sound]) -> impl Iterator<Item = &Sound> {
    sounds.iter().filter(|s| s.favorite).chain(sounds.iter().filter(|s| !s.favorite))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn favorites_lead_and_keep_order() {
        let sound = |id, favorite| Sound { id, favorite, ..Sound::default() };
        let list = [sound(1, false), sound(2, true), sound(3, false), sound(4, true)];
        let ids: Vec<_> = favorites_first(&list).map(|s| s.id).collect();
        assert_eq!(ids, [2, 4, 1, 3]);
    }
}
