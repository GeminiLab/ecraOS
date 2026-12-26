//! Task state, task status, wait state, and exit status.
//!
//! ## Documenting state transitions
//!
//! These rules explain how to document differences between a task's actual execution state and
//! its recorded state, such as a [`TaskState`] value or the `wait_state` field in
//! [`Task`](super::Task).
//!
//! - When a correct implementation performs a state transition and updates its recorded state
//!   within the same critical section, omit any temporary difference from the documentation.
//!   If the order matters or another operation must occur between them, describe the required
//!   order only in ordinary `//` comments at the implementation site.
//! - In documentation for public interfaces, omit any difference between the recorded state and
//!   the actual execution state that callers cannot observe using only public interfaces.
//!
//! ## Terminology for task state and status
//!
//! - **Task state:** Use *task state* for the internal [`TaskState`] and *task state transition*
//!   for a transition between its variants. Name the field that stores it in [`Task`](super::Task)
//!   `state`.
//! - **Task status:** Use *task status* for the public [`TaskStatus`] reported by
//!   [`Task::status`](super::Task::status) based on the task state.
//! - **Short forms:** Use *state* and *status* when their meaning is clear from context.
//! - **Actual execution state:** Use *actual execution state* when referring to the task's actual
//!   condition as distinct from its recorded state or reported status.
//! - **Task lifecycle:** Use *task lifecycle* for the whole process from task creation to exit.
//!
//! Use *scheduling* for scheduling operations and details such as CPU assignment. Avoid
//! *scheduling state*, *scheduling status*, *lifecycle state*, and *lifecycle status* as names for
//! task state or task status.
//!
//! ## Terminology for waiting
//!
//! Use these phrases in comments about waits throughout the `task` module:
//!
//! - [`Waiting`](TaskState::Waiting): *wait*, or *wait for an event, resource, or deadline*.
//! - [`Blocked`](TaskStatus::Blocked): *wait for an event or resource without a deadline*.
//! - [`Sleeping`](TaskStatus::Sleeping): *wait for a deadline*.
//! - [`TimedBlocked`](TaskStatus::TimedBlocked): *wait for an event or resource with a deadline*.
//!
//! Adjust the verb form to the sentence: “waits for” in method summaries and “is waiting for”
//! in state descriptions. Omit “without a deadline” only when the distinction is clear. Keep it
//! when comparing [`Blocked`](TaskStatus::Blocked) with [`TimedBlocked`](TaskStatus::TimedBlocked).
//!
//! Use the following terms for related operations, events, and items:
//!
//! - **Wake action:** Use *wake*, *waking*, and *woken* for all three kinds of wait.
//! - **Wake source:** Use *notification* when an event occurs or a resource becomes available.
//!   Use *timer expiration* when a deadline is reached. Reserve *timeout* for `TimedBlocked`
//!   results.
//! - **`TimedBlocked` result:** Use *notified* for the notification result
//!   ([`TimedWaitResult::Notified`]) and *timed out* for the timeout result
//!   ([`TimedWaitResult::TimedOut`]).
//! - **Wait queue operations:** Use *register* or *registration* for adding a task to a wait queue.
//!   Use *wait queue entry* for the item added to the queue. For updates to [`WaitState`], say
//!   “set the wait state to `Registered`” or “clear the wait state.” Avoid *claim*.

use expanic::bug;

use crate::{mp::LogicalCpuId, task::SchedulerTaskData};

use super::TaskBody;

/// The task status reported by [`Task::status`](super::Task::status).
///
/// Scheduling details such as the assigned CPU remain internal.
///
/// During a transition, the reported status may differ from the task's actual execution state.
/// Use the [`task`](crate::task) module's APIs to manage tasks and scheduling, and its
/// synchronization primitives to coordinate tasks. With these interfaces, applications can safely
/// ignore these differences when they use the status only for observation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskStatus {
    /// The task is created but has not yet been published as runnable.
    Created,
    /// The task is ready to be scheduled.
    Runnable,
    /// The task is running on a CPU.
    Running,
    /// The task is waiting for an event or resource without a deadline.
    Blocked,
    /// The task is waiting for a deadline.
    Sleeping,
    /// The task is waiting for an event or resource with a deadline.
    TimedBlocked,
    /// The task will not be scheduled again.
    ///
    /// Its completion may not have been published yet. Use
    /// [`JoinHandle::is_finished`](super::JoinHandle::is_finished) to check for completion.
    Exited,
}

