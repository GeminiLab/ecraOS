//! Errors returned by task, synchronization, and scheduling operations.

/// Unified task and synchronization operation errors.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskError {
    /// The caller is not an ordinary task.
    NotTaskContext,
    /// The caller is inside a critical section.
    InCriticalSection,
    /// The requested operation cannot block.
    CannotBlock,
    /// A wait that uses a wait queue is already in progress, or a timed wait result is pending.
    AlreadyWaiting,
    /// The operation would cause a deadlock.
    WouldDeadlock,
    /// A one-shot join handle was already consumed.
    AlreadyJoined,
    /// A timed operation reached its deadline.
    TimedOut,
    /// Required scheduler storage could not be allocated.
    AllocationFailed,
    /// A target task or domain is invalid.
    InvalidTarget,
    /// Outstanding ownership prevents the operation.
    Busy,
    /// The domain is permanently destroyed.
    DomainDestroyed,
}
