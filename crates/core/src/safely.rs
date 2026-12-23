//! What strangers have written is read by much code. If it stumbles over one
//! message, only that one is not shown. Anywhere else a fault ends the
//! program, as going on could do harm to what is stored.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

thread_local!(static WITHIN: Cell<u32> = const { Cell::new(0) });

/// None if it stumbled. For work that only makes something new.
pub fn safely<T>(f: impl FnOnce() -> T) -> Option<T> {
    WITHIN.set(WITHIN.get() + 1);
    let r = catch_unwind(AssertUnwindSafe(f));
    WITHIN.set(WITHIN.get() - 1);
    r.ok()
}

/// To be called first of all.
pub fn else_stop() {
    let tell = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        tell(p);
        if WITHIN.get() == 0 {
            std::process::abort();
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_that_one() {
        assert_eq!(safely(|| 7), Some(7));
        assert_eq!(safely(|| "å".split_at(1).0.len()), None);
        assert_eq!((safely(|| safely(|| [1][std::hint::black_box(1)])), WITHIN.get()), (Some(None), 0));
    }
}
