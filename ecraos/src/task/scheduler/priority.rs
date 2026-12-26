//! Fixed priorities with FIFO ordering among equally eligible tasks.

use alloc::boxed::Box;
use core::cmp::Reverse;

use crate::{
    mp::LogicalCpuId,
    task::{
        EnqueueReason, SchedTask, ScheduleDecision, ScheduleError, ScheduleRequest, Scheduler,
        SchedulerError, SchedulerTaskData, Task,
    },
};

use super::FifoScheduler;

/// A shared queue that runs the highest eligible priority first. Larger values win.
///
/// Yield and preemption rotate equal priorities but never displace a higher priority with a
/// lower one. A task may explicitly yield to a lower priority. Lower priorities can starve
/// while higher priorities remain runnable. Selection scans the queue once, without allocation.
pub struct PriorityScheduler<F> {
    /// Assigns a priority once per admission, outside the queue lock.
    classify: F,
    /// Handles storage, directed claims and CPU notifications in publication order.
    queue: FifoScheduler,
}

/// Construction with an application-supplied classification rule.
impl<F: Fn(&Task) -> u8 + Send + Sync> PriorityScheduler<F> {
    /// Creates a scheduler that calls the classifier when spawning or preparing a CPU join.
    ///
    /// A joining task still belongs to its source domain during classification. The classifier
    /// must not block and may be called even for a transfer that is later canceled.
    pub const fn new(classify: F) -> Self {
        Self {
            classify,
            queue: FifoScheduler::new(),
        }
    }
}

/// Priority admission and selection over the shared FIFO.
impl<F: Fn(&Task) -> u8 + Send + Sync> Scheduler for PriorityScheduler<F> {
    /// Retains the assigned priority across yields, blocks and wakes.
    fn create_task_data(&self, task: &Task) -> Result<SchedulerTaskData, SchedulerError> {
        Ok(Some(Box::new((self.classify)(task))))
    }

    /// Appends at the tail so ties are resolved by oldest publication.
    fn enqueue(&self, task: SchedTask, reason: EnqueueReason) {
        self.queue.enqueue(task, reason);
    }

    /// Selects the first highest priority after filtering by affinity and current eligibility.
    fn schedule(
        &self,
        cpu: LogicalCpuId,
        current: Option<(&Task, &mut SchedulerTaskData)>,
        request: ScheduleRequest,
    ) -> Result<ScheduleDecision, ScheduleError> {
        let minimum = match (request, current.as_ref()) {
            (ScheduleRequest::Yield | ScheduleRequest::Preempt, Some((_, data))) => *data
                .as_ref()
                .and_then(|value| value.downcast_ref::<u8>())
                .expect("missing current priority"),
            _ => 0,
        };
        self.queue.select(cpu, current, request, |queue, bit| {
            queue
                .iter()
                .enumerate()
                .filter(|(_, task)| task.task().affinity() & bit != 0)
                .map(|(index, task)| {
                    (
                        index,
                        *task.downcast_ref::<u8>().expect("missing queued priority"),
                    )
                })
                .filter(|&(_, priority)| priority >= minimum)
                .min_by_key(|&(_, priority)| Reverse(priority))
                .map(|(index, _)| index)
        })
    }

    /// Stops notifications without moving queued tasks out of the domain.
    fn prepare_cpu_leave(&self, cpu: LogicalCpuId, task: &Task) -> Result<(), SchedulerError> {
        self.queue.prepare_cpu_leave(cpu, task)
    }

    /// Opens notifications after the joining task completes its migration callback.
    fn activate_cpu(&self, cpu: LogicalCpuId) {
        self.queue.activate_cpu(cpu);
    }
}
