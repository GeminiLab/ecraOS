//! The [Scheduler] contract and built-in policies for selecting runnable tasks.
//!
//! A SchedTask carries one task's scheduler-private data while the runtime transfers its unique
//! scheduling ownership between a scheduler, a CPU, and a blocked task.

use alloc::boxed::Box;
use core::any::Any;

use crate::{
    mp::LogicalCpuId,
    task::{Task, TaskId, TaskRef},
};

mod exclusive;
mod fifo;
mod per_cpu_fifo;
mod priority;

pub use exclusive::ExclusiveScheduler;
pub use fifo::FifoScheduler;
pub use per_cpu_fifo::PerCpuFifoScheduler;
pub use priority::PriorityScheduler;

/// Scheduler-private per-task data.
///
/// A payload moves between CPUs but is never borrowed by two schedulers simultaneously.
/// Its destructor may run with interrupts disabled during cancellation, migration or exit.
pub type SchedulerTaskData = Option<Box<dyn Any + Send>>;

/// The reason the runtime publishes a task to its scheduler.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnqueueReason {
    /// The task is being published for the first time.
    New,
    /// A blocked task has become runnable.
    Waked,
    /// A running task yielded or was preempted and must be scheduled again.
    Rescheduled,
}

/// A task and the scheduler-private data transferred with its scheduling ownership.
pub struct SchedTask {
    /// Shared task identity and execution state.
    pub(super) task: TaskRef,
    /// Scheduler-owned state that is never interpreted by the runtime.
    pub(super) data: SchedulerTaskData,
}

/// Construction, inspection, and ownership transfer for a scheduled task.
impl SchedTask {
    /// Creates a scheduling token from a task and its scheduler-private data.
    pub(super) fn new(task: TaskRef, data: SchedulerTaskData) -> Self {
        Self { task, data }
    }

    /// Returns the task carried by this scheduling token.
    pub fn task(&self) -> &Task {
        &self.task
    }

    /// Returns the task's stable identifier.
    pub fn task_id(&self) -> TaskId {
        self.task.id()
    }

    /// Returns the scheduler-private data, if the scheduler created any.
    pub fn data(&self) -> Option<&(dyn Any + Send)> {
        self.data.as_deref()
    }

    /// Returns mutable scheduler-private data, if the scheduler created any.
    pub fn data_mut(&mut self) -> Option<&mut (dyn Any + Send)> {
        self.data.as_deref_mut()
    }

    /// Returns scheduler-private data as a concrete immutable type.
    pub fn downcast_ref<T: Any + Send>(&self) -> Option<&T> {
        self.data.as_deref()?.downcast_ref()
    }

    /// Returns scheduler-private data as a concrete mutable type.
    pub fn downcast_mut<T: Any + Send>(&mut self) -> Option<&mut T> {
        self.data.as_deref_mut()?.downcast_mut()
    }

    /// Transfers the task and its private data out of this token.
    pub(super) fn into_parts(self) -> (TaskRef, SchedulerTaskData) {
        (self.task, self.data)
    }
}

/// A request that tells a scheduler why the runtime needs another scheduling decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleRequest {
    /// The current task voluntarily yielded.
    Yield,
    /// The current task requested a specific runnable task.
    YieldTo(TaskId),
    /// The current task reached a policy-defined preemption point.
    Preempt,
    /// The current task has blocked and cannot continue.
    Block,
    /// The current task has exited and cannot continue.
    Exit,
    /// Terminal handoff to an exact target, used by [super::exit_and_yield_to].
    ExitTo(TaskId),
}

/// The scheduler's response to a scheduling request.
pub enum ScheduleDecision {
    /// Keep the current task running.
    Continue,
    /// Transfer a runnable task to the runtime for execution.
    Switch(SchedTask),
    /// Run the runtime's idle context.
    Idle,
}

/// A scheduling request could not be satisfied.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ScheduleError {
    /// A requested target is not currently deliverable to this CPU.
    TargetUnavailable,
}

