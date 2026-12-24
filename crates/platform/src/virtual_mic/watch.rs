// SPDX-License-Identifier: Apache-2.0
//! When somebody begins to listen to the virtual microphone and when the last one has left. The
//! voice goes through hitpad only in between.

use std::sync::mpsc;
use std::time::Duration;

/// The first answer comes in a few milliseconds. When the sound server hangs, hitpad still starts.
const FIRST_ANSWER: Duration = Duration::from_millis(500);

/// Calls `tell` from a thread of its own at every change, as long as the program runs. `None`:
/// nobody can tell. That holds until the first call too, and on systems where it never comes. The
/// first answer is usually there when this returns.
///
/// The system reports by itself. While nobody listens nothing is polled.
pub fn watch(mut tell: impl FnMut(Option<bool>) + Send + 'static) {
    let (answered, first) = mpsc::channel();
    let mut last = None;
    let tell = move |now: Option<bool>| {
        if now != last {
            last = now;
            tell(now);
        }
        let _ = answered.send(());
    };
    // Without the thread nothing is told, and that is on the safe side.
    let _ = std::thread::Builder::new().name("hitpad-ears".into()).spawn(move || super::os::watch(tell));
    let _ = first.recv_timeout(FIRST_ANSWER);
}
