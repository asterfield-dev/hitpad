// SPDX-License-Identifier: Apache-2.0
//! Raw input. A hook would stand in the way of every move of the pointer until we have looked at it,
//! and here Windows only sends us a copy.

use std::sync::Arc;
use std::sync::mpsc::{Sender, channel};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::Input::{
    GetRawInputData, HRAWINPUT, RAWINPUT, RAWINPUTDEVICE, RAWINPUTDEVICE_FLAGS, RAWINPUTHEADER, RID_INPUT,
    RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE, MSG, PostThreadMessageW,
    RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_DOWN, RI_MOUSE_BUTTON_5_UP,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_INPUT, WM_QUIT,
};
use windows::core::w;

use super::super::{Error, Events};
use super::{Buttons, Mods};

/// A thread with a window that nobody sees. Raw input comes to a window, and the one of the program
/// would have to wake for every move of the mouse.
pub struct Listener {
    id: u32,
    thread: Option<JoinHandle<()>>,
}

impl Listener {
    pub fn start(events: Arc<Events>) -> Result<Listener, Error> {
        let (ready, answer) = channel();
        let thread = thread::Builder::new()
            .name("hitpad-mouse".into())
            .spawn(move || listen(&events, &ready))
            .map_err(|error| Error::Os(error.to_string()))?;
        match answer.recv() {
            Ok(Ok(id)) => Ok(Listener { id, thread: Some(thread) }),
            Ok(Err(error)) => Err(Error::Os(error.to_string())),
            Err(_) => Err(Error::Os("the thread for the mouse has ended".into())),
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: only numbers go in.
        let asked = unsafe { PostThreadMessageW(self.id, WM_QUIT, WPARAM(0), LPARAM(0)) };
        // If it was not asked it will not end, and waiting for it would hold up the program.
        if asked.is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

fn listen(events: &Events, ready: &Sender<windows::core::Result<u32>>) {
    let window = match open() {
        Ok(window) => window,
        Err(error) => {
            let _ = ready.send(Err(error));
            return;
        }
    };
    // The window has given the thread its queue, so a message to the thread will not be lost.
    // SAFETY: asks for a number.
    let _ = ready.send(Ok(unsafe { GetCurrentThreadId() }));

    let mut buttons = Buttons::default();
    let mut message = MSG::default();
    // SAFETY: `message` lives longer than the call. 0 is WM_QUIT, -1 a failure that would come again.
    while unsafe { GetMessageW(&mut message, None, 0, 0) }.0 > 0 {
        if message.message == WM_INPUT {
            for (button, down) in turns(flags_of(HRAWINPUT(message.lParam.0 as _))) {
                if let Some((id, down)) = buttons.turn(button, down, mods) {
                    events.handle(id, down);
                }
            }
        }
        // SAFETY: the message came from `GetMessageW`. The window frees the input it was sent.
        unsafe { DispatchMessageW(&message) };
    }

    let _ = register(RIDEV_REMOVE, HWND::default());
    // SAFETY: the window is of this thread, and nobody else knows it.
    let _ = unsafe { DestroyWindow(window) };
}

fn open() -> windows::core::Result<HWND> {
    // SAFETY: the class is one of Windows itself, and the rest is empty.
    let window = unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            None,
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        )?
    };
    if let Err(error) = register(RIDEV_INPUTSINK, window) {
        // SAFETY: as in `listen`.
        let _ = unsafe { DestroyWindow(window) };
        return Err(error);
    }
    Ok(window)
}

/// A process has one receiver for all mice, and the last to ask is the one. winit asks when it
/// starts, but nothing in hitpad looks at what it gets.
fn register(flags: RAWINPUTDEVICE_FLAGS, window: HWND) -> windows::core::Result<()> {
    // Page 1, usage 2 of HID: a mouse.
    let mouse = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: flags, hwndTarget: window };
    // SAFETY: the list and the size of what is in it.
    unsafe { RegisterRawInputDevices(&[mouse], size_of::<RAWINPUTDEVICE>() as u32) }
}

fn flags_of(input: HRAWINPUT) -> u32 {
    let mut raw = RAWINPUT::default();
    let mut size = size_of::<RAWINPUT>() as u32;
    let header = size_of::<RAWINPUTHEADER>() as u32;
    // SAFETY: Windows writes no more than `size` and says how much. Only mice were asked for, and
    // their input fits.
    let written =
        unsafe { GetRawInputData(input, RID_INPUT, Some((&raw mut raw).cast()), &mut size, header) };
    if written == u32::MAX || written < header || raw.header.dwType != RIM_TYPEMOUSE.0 {
        return 0;
    }
    // SAFETY: the type says that this is the part of the union that was filled.
    unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags.into() }
}

/// What happened to the side buttons. One message can tell of both.
fn turns(flags: u32) -> impl Iterator<Item = (u8, bool)> {
    [
        (RI_MOUSE_BUTTON_4_DOWN, 4, true),
        (RI_MOUSE_BUTTON_4_UP, 4, false),
        (RI_MOUSE_BUTTON_5_DOWN, 5, true),
        (RI_MOUSE_BUTTON_5_UP, 5, false),
    ]
    .into_iter()
    .filter(move |(flag, ..)| flags & flag != 0)
    .map(|(_, button, down)| (button, down))
}

fn mods() -> Mods {
    // SAFETY: asks for the state of a key. The highest bit says that it is down.
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0.into()) } < 0;
    Mods {
        ctrl: down(VK_CONTROL),
        alt: down(VK_MENU),
        shift: down(VK_SHIFT),
        super_key: down(VK_LWIN) || down(VK_RWIN),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_of_the_side_buttons() {
        assert_eq!(turns(0x0040).collect::<Vec<_>>(), [(4, true)]);
        assert_eq!(turns(0x0080 | 0x0100).collect::<Vec<_>>(), [(4, false), (5, true)]);
        assert_eq!(turns(0x0200).collect::<Vec<_>>(), [(5, false)]);
        // The left button and the wheel.
        assert_eq!(turns(0x0001 | 0x0400).count(), 0);
    }

    /// Nothing is pressed: that would press it for the person at this computer.
    #[test]
    fn it_starts_and_ends_and_starts_again() {
        for _ in 0..3 {
            let events = Arc::new(Events {
                callback: Box::new(|_, _| {}),
                bound: Default::default(),
                held: Default::default(),
            });
            drop(Listener::start(events).unwrap());
        }
    }
}