/// Errors for invalid task state transitions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskStateError {
    /// The task is already marked as runnable.
    AlreadyRunnable,
    /// The task is already marked as running.
    AlreadyRunning,
    /// The task is not currently running on the requested CPU.
    WrongCpu,
    /// The task has exited and cannot run again.
    Exited,
    /// The current state does not permit the requested transition. This is the *fallback* variant
    /// for errors without a dedicated variant.
    InvalidTransition,
}

/// The published outcome of a task that reached `Exited`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskExitStatus {
    /// The task completed normally, either by returning or by explicitly stopping execution.
    Completed,
    // TODO: add `Panicked` here. For a task, `panic!` should terminate itself only with
    // `TaskExitStatus::Panicked` while `kpanic!` and `bug!` should terminate the whole kernel.
}

/// The result of waiting for an event or resource with a deadline.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TimedWaitResult {
    /// The task is woken by a notification.
    ///
    /// The deadline is **NOT** strict: a notification can still remove the task from the wait queue
    /// and set the result `Notified` after the deadline, if the timer handler has not already done
    /// it.
    Notified,
    /// The task is woken by the timer expiration.
    TimedOut,
}

/// A task's state for waits that use a wait queue, including any pending timed wait result.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitState {
    /// The task has neither a wait in progress in a wait queue nor a pending timed wait result.
    Idle = 0,
    /// A wait that uses a wait queue is in progress.
    ///
    /// For a wait without a deadline, waking the task clears the wait state to [`Self::Idle`].
    /// For a timed wait, waking the task records [`Self::Notified`] or [`Self::TimedOut`].
    /// Rolling back either kind of wait also clears the wait state.
    Registered = 1,
    /// The task has a pending [`TimedWaitResult::Notified`].
    Notified = 2,
    /// The task has a pending [`TimedWaitResult::TimedOut`].
    TimedOut = 3,
}

/// The kind of wait represented by [`TaskState::Waiting`].
///
/// [`Self::Blocked`] and [`Self::TimedBlocked`] use a wait queue. [`Self::Sleeping`] uses only
/// a timer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WaitKind {
    /// A wait for an event or resource without a deadline, reported as [`TaskStatus::Blocked`].
    ///
    /// A notification wakes the task, for example when another task completes, a mutex is
    /// unlocked, or a semaphore permit is released.
    Blocked,
    /// A wait for a deadline, reported as [`TaskStatus::Sleeping`].
    ///
    /// The task is woken when its timer expiration is processed.
    Sleeping,
    /// A wait for an event or resource with a deadline, reported as [`TaskStatus::TimedBlocked`].
    ///
    /// A notification or timer expiration can wake the task. The wake records a
    /// [`TimedWaitResult`].
    TimedBlocked,
}

/// The internal task state, protected by the lock in `Task::state`.
pub enum TaskState {
    /// The task is created but has not yet been published as runnable.
    Created {
        /// The task body, retained when the task becomes [`Self::InitialRunnable`].
        body: TaskBody,
    },
    /// The task is ready to run its initial trampoline when selected.
    InitialRunnable {
        /// The task body, retained when the task becomes [`Self::InitialRunning`].
        body: TaskBody,
    },
    /// The task is assigned to a CPU and the initial trampoline has yet to take the task body.
    InitialRunning {
        /// The CPU assigned to execute the initial trampoline.
        cpu_id: LogicalCpuId,
        /// The task body, to be taken by the initial trampoline.
        body: TaskBody,
    },
    /// The task is marked ready to resume.
    ///
    /// During a context switch, the outgoing task may already be marked `Runnable` while still
    /// **ineligible** for selection or enqueueing. The runtime holds it in the per-CPU `OUTGOING`
    /// slot until its context is saved, then publishes it to the scheduler.
    Runnable,
    /// The task has been assigned to a CPU for ordinary execution.
    Running {
        /// The CPU assigned to execute the task.
        cpu_id: LogicalCpuId,
    },
    /// The task is waiting for an event, resource, or deadline and cannot be selected to run
    /// until woken.
    Waiting {
        /// The kind of wait the task entered.
        kind: WaitKind,
        /// Scheduler data parked after the task's context is saved.
        ///
        /// The outer option indicates whether the context handoff has parked the data. The
        /// scheduler data itself can be absent, so `Some(None)` still records a completed handoff.
        parked: Option<SchedulerTaskData>,
    },
    /// The task will not be scheduled again.
    Exited,
}

