//! CPU-local FIFOs with a shared backlog for draining and temporarily unplaceable work.

use alloc::collections::VecDeque;
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use exspin::SpinNoIrq;

use crate::{
    mp::{self, LogicalCpuId},
    task::{
        EnqueueReason, SchedTask, ScheduleDecision, ScheduleError, ScheduleRequest, Scheduler,
        SchedulerError, SchedulerTaskData, Task, TaskId,
        queues::{DrainableDeque, DrainableDequeError, DrainableDequeState},
        request_reschedule_on,
    },
};

/// One CPU's FIFO and turn in the rotation with shared work.
struct RunQueue {
    /// Runnable tasks placed on this CPU, closed for transfer when the CPU leaves.
    tasks: DrainableDeque<SchedTask>,
    /// Gives shared work the next turn after a successful local selection.
    pending_first: bool,
}

/// Shared FIFO with space promised to the domain's single departing CPU.
struct PendingQueue<T> {
    /// Includes tasks whose affinity currently excludes every active CPU.
    tasks: VecDeque<T>,
    /// Slots ordinary publishers must leave free until the drain commits.
    reserved: usize,
}

/// Capacity accounting for ordinary arrivals and a concurrent CPU departure.
impl<T> PendingQueue<T> {
    /// Creates an empty backlog with no outstanding departure.
    const fn new() -> Self {
        Self {
            tasks: VecDeque::new(),
            reserved: 0,
        }
    }

    /// Reserves the exact batch size before the source queue closes.
    fn prepare(&mut self, count: usize) -> Result<(), SchedulerError> {
        assert_eq!(self.reserved, 0);
        self.tasks
            .try_reserve(count)
            .map_err(|_| SchedulerError::OutOfResources)?;
        self.reserved = count;
        Ok(())
    }

    /// Retains an ordinary arrival without consuming any promised slots.
    fn push(&mut self, task: T) {
        self.tasks.reserve(self.reserved + 1);
        self.tasks.push_back(task);
    }

    /// Appends the closed queue using only space reserved during preparation.
    fn commit(&mut self, mut batch: VecDeque<T>) {
        assert_eq!(self.reserved, batch.len());
        assert!(self.tasks.capacity() - self.tasks.len() >= self.reserved);
        self.tasks.append(&mut batch);
        self.reserved = 0;
    }
}

/// A FIFO per active CPU with affinity-aware stealing within one domain.
///
/// Placement prefers the publishing CPU, otherwise the lowest eligible CPU. A CPU alternates
/// between its own FIFO and eligible shared work. When both are empty it can steal from another
/// CPU. FIFO order applies within each queue, not across the whole domain. Directed requests can
/// claim an eligible task from any queue.
///
/// A leaving CPU transfers its queue to this scheduler's shared FIFO. Work survives the last
/// CPU's departure and becomes selectable as matching CPUs activate. The only nested lock order
/// is one local queue followed by the shared FIFO. No two CPU queues are locked together.
pub struct PerCpuFifoScheduler {
    /// One queue for each logical CPU representable by task affinity.
    queues: [SpinNoIrq<RunQueue>; u64::BITS as usize],
    /// Placement candidates. The queue lock decides whether a candidate still accepts work.
    active: AtomicU64,
    /// Runnable tasks awaiting an eligible CPU or transferred from a departing queue.
    pending: SpinNoIrq<PendingQueue<SchedTask>>,
    /// Lets ordinary local scheduling skip the shared lock while the backlog is empty.
    has_pending: AtomicBool,
}

/// Placement and selection within a single scheduling domain.
impl PerCpuFifoScheduler {
    /// Creates a scheduler with all CPU queues closed.
    pub const fn new() -> Self {
        Self {
            queues: [const {
                SpinNoIrq::new(RunQueue {
                    tasks: DrainableDeque::new(),
                    pending_first: false,
                })
            }; u64::BITS as usize],
            active: AtomicU64::new(0),
            pending: SpinNoIrq::new(PendingQueue::new()),
            has_pending: AtomicBool::new(false),
        }
    }

    /// Returns the queue for a CPU validated by runtime initialization or the affinity mask.
    fn local(&self, cpu: LogicalCpuId) -> &SpinNoIrq<RunQueue> {
        &self.queues[cpu.into_repr()]
    }

