//! Bounded scheduler trace records.
//!
//! The scheduler records events without allocating. A full ring overwrites its oldest record.

use super::{DomainId, TaskId};

/// A scheduler trace event category.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TraceEventKind {
    /// A task became runnable.
    Enqueue,
    /// A task began executing.
    Switch,
    /// A task blocked.
    Block,
    /// A task exited.
    Exit,
    /// A timer or remote path requested a safe-point reschedule.
    ReschedulePending,
}

/// One compact scheduler trace record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TraceEvent {
    /// Per-ring sequence number, wrapping after `u64::MAX`.
    pub sequence: u64,
    /// Event category.
    pub kind: TraceEventKind,
    /// Task identity associated with the event.
    pub task_id: TaskId,
    /// Domain identity associated with the event.
    pub domain_id: DomainId,
}

/// A fixed-capacity overwrite ring for scheduler trace records.
pub struct TraceRing<const CAPACITY: usize> {
    /// Event slots, with vacant entries until the ring first fills.
    entries: [Option<TraceEvent>; CAPACITY],
    /// Slot used by the next write.
    next: usize,
    /// Sequence number of the next event.
    sequence: u64,
    /// Saturating count of overwritten records.
    dropped: u64,
}

/// Construction, recording, and snapshots for a trace ring.
impl<const CAPACITY: usize> TraceRing<CAPACITY> {
    /// Creates an empty trace ring.
    pub const fn new() -> Self {
        Self {
            entries: [None; CAPACITY],
            next: 0,
            sequence: 0,
            dropped: 0,
        }
    }

    /// Appends one event and returns its assigned sequence number.
    ///
    /// # Panics
    ///
    /// Panics when the ring has zero capacity.
    pub fn push(&mut self, kind: TraceEventKind, task_id: TaskId, domain_id: DomainId) -> u64 {
        assert!(CAPACITY != 0, "trace ring capacity must be positive");
        let sequence = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        if self.entries[self.next].is_some() {
            self.dropped = self.dropped.saturating_add(1);
        }
        self.entries[self.next] = Some(TraceEvent {
            sequence,
            kind,
            task_id,
            domain_id,
        });
        self.next = (self.next + 1) % CAPACITY;
        sequence
    }

    /// Returns the number of overwritten records.
    pub const fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Returns a chronological snapshot without allocating.
    ///
    /// Copies at most `OUT` events starting with the oldest retained record. The second result
    /// counts those events and unused output slots remain `None`.
    pub fn snapshot<const OUT: usize>(&self) -> ([Option<TraceEvent>; OUT], usize) {
        let mut output = [None; OUT];
        let mut count = 0;
        let start = if self.entries.iter().all(Option::is_some) {
            self.next
        } else {
            0
        };
        for offset in 0..CAPACITY {
            if count == OUT {
                break;
            }
            if let Some(event) = self.entries[(start + offset) % CAPACITY] {
                output[count] = Some(event);
                count += 1;
            }
        }
        (output, count)
    }
}

/// Default construction of an empty trace ring.
impl<const CAPACITY: usize> Default for TraceRing<CAPACITY> {
    /// Creates an empty ring with the requested capacity.
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    //! Trace ring overwrite and snapshot ordering.

    use super::{DomainId, TaskId, TraceEventKind, TraceRing};

    /// Retains the newest records while reporting them in chronological order.
    #[test]
    fn overwrite_and_snapshot_are_chronological() {
        let mut ring = TraceRing::<2>::new();
        ring.push(TraceEventKind::Enqueue, TaskId::new(1), DomainId::new(2));
        ring.push(TraceEventKind::Switch, TaskId::new(3), DomainId::new(4));
        ring.push(TraceEventKind::Exit, TaskId::new(5), DomainId::new(6));
        let (events, count) = ring.snapshot::<2>();
        assert_eq!(count, 2);
        assert_eq!(events[0].unwrap().task_id, TaskId::new(3));
        assert_eq!(events[1].unwrap().task_id, TaskId::new(5));
        assert_eq!(ring.dropped(), 1);
    }
}
