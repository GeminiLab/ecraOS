//! One reserved task per CPU, including while its owner is blocked.

use alloc::boxed::Box;

use exspin::SpinNoIrq;

use crate::{
    mp::LogicalCpuId,
    task::{
        EnqueueReason, SchedTask, ScheduleDecision, ScheduleError, ScheduleRequest, Scheduler,
        SchedulerError, SchedulerTaskData, Task, TaskId, request_reschedule_on,
    },
};

/// The reservation and any published wake share a lock so admission cannot steal a blocked CPU.
enum Slot {
    /// No CPU in this domain at this index.
    Detached,
    /// The previous owner exited and a pinned replacement may be admitted.
    Vacant,
    /// One task owns this CPU until exit or departure.
    Bound {
        /// The sole task permitted to publish to this slot.
        owner: TaskId,
        /// Present between publication and selection, absent while running or blocked.
        ready: Option<SchedTask>,
    },
}

/// A scheduler that gives the task joining with a CPU exclusive use of that CPU.
///
/// Yield and preemption keep the owner running. Blocking runs idle until the owner wakes.
/// If the owner exits, another CPU can use [crate::task::SchedulingDomain::spawn_with_affinity]
/// with exactly that CPU's bit set to install a replacement. Other spawns are rejected.
/// An owner that wants to release its CPU to another domain must transfer before exiting.
pub struct ExclusiveScheduler {
    /// Independent slots for the logical CPUs representable by task affinity.
    slots: [SpinNoIrq<Slot>; u64::BITS as usize],
}

/// Construction and CPU-local reservation lookup.
impl ExclusiveScheduler {
    /// Creates a scheduler with all CPU slots detached.
    pub const fn new() -> Self {
        Self {
            slots: [const { SpinNoIrq::new(Slot::Detached) }; u64::BITS as usize],
        }
    }

    /// Returns the slot for a CPU validated by runtime initialization or the affinity mask.
    fn slot(&self, cpu: LogicalCpuId) -> &SpinNoIrq<Slot> {
        &self.slots[cpu.into_repr()]
    }
}

/// Default construction without any attached CPUs.
impl Default for ExclusiveScheduler {
    /// Creates an empty exclusive scheduler.
    fn default() -> Self {
        Self::new()
    }
}

/// Reserves ownership on admission, independently of runnable state.
impl Scheduler for ExclusiveScheduler {
    /// Claims a vacant CPU before publication. No other spawn can claim it concurrently.
    fn create_task_data(&self, task: &Task) -> Result<SchedulerTaskData, SchedulerError> {
        let mask = task.affinity();
        if !mask.is_power_of_two() {
            return Err(SchedulerError::Rejected);
        }
        let cpu = LogicalCpuId::new(mask.trailing_zeros() as usize);
        let binding = Box::new(cpu);
        let mut slot = self.slot(cpu).lock();
        match *slot {
            Slot::Detached => return Err(SchedulerError::Rejected),
            Slot::Bound { .. } => return Err(SchedulerError::Busy),
            Slot::Vacant => {
                *slot = Slot::Bound {
                    owner: task.id(),
                    ready: None,
                }
            }
        }
        Ok(Some(binding))
    }

    /// Publishes a new or woken owner only on its reserved CPU.
    fn enqueue(&self, task: SchedTask, _reason: EnqueueReason) {
        let cpu = *task
            .downcast_ref::<LogicalCpuId>()
            .expect("missing exclusive CPU binding");
        {
            let mut slot = self.slot(cpu).lock();
            let Slot::Bound { owner, ready } = &mut *slot else {
                panic!("missing exclusive owner")
            };
            assert_eq!(*owner, task.task_id());
            assert!(ready.is_none(), "duplicate exclusive publication");
            *ready = Some(task);
        }
        if let Err(error) = request_reschedule_on(cpu) {
            log::warn!("exclusive CPU notification failed: {error:?}");
        }
    }

    /// Keeps the reservation on block. Only idle can claim a newly published owner.
    fn schedule(
        &self,
        cpu: LogicalCpuId,
        current: Option<(&Task, &mut SchedulerTaskData)>,
        request: ScheduleRequest,
    ) -> Result<ScheduleDecision, ScheduleError> {
        let Some((task, _)) = current else {
            let mut slot = self.slot(cpu).lock();
            return Ok(match &mut *slot {
                Slot::Bound { ready, .. } => ready
                    .take()
                    .map_or(ScheduleDecision::Idle, ScheduleDecision::Switch),
                Slot::Vacant => ScheduleDecision::Idle,
                Slot::Detached => panic!("scheduling a detached CPU"),
            });
        };
        match request {
            ScheduleRequest::Yield | ScheduleRequest::Preempt => Ok(ScheduleDecision::Continue),
            ScheduleRequest::YieldTo(id) if id == task.id() => Ok(ScheduleDecision::Continue),
            ScheduleRequest::YieldTo(_) | ScheduleRequest::ExitTo(_) => {
                Err(ScheduleError::TargetUnavailable)
            }
            ScheduleRequest::Block => Ok(ScheduleDecision::Idle),
            ScheduleRequest::Exit => {
                *self.slot(cpu).lock() = Slot::Vacant;
                Ok(ScheduleDecision::Idle)
            }
        }
    }

    /// Prepares the binding without exposing a slot. Cancellation only drops the new data.
    fn prepare_cpu_join(
        &self,
        cpu: LogicalCpuId,
        task: &Task,
    ) -> Result<SchedulerTaskData, SchedulerError> {
        if task.affinity() & (1u64 << cpu.into_repr()) == 0 {
            return Err(SchedulerError::Rejected);
        }
        Ok(Some(Box::new(cpu)))
    }

    /// Detaches the running owner's slot. It could not accept other tasks during preparation.
    fn commit_cpu_leave(&self, cpu: LogicalCpuId, _task: &Task, _data: &mut SchedulerTaskData) {
        *self.slot(cpu).lock() = Slot::Detached;
    }

    /// Reserves the slot for the joining task. No other task can enqueue before activation.
    fn commit_cpu_join(&self, cpu: LogicalCpuId, task: &Task, _data: &mut SchedulerTaskData) {
        *self.slot(cpu).lock() = Slot::Bound {
            owner: task.id(),
            ready: None,
        };
    }
}