    /// Publishes to a queue that is still open, retrying if a departure won the race.
    fn place(&self, mut task: SchedTask) -> Option<LogicalCpuId> {
        let affinity = task.task().affinity();
        let here = mp::current_cpu_id();
        loop {
            let eligible = self.active.load(Ordering::Acquire) & affinity;
            if eligible == 0 {
                let mut pending = self.pending.lock();
                // Activation checks the backlog under this same lock. Either it observes the
                // new entry, or this publisher sees the active CPU and retries placement.
                if self.active.load(Ordering::Acquire) & affinity != 0 {
                    continue;
                }
                pending.push(task);
                self.has_pending.store(true, Ordering::Release);
                return None;
            }
            let cpu = if eligible & (1u64 << here.into_repr()) != 0 {
                here
            } else {
                LogicalCpuId::new(eligible.trailing_zeros() as usize)
            };
            match self.local(cpu).lock().tasks.push_back(task) {
                Ok(()) => return Some(cpu),
                Err((DrainableDequeError::NotActive, returned)) => task = returned,
                Err((error, _)) => panic!("cannot retain runnable task: {error:?}"),
            }
        }
    }

    /// Claims the oldest eligible shared task, optionally restricted to an exact ID.
    fn take_pending(&self, bit: u64, target: Option<TaskId>) -> Option<SchedTask> {
        if !self.has_pending.load(Ordering::Acquire) {
            return None;
        }
        let mut pending = self.pending.lock();
        let index = pending.tasks.iter().position(|task| {
            task.task().affinity() & bit != 0 && target.is_none_or(|id| id == task.task_id())
        })?;
        let task = pending.tasks.remove(index);
        if pending.tasks.is_empty() {
            self.has_pending.store(false, Ordering::Release);
        }
        task
    }

    /// Selects local and shared work in turn, skipping an empty or ineligible source.
    fn pick(&self, cpu: LogicalCpuId) -> Option<SchedTask> {
        let bit = 1u64 << cpu.into_repr();
        {
            let mut local = self.local(cpu).lock();
            if local.pending_first
                && let Some(task) = self.take_pending(bit, None)
            {
                local.pending_first = false;
                return Some(task);
            }
            if let Some(task) = local.tasks.pop_front().expect("inactive scheduling CPU") {
                local.pending_first = true;
                return Some(task);
            }
            if !local.pending_first
                && let Some(task) = self.take_pending(bit, None)
            {
                return Some(task);
            }
        }
        self.scan(self.active.load(Ordering::Acquire) & !bit, |queue| {
            let eligible = |task: &SchedTask| task.task().affinity() & bit != 0;
            // A pinned tail must not hide earlier stealable tasks.
            queue
                .pop_back_if(eligible)
                .ok()?
                .or_else(|| queue.pop_first(eligible).ok().flatten())
        })
    }

    /// Visits candidate queues one at a time, claiming at most one task under its queue lock.
    fn scan(
        &self,
        mut mask: u64,
        claim: impl Fn(&mut DrainableDeque<SchedTask>) -> Option<SchedTask>,
    ) -> Option<SchedTask> {
        while mask != 0 {
            let index = mask.trailing_zeros() as usize;
            mask &= mask - 1;
            if let Some(task) = claim(&mut self.queues[index].lock().tasks) {
                return Some(task);
            }
        }
        None
    }

    /// Requests a scheduling check after releasing all queue locks.
    fn notify(cpu: LogicalCpuId) {
        if let Err(error) = request_reschedule_on(cpu) {
            log::warn!("per-CPU FIFO notification failed: {error:?}");
        }
    }
}

/// Default construction without attached CPUs.
impl Default for PerCpuFifoScheduler {
    /// Creates an empty scheduler.
    fn default() -> Self {
        Self::new()
    }
}

/// Local selection, remote claims and CPU transfers for the domain.
impl Scheduler for PerCpuFifoScheduler {
    /// Notifies the chosen CPU for new or woken work. Requeues wait for a normal slice.
    fn enqueue(&self, task: SchedTask, reason: EnqueueReason) {
        if let Some(cpu) = self.place(task)
            && reason != EnqueueReason::Rescheduled
        {
            Self::notify(cpu);
        }
    }

    /// Claims only the requested task on directed handoff, even if another queue has work.
    fn schedule(
        &self,
        cpu: LogicalCpuId,
        current: Option<(&Task, &mut SchedulerTaskData)>,
        request: ScheduleRequest,
    ) -> Result<ScheduleDecision, ScheduleError> {
        match request {
            ScheduleRequest::YieldTo(id) if current.is_some_and(|(task, _)| task.id() == id) => {
                return Ok(ScheduleDecision::Continue);
            }
            ScheduleRequest::YieldTo(id) | ScheduleRequest::ExitTo(id) => {
                let bit = 1u64 << cpu.into_repr();
                return self
                    .scan(self.active.load(Ordering::Acquire), |queue| {
                        queue
                            .pop_first(|task| {
                                task.task_id() == id && task.task().affinity() & bit != 0
                            })
                            .ok()
                            .flatten()
                    })
                    .or_else(|| self.take_pending(bit, Some(id)))
                    .map(ScheduleDecision::Switch)
                    .ok_or(ScheduleError::TargetUnavailable);
            }
            _ => {}
        }
        Ok(match self.pick(cpu) {
            Some(task) => ScheduleDecision::Switch(task),
            None if matches!(request, ScheduleRequest::Block | ScheduleRequest::Exit) => {
                ScheduleDecision::Idle
            }
            None => ScheduleDecision::Continue,
        })
    }

