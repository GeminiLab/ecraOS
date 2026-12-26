//! Wait queues for task joins.

use alloc::vec::Vec;

use exspin::{SpinNoIrq, SpinNoIrqGuard};

use crate::mp::LogicalCpuId;

use super::super::{TaskError, TaskRef};

/// A queue for tasks blocked while joining the same target task.
pub struct JoinerQueue {
    /// Strong references to registered joiners in registration order.
    entries: SpinNoIrq<Vec<TaskRef>>,
}

/// Registration and removal of completion waiters.
impl JoinerQueue {
    /// Creates an empty completion wait queue.
    pub const fn new() -> Self {
        Self {
            entries: SpinNoIrq::new(Vec::new()),
        }
    }

    /// Locks the queue with local interrupts disabled.
    pub fn lock(&self) -> JoinerQueueGuard<'_> {
        JoinerQueueGuard {
            entries: self.entries.lock(),
        }
    }

    /// Takes all registered joiners in registration order for the scheduler to wake.
    ///
    /// This method will acquire the lock so the caller must not hold the lock of the queue when
    /// calling it.
    ///
    /// The caller must publish the completion before calling this method to prevent lost wakeup.
    pub fn take_all(&self) -> Vec<TaskRef> {
        core::mem::take(&mut *self.entries.lock())
    }
}

/// Exclusive access covering the completion check and waiter registration.
pub struct JoinerQueueGuard<'a> {
    /// Locked access to the registered joiners.
    entries: SpinNoIrqGuard<'a, Vec<TaskRef>>,
}

/// Registration under the completion queue lock.
impl JoinerQueueGuard<'_> {
    /// Registers the current task to wait for the target to finish.
    ///
    /// On success, marks the current task as waiting and adds it to the queue. Check that the
    /// target has not published completion while holding this guard, then register before
    /// releasing it. Drop the guard before switching to another task.
    ///
    /// Returns [`TaskError::AlreadyWaiting`] if a wait that uses a wait queue is already in
    /// progress for the task or a timed wait result is pending. Returns [`TaskError::CannotBlock`]
    /// if the task cannot enter the waiting state on the specified CPU.
    /// Returns [`TaskError::AllocationFailed`] when unable to extend the queue.
    pub fn register(&mut self, current: TaskRef, cpu_id: LogicalCpuId) -> Result<(), TaskError> {
        self.entries
            .try_reserve(1)
            .map_err(|_| TaskError::AllocationFailed)?;
        current.set_wait_state()?;
        if current.block(cpu_id).is_err() {
            current.clear_wait_state();
            return Err(TaskError::CannotBlock);
        }
        self.entries.push(current);
        Ok(())
    }
}