/// Task state queries, transitions, and scheduler data handoff.
impl TaskState {
    /// Creates the task state for a new task with the given body.
    pub fn new(body: TaskBody) -> Self {
        Self::Created { body }
    }

    /// Creates the task state for an adopted root task already running on the specified CPU.
    pub fn new_adopted(cpu_id: LogicalCpuId) -> Self {
        Self::Running { cpu_id }
    }

    /// Returns the task status corresponding to this state.
    ///
    /// Initial runnable and running states are reported as [`TaskStatus::Runnable`] and
    /// [`TaskStatus::Running`]. Waiting states are reported by wait kind.
    pub fn status(&self) -> TaskStatus {
        match self {
            Self::Created { .. } => TaskStatus::Created,
            Self::InitialRunnable { .. } | Self::Runnable => TaskStatus::Runnable,
            Self::InitialRunning { .. } | Self::Running { .. } => TaskStatus::Running,
            Self::Waiting {
                kind: WaitKind::Blocked,
                ..
            } => TaskStatus::Blocked,
            Self::Waiting {
                kind: WaitKind::Sleeping,
                ..
            } => TaskStatus::Sleeping,
            Self::Waiting {
                kind: WaitKind::TimedBlocked,
                ..
            } => TaskStatus::TimedBlocked,
            Self::Exited => TaskStatus::Exited,
        }
    }

    /// Returns whether the task state records the task as running on the specified CPU.
    pub fn is_running_on(&self, cpu_id: LogicalCpuId) -> bool {
        matches!(
            self,
            Self::InitialRunning { cpu_id: owner, .. } | Self::Running { cpu_id: owner }
                if *owner == cpu_id
        )
    }

    /// Transitions a created task to [`Self::InitialRunnable`], retaining the task body.
    pub fn mark_initial_runnable(&mut self) -> Result<(), TaskStateError> {
        match self {
            Self::Created { .. } => {
                let Self::Created { body } = core::mem::replace(self, Self::Exited) else {
                    unreachable!()
                };
                *self = Self::InitialRunnable { body };
                Ok(())
            }
            Self::InitialRunnable { .. } | Self::Runnable => Err(TaskStateError::AlreadyRunnable),
            Self::InitialRunning { .. } | Self::Running { .. } => {
                Err(TaskStateError::AlreadyRunning)
            }
            Self::Exited => Err(TaskStateError::Exited),
            Self::Waiting { .. } => Err(TaskStateError::InvalidTransition),
        }
    }

    /// Assigns a runnable task to the specified CPU, retaining the task body if present.
    pub fn start_run(&mut self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        match self {
            Self::InitialRunnable { .. } => {
                // Use a dummy value to take the body out.
                let Self::InitialRunnable { body } = core::mem::replace(self, Self::Exited) else {
                    bug!("unexpected state transition");
                };
                *self = Self::InitialRunning { cpu_id, body };
                Ok(())
            }
            Self::Runnable => {
                *self = Self::Running { cpu_id };
                Ok(())
            }
            Self::InitialRunning { .. } | Self::Running { .. } => {
                Err(TaskStateError::AlreadyRunning)
            }
            Self::Exited => Err(TaskStateError::Exited),
            Self::Created { .. } | Self::Waiting { .. } => Err(TaskStateError::InvalidTransition),
        }
    }

    /// Marks a task assigned to the specified CPU runnable again.
    pub fn end_run(&mut self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        match self {
            Self::InitialRunning { cpu_id: owner, .. } if *owner == cpu_id => {
                // Use a dummy value to take the body out.
                let Self::InitialRunning { body, .. } = core::mem::replace(self, Self::Exited)
                else {
                    bug!("unexpected state transition");
                };
                *self = Self::InitialRunnable { body };
                Ok(())
            }
            Self::Running { cpu_id: owner } if *owner == cpu_id => {
                *self = Self::Runnable;
                Ok(())
            }
            Self::InitialRunning { .. } | Self::Running { .. } => Err(TaskStateError::WrongCpu),
            Self::Exited => Err(TaskStateError::Exited),
            Self::Created { .. }
            | Self::InitialRunnable { .. }
            | Self::Runnable
            | Self::Waiting { .. } => Err(TaskStateError::InvalidTransition),
        }
    }

