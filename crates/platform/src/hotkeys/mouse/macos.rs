// SPDX-License-Identifier: Apache-2.0
//! Monitors of AppKit. Apple asks for a permission to watch keys this way, not for the mouse, and a
//! tap of events would need one for both.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::Arc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType};

use super::super::{Error, Events, SIDE_BUTTONS};
use super::{Buttons, Mods};

pub struct Listener {
    monitors: Vec<Retained<AnyObject>>,
}

impl Listener {
    /// Only in the main thread, as all of the manager.
    pub fn start(events: Arc<Events>) -> Result<Listener, Error> {
        let buttons = Rc::new(RefCell::new(Buttons::default()));
        let heard = Rc::new(move |event: &NSEvent| {
            // They are counted from 0 here.
            let Ok(button) = u8::try_from(event.buttonNumber() + 1) else { return };
            if !SIDE_BUTTONS.contains(&button) {
                return;
            }
            let down = event.r#type() == NSEventType::OtherMouseDown;
            // The callback may change the shortcuts: nothing is to be borrowed by then.
            let told = buttons.borrow_mut().turn(button, down, || mods(event.modifierFlags()));
            if let Some((id, down)) = told {
                events.handle(id, down);
            }
        });

        let mask = NSEventMask::OtherMouseDown | NSEventMask::OtherMouseUp;
        // One hears what goes to other programs, the other what comes to our windows.
        let hear = heard.clone();
        let others = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: AppKit gives an event that lives for the time of the call.
            hear(unsafe { event.as_ref() });
        });
        let ours = RcBlock::new(move |event: NonNull<NSEvent>| {
            // SAFETY: as above.
            heard(unsafe { event.as_ref() });
            event.as_ptr()
        });
        let others = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &others);
        // SAFETY: the block returns the event it was given.
        let ours = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &ours) };
        let complete = others.is_some() && ours.is_some();
        // What was added is taken off by `drop`, also when the other one is missing.
        let listener = Listener { monitors: others.into_iter().chain(ours).collect() };
        if complete { Ok(listener) } else { Err(Error::Os("macOS does not tell of the mouse".into())) }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        for monitor in &self.monitors {
            // SAFETY: AppKit gave it for this.
            unsafe { NSEvent::removeMonitor(monitor) };
        }
    }
}

fn mods(flags: NSEventModifierFlags) -> Mods {
    Mods {
        ctrl: flags.contains(NSEventModifierFlags::Control),
        alt: flags.contains(NSEventModifierFlags::Option),
        shift: flags.contains(NSEventModifierFlags::Shift),
        super_key: flags.contains(NSEventModifierFlags::Command),
    }
}
