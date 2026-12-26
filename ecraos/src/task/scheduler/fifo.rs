//! Shared runnable queue and FIFO selection.

use alloc::collections::VecDeque;

use exspin::SpinNoIrq;

use crate::{
    mp::LogicalCpuId,
    task::{
        EnqueueReason, SchedTask, ScheduleDecision, ScheduleError, ScheduleRequest, Scheduler,
        SchedulerError, SchedulerTaskData, Task, request_reschedule, request_reschedule_on,
    },
};

/// One FIFO shared by all CPUs. Selection skips ineligible tasks without reordering them.
///
/// With timer preemption this gives round-robin service among eligible peers.
pub struct FifoScheduler {
    /// Runnable tasks in publication order, including work awaiting a matching CPU.
    runnable: SpinNoIrq<VecDeque<SchedTask>>,
    /// CPUs available for enqueue notifications, separate from runtime membership.
    active: SpinNoIrq<u64>,
}

/// Construction and startup of the shared FIFO.
impl FifoScheduler {
    /// Creates an empty FIFO without active CPUs.
    pub const fn new() -> Self {
        Self {
            runnable: SpinNoIrq::new(VecDeque::new()),
            active: SpinNoIrq::new(0),
        }
    }

    /// Starts with the boot CPU already attached and no task data for its root.
    pub(in crate::task) fn bootstrap(cpu: LogicalCpuId) -> Self {
        let scheduler = Self::new();
        scheduler.activate_cpu(cpu);
        scheduler
    }

    /// Claims a directed target or lets the policy pick an eligible index under the queue lock.
    ///
    /// The picker receives this CPU's affinity bit. Returning None keeps a runnable caller on
    /// the CPU or selects idle when blocking or exiting.
    pub(super) fn select(
        &self,
        cpu: LogicalCpuId,
        current: Option<(&Task, &mut SchedulerTaskData)>,
        request: ScheduleRequest,
        pick: impl FnOnce(&VecDeque<SchedTask>, u64) -> Option<usize>,
    ) -> Result<ScheduleDecision, ScheduleError> {
        let target = match request {
            ScheduleRequest::YieldTo(id) if current.is_some_and(|(task, _)| task.id() == id) => {
                return Ok(ScheduleDecision::Continue);
            }
            ScheduleRequest::YieldTo(id) | ScheduleRequest::ExitTo(id) => Some(id),
            _ => None,
        };
        let bit = 1u64 << cpu.into_repr();
        let mut runnable = self.runnable.lock();
        let index = if let Some(id) = target {
            runnable
                .iter()
                .position(|task| task.task_id() == id && task.task().affinity() & bit != 0)
        } else {
            pick(&runnable, bit)
        };
        if let Some(index) = index {
            return Ok(ScheduleDecision::Switch(runnable.remove(index).unwrap()));
        }
        match request {
            ScheduleRequest::YieldTo(_) | ScheduleRequest::ExitTo(_) => {
                Err(ScheduleError::TargetUnavailable)
            }
            ScheduleRequest::Block | ScheduleRequest::Exit => Ok(ScheduleDecision::Idle),
            _ => Ok(ScheduleDecision::Continue),
        }
    }
}

/// Default construction of a shared FIFO.
impl Default for FifoScheduler {
    /// Creates an empty FIFO scheduler.
    fn default() -> Self {
        Self::new()
    }
}

/// Shared FIFO operations. Leaving CPUs have no local queue to drain.
impl Scheduler for FifoScheduler {
    /// Notifies one eligible CPU after publication.
    ///
    /// Requeued tasks wait for a normal slice. Requesting immediate local preemption here would
    /// preempt the new task on every IRQ.
    fn enqueue(&self, task: SchedTask, reason: EnqueueReason) {
        let affinity = task.task().affinity();
        self.runnable.lock().push_back(task);
        if reason != EnqueueReason::Rescheduled {
            let eligible = *self.active.lock() & affinity;
            if eligible != 0 {
                let cpu = LogicalCpuId::new(eligible.trailing_zeros() as usize);
                if let Err(error) = request_reschedule_on(cpu) {
                    log::warn!("FIFO notification failed: {error:?}");
                }
            }
        }
    }

    /// Removes the oldest eligible entry, or the exact requested target, under one queue lock.
    fn schedule(
        &self,
        cpu: LogicalCpuId,
        current: Option<(&Task, &mut SchedulerTaskData)>,
        request: ScheduleRequest,
    ) -> Result<ScheduleDecision, ScheduleError> {
        self.select(cpu, current, request, |queue, bit| {
            queue
                .iter()
                .position(|task| task.task().affinity() & bit != 0)
        })
    }

    /// Stops notifying a departing CPU. Shared queued work stays in this domain.
    fn prepare_cpu_leave(&self, cpu: LogicalCpuId, _task: &Task) -> Result<(), SchedulerError> {
        *self.active.lock() &= !(1u64 << cpu.into_repr());
        Ok(())
    }

    /// Makes the CPU eligible for notifications and requests a check of retained work.
    fn activate_cpu(&self, cpu: LogicalCpuId) {
        *self.active.lock() |= 1u64 << cpu.into_repr();
        if !self.runnable.lock().is_empty() {
            request_reschedule();
        }
    }
}
