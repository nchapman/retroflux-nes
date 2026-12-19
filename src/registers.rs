//! Scoped, candidate-only register observations. Not part of machine state.

use retroflux_trace::registers;
pub use retroflux_trace::registers::{Access, Register};
use std::cell::RefCell;

/// Addresses with at least one observation, in numeric order.
pub type Rows = registers::Rows<u32>;

thread_local! {
    static OBSERVATIONS: RefCell<Option<Rows>> = const { RefCell::new(None) };
}

/// Observe synchronous bus accesses on this thread for the duration of `run`.
/// Run just one machine inside the closure; calls outside it are not counted.
///
/// # Panics
/// Panics if captures are nested on the same thread.
pub fn capture<T>(run: impl FnOnce() -> T) -> (T, Rows) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            OBSERVATIONS.take();
        }
    }
    assert!(!active(), "nested register capture");
    OBSERVATIONS.set(Some(Rows::new()));
    let _reset = Reset;
    let result = run();
    (result, OBSERVATIONS.take().expect("capture active"))
}

pub(crate) fn active() -> bool {
    OBSERVATIONS.with_borrow(Option::is_some)
}

pub(crate) fn read(address: u32, value: u8) {
    OBSERVATIONS.with_borrow_mut(|current| {
        if let Some(rows) = current {
            registers::read(rows, address, value);
        }
    });
}

pub(crate) fn write(address: u32, value: u8) {
    OBSERVATIONS.with_borrow_mut(|current| {
        if let Some(rows) = current {
            registers::write(rows, address, value);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_and_finished_captures_leave_no_observations_behind() {
        let failed = std::panic::catch_unwind(|| {
            capture(|| {
                write(1, 0xff);
                capture(|| ());
            })
        });
        assert!(failed.is_err());
        read(2, 1);
        let (_, rows) = capture(|| {
            read(3, 0x81);
            read(3, 0x01);
        });
        assert_eq!(rows.len(), 1);
        let access = &rows[&3].reads;
        assert_eq!(
            (access.count, access.seen_zero, access.seen_one),
            (2, 254, 129)
        );
        assert!(capture(|| ()).1.is_empty());
    }
}