/// A CPU lifecycle operation could not be prepared.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SchedulerError {
    /// The scheduler cannot accept the requested CPU or task.
    Rejected,
    /// The scheduler could not reserve resources required for the operation.
    OutOfResources,
    /// A conflicting scheduler operation is already in progress.
    Busy,
}

/// Scheduling policy and runnable-task ownership for one domain.
///
/// Hooks may run concurrently on different CPUs and may execute with interrupts disabled.
/// Never block, switch tasks, or hold queue locks across a call back into the runtime. Only
/// schedulers with no CPU-local state can use all default CPU hooks. A failed preparation must
/// undo its own changes. Commit, cancellation and activation must not allocate or fail.
///
/// [super::switch_current_to_with] prepares the destination first. Only if it accepts does the
/// runtime ask the source to close placement. A source rejection cancels the prepared join.
/// On success the source commits before the runtime transfers the CPU and its running task.
/// The destination then commits, the task runs its callback and activation opens placement.
/// Other CPUs can still schedule and enqueue throughout. Each domain participates in at most
/// one transfer at a time, and the runtime releases both domain locks before every hook.
pub trait Scheduler: Send + Sync {
    /// Creates the scheduler-private data for a newly created task.
    ///
    /// Schedulers without per-task state may use the default None value.
    fn create_task_data(&self, _task: &Task) -> Result<SchedulerTaskData, SchedulerError> {
        Ok(None)
    }

    /// Accepts and retains a task's unique scheduling ownership.
    ///
    /// Keep the task even without a CPU. Notify eligible CPUs after releasing queue locks with
    /// [super::request_reschedule_on] when prompt preemption is needed.
    /// This operation has no recoverable failure result. An implementation that cannot retain the
    /// task must panic because returning or dropping the scheduling token would lose runnable work.
    fn enqueue(&self, task: SchedTask, reason: EnqueueReason);

    /// Chooses whether the current task continues or another task runs.
    ///
    /// An idle CPU passes None. For YieldTo and ExitTo, claim the exact target atomically or
    /// return TargetUnavailable. A rejected yield keeps the caller running. A rejected terminal
    /// handoff panics. Block and Exit must switch or idle. Select only tasks of this domain whose
    /// affinity permits this CPU. The runtime republishes outgoing work after saving its context.
    fn schedule(
        &self,
        cpu: LogicalCpuId,
        current: Option<(&Task, &mut SchedulerTaskData)>,
        request: ScheduleRequest,
    ) -> Result<ScheduleDecision, ScheduleError>;

    /// Reserves scheduler state for a CPU and its currently running task.
    ///
    /// The default implementation creates task data and requires no additional CPU resources.
    fn prepare_cpu_join(
        &self,
        _cpu: LogicalCpuId,
        task: &Task,
    ) -> Result<SchedulerTaskData, SchedulerError> {
        self.create_task_data(task)
    }

    /// Closes placement on this CPU before returning success.
    ///
    /// Redirect concurrent arrivals to other CPUs or shared storage. Leave other CPUs running.
    fn prepare_cpu_leave(&self, _cpu: LogicalCpuId, _task: &Task) -> Result<(), SchedulerError> {
        Ok(())
    }

    /// Cancels a successful CPU-join preparation after the source rejected its leave preparation.
    fn cancel_cpu_join(&self, _cpu: LogicalCpuId, _task: &Task) {}

    /// Redistributes any remaining local work inside the source domain and commits CPU removal.
    fn commit_cpu_leave(
        &self,
        _cpu: LogicalCpuId,
        _task: &Task,
        _old_data: &mut SchedulerTaskData,
    ) {
    }

    /// Commits CPU attachment while leaving the CPU inactive until activate_cpu.
    fn commit_cpu_join(&self, _cpu: LogicalCpuId, _task: &Task, _new_data: &mut SchedulerTaskData) {
    }

    /// Enables scheduling and local queue placement after a CPU join has committed.
    fn activate_cpu(&self, _cpu: LogicalCpuId) {}
}