    /// Marks the running task as waiting for an event or resource without a deadline.
    pub fn block(&mut self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        self.start_wait(cpu_id, WaitKind::Blocked)
    }

    /// Marks the running task as waiting for a deadline.
    pub fn sleep(&mut self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        self.start_wait(cpu_id, WaitKind::Sleeping)
    }

    /// Marks the running task as waiting for an event or resource with a deadline.
    pub fn timed_block(&mut self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        self.start_wait(cpu_id, WaitKind::TimedBlocked)
    }

    /// Transitions from [`Self::Running`] on the given CPU to [`Self::Waiting`] of the given kind.
    pub fn start_wait(
        &mut self,
        cpu_id: LogicalCpuId,
        kind: WaitKind,
    ) -> Result<(), TaskStateError> {
        match self {
            Self::Running { cpu_id: owner } if *owner == cpu_id => {
                *self = Self::Waiting { kind, parked: None };
                Ok(())
            }
            Self::InitialRunning { .. } => Err(TaskStateError::InvalidTransition),
            Self::Running { .. } => Err(TaskStateError::WrongCpu),
            Self::Exited => Err(TaskStateError::Exited),
            Self::Created { .. }
            | Self::InitialRunnable { .. }
            | Self::Runnable
            | Self::Waiting { .. } => Err(TaskStateError::InvalidTransition),
        }
    }

    /// Transitions from [`Self::Running`] on the specified CPU to [`Self::Exited`].
    pub fn exit(&mut self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        match self {
            Self::Running { cpu_id: owner, .. } if *owner == cpu_id => {
                *self = Self::Exited;
                Ok(())
            }
            Self::Running { .. } => Err(TaskStateError::WrongCpu),
            Self::Exited => Err(TaskStateError::Exited),
            Self::Created { .. }
            | Self::InitialRunnable { .. }
            | Self::InitialRunning { .. }
            | Self::Runnable
            | Self::Waiting { .. } => Err(TaskStateError::InvalidTransition),
        }
    }

    /// Takes the task body and transitions from [`Self::InitialRunning`] to [`Self::Running`].
    pub fn take_body(&mut self) -> Option<TaskBody> {
        match self {
            Self::InitialRunning { .. } => {
                let Self::InitialRunning { cpu_id, body } = core::mem::replace(self, Self::Exited)
                else {
                    unreachable!()
                };
                *self = Self::Running { cpu_id };
                Some(body)
            }
            _ => None,
        }
    }

    /// Wakes a waiting task, marking it as runnable and returning any parked scheduler data.
    ///
    /// Returns `None` if the task is no longer waiting or the context handoff has not yet parked
    /// the data. In the latter case, [`Self::park_sched_data`] returns it for publication.
    pub fn wake(&mut self) -> Option<SchedulerTaskData> {
        match self {
            Self::Waiting { parked, .. } => {
                let data = parked.take();
                *self = Self::Runnable;
                data
            }
            _ => None,
        }
    }

    /// Parks scheduler data if the task is still waiting.
    ///
    /// Call exactly once per wait that switches away, after saving the task's context. If a wake
    /// has already made the task runnable, returns `Some(data)` and the caller must publish the
    /// task. Otherwise, returns `None` after parking the data for [`Self::wake`].
    pub fn park_sched_data(&mut self, data: SchedulerTaskData) -> Option<SchedulerTaskData> {
        match self {
            Self::Runnable => Some(data),
            Self::Waiting { parked, .. } => {
                assert!(parked.replace(data).is_none());
                None
            }
            _ => panic!("invalid wait handoff state"),
        }
    }
}

#[cfg(test)]
mod tests {
    //! Task state transition errors.

    use alloc::boxed::Box;

    use crate::mp::LogicalCpuId;

    use super::{TaskState, TaskStateError};

    /// Checks the errors for starting or exiting a task before its trampoline takes the body.
    #[test]
    fn rejects_start_and_exit_while_initially_running() {
        let cpu = LogicalCpuId::new(0);
        let mut state = TaskState::new(Box::new(|| {}));
        state.mark_initial_runnable().unwrap();
        state.start_run(cpu).unwrap();

        assert_eq!(
            (state.start_run(cpu), state.exit(cpu)),
            (
                Err(TaskStateError::AlreadyRunning),
                Err(TaskStateError::InvalidTransition),
            ),
        );
    }
}
