//! Чужие декодеры паникуют на испорченных файлах. Для нас это просто плохой
//! файл, а не сбой программы.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind, set_hook, take_hook};
use std::sync::Once;

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
}

/// `None`: работа закончилась паникой. След в stderr не печатается. Действует
/// только при `panic = "unwind"`.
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
    // Всё, что работа успела испортить, живёт внутри неё и уничтожается.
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
        assert_eq!(guarded(|| -> u32 { guarded(|| panic!("внутри")).unwrap_or(2) }), Some(2));
        assert_eq!(guarded(|| -> u32 { panic!("битый файл") }), None);
        assert!(!QUIET.get());
    }
}
