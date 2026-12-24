// SPDX-License-Identifier: Apache-2.0
//! Third-party decoders panic on damaged files. For us that is just a bad file, not a
//! crash of the program.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook};
use std::sync::Once;

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// `None`: the work ended in a panic. No trace is printed to stderr. Works only with
/// `panic = "unwind"`.
pub(crate) fn guarded<T>(work: impl FnOnce() -> T) -> Option<T> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let usual = take_hook();
        set_hook(Box::new(move |info| {
            if !QUIET.get() {
                usual(info);
            }
        }));
    });
    let outer = QUIET.replace(true);
    // All that the work may have spoiled lives inside it and is dropped.
    let result = catch_unwind(AssertUnwindSafe(work));
    QUIET.set(outer);
    result.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_becomes_none() {
        assert_eq!(guarded(|| 1), Some(1));
        assert_eq!(guarded(|| -> u32 { guarded(|| panic!("inside")).unwrap_or(2) }), Some(2));
        assert_eq!(guarded(|| -> u32 { panic!("broken file") }), None);
        assert!(!QUIET.get());
    }
}
