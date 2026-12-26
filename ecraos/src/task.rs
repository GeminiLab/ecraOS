//! Kernel tasks, scheduling domains, and blocking synchronization.
//!
//! # Running tasks
//!
//! After the kernel adopts each CPU's boot stack as its root task, use [`spawn`] to run a closure
//! in that CPU's scheduling domain. The returned [`JoinHandle`] observes completion without
//! keeping the task's stack alive. Dropping the handle does not stop the task.
//!
//! [`yield_now`] lets other runnable work proceed. [`sleep`] and [`sleep_until`] wait for a
//! monotonic deadline. A timer makes the task eligible to run, so resumption may be later than the
//! requested deadline. Use [`Mutex`], [`Condvar`], or [`Semaphore`] to wait for shared state.
//! Operations that may block do so only for the calling task. Call them from an ordinary task
//! with interrupts enabled and no preemption guard held. Other tasks can notify waiters or make
//! resources available through the synchronization primitive.
//!
//! # Scheduling domains
//!
//! A [SchedulingDomain] owns one [Scheduler]. [create_domain] uses [FifoScheduler], which
//! shares a FIFO among all member CPUs. Pass a policy from [scheduler] or your own implementation
//! to [create_domain_with_scheduler]. [`DrainableDeque`](queues::DrainableDeque) provides storage
//! for schedulers that need to close a queue and transfer its runnable tasks as a batch.
//! Each CPU starts in its own cooperative domain. A preemptive domain can also switch at
//! interrupt exit when a reschedule request is pending and the interrupted task is outside a
//! preemption guard. Use [`switch_current_to`] to move the running task and its CPU together.
//! [`SchedulingDomain::spawn`] can create work for another domain, including one without CPUs.
//! A domain remains registered until [`destroy_domain`] confirms that the registry is its only
//! strong owner and that no CPUs or live tasks remain.
//!
//! # Context handoff
//!
//! Each CPU holds its running [SchedTask] in a current slot. With interrupts disabled the
//! runtime moves it to the outgoing slot, installs the selected task as current, then switches
//! stacks. Only the incoming stack can return the outgoing task to its scheduler. If a wake
//! arrived before the context was saved, the incoming stack publishes the task. Otherwise a
//! blocked task retains its scheduling data until the winning waker publishes it.
//! Task stacks are reclaimed after execution has left them and the last [`TaskRef`] is dropped.

// TODO: Allow one task to suspend and resume another through a task control API separate from
// synchronization waits.

pub mod domain;
pub mod error;
pub mod queues;
mod runtime;
pub mod scheduler;
mod stack;
pub mod sync;
mod task_def;
pub mod trace;

pub use domain::{
    CpuMask, DomainError, DomainId, DomainLifecycle, DomainPolicy, DomainRef, SchedulingDomain,
    create_domain, create_domain_with_scheduler, destroy_domain, lookup_domain,
};
pub use error::TaskError;
#[cfg(feature = "foundation-test")]
pub(crate) use runtime::wake_from_stale_sleep_timer;
pub use runtime::{
    RescheduleGuard, can_schedule_now, current_domain, current_task_id,
    current_task_ref as current_task, domain_id_on, exit_and_yield_to,
    init_current_cpu as init_scheduler_current_cpu, next_sleep_deadline, request_reschedule,
    request_reschedule_on, run_idle, sleep, sleep_until, spawn, switch_current_to,
    switch_current_to_with, timer_tick, wake_sleepers, yield_now, yield_to,
};
pub(crate) use runtime::{disable_preempt, enable_preempt, interrupt_exit};
pub use scheduler::ScheduleError as TargetError;
pub use scheduler::{
    EnqueueReason, ExclusiveScheduler, FifoScheduler, PerCpuFifoScheduler, PriorityScheduler,
    SchedTask, ScheduleDecision, ScheduleError, ScheduleRequest, Scheduler, SchedulerError,
    SchedulerTaskData,
};
#[cfg(feature = "foundation-test")]
pub(crate) use stack::reap_released_stacks as reap_exited_stacks;
#[cfg(feature = "foundation-test")]
pub(crate) use sync::yield_before_next_sync_wait;
pub use sync::{Condvar, Mutex, MutexGuard, Semaphore};
pub use task_def::{
    JoinHandle, Task, TaskExitStatus, TaskId, TaskRef, TaskStatus, TimedWaitResult, WeakTaskRef,
};
pub use trace::{TraceEvent, TraceEventKind, TraceRing};
