//! Task time slices and timer tick accounting for preemption.

use core::sync::atomic::{AtomicU32, Ordering};

use nonmax::NonMaxU32;

/// A task's time slice for timer-driven preemption.
///
/// `None` disables timer-driven preemption. `Some(0)` means the time slice is exhausted and
/// continues to request preemption until the scheduler resets it.
pub struct TimeSlice {
    // TODO: replace it with atomic non-max types, see https://github.com/LPGhatguy/nonmax/issues/26
    /// Remaining timer ticks stored as the bit representation of `Option<NonMaxU32>`.
    remaining: AtomicU32,
}

/// Operations on a task time slice.
impl TimeSlice {
    /// Decodes the stored bits as an optional count of remaining timer ticks.
    const fn nonmax_from_raw_repr(raw: u32) -> Option<NonMaxU32> {
        // SAFETY: nonmax 0.5.5 wraps NonZeroU32 in a repr(transparent) type. Option uses zero
        // for None, and every nonzero u32 bit pattern represents Some(NonMaxU32).
        unsafe { core::mem::transmute(raw) }
    }

    /// Encodes an optional count of remaining timer ticks for atomic storage.
    const fn nonmax_to_raw_repr(val: Option<NonMaxU32>) -> u32 {
        // SAFETY: The representation described in nonmax_from_raw_repr is one initialized u32.
        unsafe { core::mem::transmute(val) }
    }

    /// Creates a disabled time slice.
    pub const fn disabled() -> Self {
        Self {
            remaining: AtomicU32::new(Self::nonmax_to_raw_repr(None)),
        }
    }

    /// Sets the remaining timer ticks, using `None` to disable the time slice.
    pub fn store(&self, slice: Option<NonMaxU32>) {
        self.remaining
            .store(Self::nonmax_to_raw_repr(slice), Ordering::Release);
    }

    /// Decrement the time slice by one timer tick and reports whether the time slice is exhausted.
    ///
    /// Returns false for a disabled time slice and true for a time slice that reaches or is
    /// already at zero remaining timer ticks.
    pub fn decrement(&self) -> bool {
        let mut current_raw = self.remaining.load(Ordering::Acquire);
        loop {
            let current = Self::nonmax_from_raw_repr(current_raw);
            let Some(slice) = current else {
                return false;
            };
            let slice = slice.get();
            if slice == 0 {
                return true;
            }
            // SAFETY: slice is positive, so slice - 1 cannot equal u32::MAX.
            let new_raw =
                Self::nonmax_to_raw_repr(Some(unsafe { NonMaxU32::new_unchecked(slice - 1) }));
            current_raw = match self.remaining.compare_exchange_weak(
                current_raw,
                new_raw,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return slice == 1,
                Err(observed) => observed,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    //! Timer tick accounting for disabled and exhausted time slices.

    use nonmax::NonMaxU32;

    use super::TimeSlice;

    /// Distinguishes a disabled time slice from one that continues to report exhaustion.
    #[test]
    fn disabled_and_exhausted_slices_have_distinct_behavior() {
        let disabled = TimeSlice::disabled();
        assert!(!disabled.decrement());

        let enabled = TimeSlice::disabled();
        enabled.store(Some(NonMaxU32::new(1).unwrap()));
        assert!(enabled.decrement());
        assert!(enabled.decrement());
        enabled.store(None);
        assert!(!enabled.decrement());
    }
}