    /// Validates the prebuilt queue. Nothing is published or reserved until activation, so
    /// cancellation and join commit need no scheduler-side changes.
    fn prepare_cpu_join(
        &self,
        cpu: LogicalCpuId,
        task: &Task,
    ) -> Result<SchedulerTaskData, SchedulerError> {
        if task.affinity() & (1u64 << cpu.into_repr()) == 0 {
            return Err(SchedulerError::Rejected);
        }
        if self.local(cpu).lock().tasks.state() != DrainableDequeState::Inactive {
            return Err(SchedulerError::Busy);
        }
        Ok(None)
    }

    /// Fixes the batch size under the local lock. Failure leaves placement open.
    fn prepare_cpu_leave(&self, cpu: LogicalCpuId, _task: &Task) -> Result<(), SchedulerError> {
        let mut local = self.local(cpu).lock();
        self.pending.lock().prepare(local.tasks.len())?;
        local
            .tasks
            .begin_draining()
            .expect("departing CPU queue is not active");
        self.active
            .fetch_and(!(1u64 << cpu.into_repr()), Ordering::Release);
        Ok(())
    }

    /// Transfers the frozen batch without allocating and notifies remaining eligible CPUs.
    fn commit_cpu_leave(&self, cpu: LogicalCpuId, _task: &Task, _old_data: &mut SchedulerTaskData) {
        let batch = {
            let mut local = self.local(cpu).lock();
            local.tasks.drain().unwrap()
        };
        let affinity = batch
            .iter()
            .fold(0, |mask, task| mask | task.task().affinity());
        {
            let mut pending = self.pending.lock();
            pending.commit(batch);
            self.has_pending
                .store(!pending.tasks.is_empty(), Ordering::Release);
        }
        let mut eligible = self.active.load(Ordering::Acquire) & affinity;
        while eligible != 0 {
            Self::notify(LogicalCpuId::new(eligible.trailing_zeros() as usize));
            eligible &= eligible - 1;
        }
    }

    /// Opens placement only after the joining task finishes its migration callback.
    fn activate_cpu(&self, cpu: LogicalCpuId) {
        let bit = 1u64 << cpu.into_repr();
        {
            let mut local = self.local(cpu).lock();
            local.tasks.activate().unwrap();
            local.pending_first = true;
            self.active.fetch_or(bit, Ordering::Release);
        }
        if self
            .pending
            .lock()
            .tasks
            .iter()
            .any(|task| task.task().affinity() & bit != 0)
        {
            Self::notify(cpu);
        }
    }
}

#[cfg(test)]
mod tests {
    //! Capacity and ordering when a CPU leaves during ordinary publication.

    use super::{PendingQueue, SchedulerError, VecDeque};

    /// Forces growth between preparation and commit, then verifies an allocation-free append.
    #[test]
    fn arrivals_preserve_the_drain_reservation() {
        let mut pending = PendingQueue::new();
        pending.prepare(3).unwrap();
        let arrivals = pending.tasks.capacity() + 1;
        for id in 0..arrivals {
            pending.push(id);
        }
        let capacity = pending.tasks.capacity();
        pending.commit(VecDeque::from([arrivals, arrivals + 1, arrivals + 2]));
        assert_eq!(pending.tasks.capacity(), capacity);
        assert!(pending.tasks.iter().copied().eq(0..arrivals + 3));
        pending.prepare(0).unwrap();
        pending.commit(VecDeque::new());
        assert_eq!(pending.tasks.len(), arrivals + 3);
    }

    /// A failed reservation leaves previous work intact and allows another departure.
    #[test]
    fn failed_prepare_can_retry() {
        let mut pending = PendingQueue::new();
        pending.push(1);
        assert_eq!(
            pending.prepare(usize::MAX),
            Err(SchedulerError::OutOfResources)
        );
        pending.prepare(1).unwrap();
        pending.commit(VecDeque::from([2]));
        assert_eq!(pending.tasks, [1, 2]);
    }
}
