//! Timer queues with payloads.

use alloc::{collections::TryReserveError, vec::Vec};

use exarch::time::TimeValue;

/// A pending timer and its owned payload.
struct TimerEntry<T> {
    /// Absolute monotonic time when the timer becomes eligible to expire.
    deadline: TimeValue,
    /// Value returned to the caller on cancellation or expiration.
    payload: T,
}

/// A queue of timers with owned payloads to be expired at or after their deadlines.
///
/// Timers with the same deadline will expire in the order of enqueueing.
pub struct TimerQueue<T> {
    /// Timers in reverse expiration order, with the next timer to expire at the end.
    entries: Vec<TimerEntry<T>>,
}

/// Registration, cancellation and expiry for a timer queue.
impl<T> TimerQueue<T> {
    /// Creates an empty timer queue.
    pub const fn new() -> Self {
        Self {
            entries: Vec::new(),
        }
    }

    /// Returns the earliest pending deadline, if any.
    pub fn next_deadline(&self) -> Option<TimeValue> {
        self.entries.last().map(|entry| entry.deadline)
    }

    /// Registers a timer with payload to expire at or after the specified deadline.
    ///
    /// It expires later than existing timers with the same deadline.
    ///
    /// Allocation failure leaves the queue unchanged and returns the payload alongside the error.
    pub fn try_push(
        &mut self,
        deadline: TimeValue,
        payload: T,
    ) -> Result<(), (TryReserveError, T)> {
        if let Err(e) = self.entries.try_reserve(1) {
            return Err((e, payload));
        }
        let index = self
            .entries
            .partition_point(|entry| entry.deadline > deadline);
        self.entries.insert(index, TimerEntry { deadline, payload });
        Ok(())
    }

    /// Removes and returns the first matching payload in expiration order, if any.
    pub fn cancel_where(&mut self, mut matches: impl FnMut(&T) -> bool) -> Option<T> {
        let index = self
            .entries
            .iter()
            .rposition(|entry| matches(&entry.payload))?;
        Some(self.entries.remove(index).payload)
    }

    /// Removes the next timer due at or before `now` and returns its payload, without allocating.
    ///
    /// Returns `None` if no timer has reached its deadline.
    pub fn pop_first_expired(&mut self, now: TimeValue) -> Option<T> {
        if self.next_deadline()? > now {
            return None;
        }
        self.entries.pop().map(|entry| entry.payload)
    }
}

#[cfg(test)]
mod tests {
    //! Ownership and ordering of registered timers.

    use core::time::Duration;

    use super::TimerQueue;

    /// Cancels only the first matching payload, leaving the other timers queued in order.
    #[test]
    fn cancellation_removes_only_first_matching_payload() {
        let mut queue = TimerQueue::new();
        let deadline = Duration::from_nanos(10);
        for payload in [("a", 1), ("b", 1), ("a", 2)] {
            queue.try_push(deadline, payload).unwrap();
        }
        assert_eq!(queue.cancel_where(|&(name, _)| name == "a"), Some(("a", 1)));
        assert_eq!(queue.cancel_where(|&payload| payload == ("a", 1)), None);
        assert_eq!(queue.pop_first_expired(deadline), Some(("b", 1)));
        assert_eq!(queue.pop_first_expired(deadline), Some(("a", 2)));
    }

    /// Expires equal deadlines in registration order and leaves later ownership queued.
    #[test]
    fn expiry_keeps_equal_deadlines_in_order() {
        let mut queue = TimerQueue::new();
        let now = Duration::from_nanos(10);
        let later = Duration::from_nanos(20);
        for (payload, deadline) in [(1, later), (2, now), (3, now)] {
            queue.try_push(deadline, payload).unwrap();
        }
        assert_eq!(queue.next_deadline(), Some(now));
        assert_eq!(queue.pop_first_expired(now), Some(2));
        assert_eq!(queue.pop_first_expired(now), Some(3));
        assert_eq!(queue.pop_first_expired(now), None);
        assert_eq!(queue.next_deadline(), Some(later));
        assert_eq!(queue.pop_first_expired(later), Some(1));
        assert_eq!(queue.pop_first_expired(later), None);
    }
}
