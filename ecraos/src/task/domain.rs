//! Registered domains and runtime accounting. Lock the registry before domain state, and
//! pairs by increasing ID. No scheduler hook runs under these locks.

use alloc::{boxed::Box, sync::Arc, vec::Vec};
use core::{
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

pub use cpumask::CpuMask;
use exspin::SpinNoIrq;
use nonmax::NonMaxU32;
use semantic_types::semantic_type;

use crate::mp::LogicalCpuId;

use super::{FifoScheduler, JoinHandle, Scheduler, SchedulerError, TaskRef, runtime};

/// Capacity of the membership mask, matching the 64-bit task-affinity representation.
pub const MAX_CPU_NUM: usize = u64::BITS as usize;

/// Kernel scheduling domain identifier.
#[semantic_type(display, eq_repr, ord, hash)]
pub struct DomainId(u64);

/// The scheduling policy for a [`SchedulingDomain`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DomainPolicy {
    /// Enables cooperative scheduling only.
    Cooperative,
    /// Enables preemptive scheduling also, with a specified time slice length.
    Preemptive {
        /// The wall-clock time slice length.
        time_slice: Duration,
    },
}

/// Scheduling policy queries and timer conversion.
impl DomainPolicy {
    /// Returns the policy's optional time slice.
    pub const fn time_slice(self) -> Option<Duration> {
        match self {
            Self::Cooperative => None,
            Self::Preemptive { time_slice } => Some(time_slice),
        }
    }

    /// Converts the length of preemptive time slice to timer ticks by upward rounding.
    ///
    /// A cooperative policy returns `None`. Both durations saturate at `u64::MAX` nanoseconds
    /// before conversion. A preemptive slice lasts at least one tick. Values that do not fit in
    /// the task time-slice representation also return `None`.
    ///
    /// # Panics
    ///
    /// Panics if `tick` is zero for a preemptive policy.
    pub const fn ticks_per_slice(self, tick: Duration) -> Option<NonMaxU32> {
        let time_slice = self.time_slice()?;
        assert!(!tick.is_zero(), "timer tick must be positive");
        let slice_nanos = u64::try_from(time_slice.as_nanos()).unwrap_or(u64::MAX);
        let tick_nanos = u64::try_from(tick.as_nanos()).unwrap_or(u64::MAX);
        let ticks = slice_nanos.div_ceil(tick_nanos).max(1);
        (ticks <= u64::from(u32::MAX - 1))
            .then(const || NonMaxU32::new(ticks as u32).expect("time slice must be nonzero"))
    }
}

/// The lifecycle state of one scheduling domain.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DomainLifecycle {
    /// The domain is active.
    Active,
    /// The domain is destroyed.
    Destroyed,
}

/// Errors returned by domain operations.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DomainError {
    /// The monotonic identifier space is exhausted.
    IdentifierExhausted,
    /// The policy contains a zero or unrepresentable time slice.
    InvalidPolicy,
    /// The target task or CPU ownership is invalid.
    InvalidTarget,
    /// The scheduler rejected admission or could not prepare a migration.
    Scheduler(SchedulerError),
    /// The domain has reached its terminal lifecycle.
    DomainDestroyed,
    /// Outstanding ownership or another migration prevents this operation.
    Busy,
}

/// A reference-counted pointer to a scheduling domain.
pub type DomainRef = Arc<SchedulingDomain>;

/// Strong domain registry that owns every registered scheduling domain.
static DOMAIN_REGISTRY: SpinNoIrq<Vec<DomainRef>> = SpinNoIrq::new(Vec::new());

/// Mutable internal states of a scheduling domain.
struct DomainState {
    /// The lifecycle state.
    lifecycle: DomainLifecycle,
    /// The member CPU mask.
    cpus: CpuMask<MAX_CPU_NUM>,
    /// Number of live (from created until exited) tasks.
    live_tasks: usize,
    /// A CPU is migrating from or to this domain.
    migrating: bool,
}

/// A collection of kernel tasks, and their shared CPUs and scheduler.
pub struct SchedulingDomain {
    /// Stable registry identity.
    id: DomainId,
    /// The scheduling policy.
    policy: DomainPolicy,
    /// The scheduler for this domain.
    pub(super) scheduler: Box<dyn Scheduler>,
    /// Mutable states of the domain.
    state: SpinNoIrq<DomainState>,
}

/// The next domain identifier. IDs are not reused.
static NEXT_DOMAIN_ID: AtomicU64 = AtomicU64::new(1);

/// Scheduling domain queries, task admission, and CPU membership changes.
impl SchedulingDomain {
    /// Returns the stable domain identifier.
    pub const fn id(&self) -> DomainId {
        self.id
    }

    /// Returns the immutable scheduling policy.
    pub const fn policy(&self) -> DomainPolicy {
        self.policy
    }

    /// Returns the current lifecycle state.
    pub fn lifecycle(&self) -> DomainLifecycle {
        self.state.lock().lifecycle
    }

    /// Returns a snapshot of the current member CPU mask.
    ///
    /// CPUs in migration process may appear in the mask, while they may not able to execute tasks.
    pub fn cpu_snapshot(&self) -> CpuMask<MAX_CPU_NUM> {
        self.state.lock().cpus
    }

    /// Returns the number of live tasks in this domain.
    pub fn live_tasks(&self) -> usize {
        self.state.lock().live_tasks
    }

    /// Creates a new task in this domain, with affinity set to all CPUs.
    ///
    /// See [`Self::spawn_with_affinity`] for more details.
    pub fn spawn(
        self: &DomainRef,
        body: impl FnOnce() + Send + 'static,
    ) -> Result<TaskRef, DomainError> {
        self.spawn_with_affinity(u64::MAX, body)
    }

    /// Creates a new task in this domain, with the specified affinity.
    ///
    /// The calling CPU must have initialized scheduling.
    ///
    /// It's still possible to create new tasks even if there are currently no CPUs in this domain.
    pub fn spawn_with_affinity(
        self: &DomainRef,
        affinity: u64,
        body: impl FnOnce() + Send + 'static,
    ) -> Result<TaskRef, DomainError> {
        let _guard = kernel_guard::NoPreempt::new();
        if self.state.lock().lifecycle == DomainLifecycle::Destroyed {
            return Err(DomainError::DomainDestroyed);
        }
        runtime::spawn_in_domain(self, affinity, body)
    }

    /// Creates a new task in this domain, and returns a join handle with it.
    ///
    /// See [`Self::spawn_with_affinity`] for more details.
    pub fn spawn_joinable(
        self: &DomainRef,
        body: impl FnOnce() + Send + 'static,
    ) -> Result<(TaskRef, JoinHandle), DomainError> {
        let task = self.spawn(body)?;
        let handle = task.join_handle();
        Ok((task, handle))
    }

    /// Increments the live task count.
    pub(super) fn increment_live_task(&self) {
        self.state.lock().live_tasks += 1;
    }

    /// Decrements the live task count.
    pub(super) fn decrement_live_task(&self) {
        let mut state = self.state.lock();
        state.live_tasks = state
            .live_tasks
            .checked_sub(1)
            .expect("domain task count underflow");
    }

    /// Acquires the [`DomainState`] locks of two scheduling domains in the ID ascending order.
    fn with_two_states_locked<T>(
        &self,
        target: &Self,
        f: impl FnOnce(&mut DomainState, &mut DomainState) -> T,
    ) -> T {
        assert_ne!(self.id, target.id);
        if self.id < target.id {
            let mut source = self.state.lock();
            f(&mut source, &mut target.state.lock())
        } else {
            let mut destination = target.state.lock();
            f(&mut self.state.lock(), &mut destination)
        }
    }

    /// Prepares for migrating the current task and CPU from this domain to another one.
    pub(super) fn reserve_transfer(
        &self,
        target: &Self,
        cpu: LogicalCpuId,
    ) -> Result<(), DomainError> {
        self.with_two_states_locked(target, |src, dst| {
            if dst.lifecycle == DomainLifecycle::Destroyed {
                return Err(DomainError::DomainDestroyed);
            }
            let cpu_index = cpu.into_repr();
            if src.migrating || dst.migrating {
                return Err(DomainError::Busy);
            }
            if cpu_index >= MAX_CPU_NUM || !src.cpus.get(cpu_index) || dst.cpus.get(cpu_index) {
                return Err(DomainError::InvalidTarget);
            }
            src.migrating = true;
            dst.migrating = true;
            Ok(())
        })
    }

    /// Migrates the current task and CPU from this domain to another one.
    ///
    /// This method does not clear the "CPU migrating" flags of both domains.
    pub(super) fn commit_transfer(&self, target: &Self, cpu: LogicalCpuId, replace: impl FnOnce()) {
        self.with_two_states_locked(target, |src, dst| {
            dst.live_tasks += 1;
            let cpu_index = cpu.into_repr();
            assert!(
                cpu_index < MAX_CPU_NUM,
                "reserved CPU outside affinity mask"
            );
            assert!(src.cpus.set(cpu_index, false));
            assert!(!dst.cpus.set(cpu_index, true));
            replace();
            src.live_tasks -= 1;
        });
    }

    /// Clears the "CPU migrating" flags of both domains after migrating the current task and CPU
    /// from this domain to another one successfully, or after a migration fails.
    pub(super) fn release_transfer(&self, target: &Self) {
        self.with_two_states_locked(target, |src, dst| {
            src.migrating = false;
            dst.migrating = false;
        });
    }
}

/// Creates a CPU-less domain with a shared FIFO scheduler.
pub fn create_domain(policy: DomainPolicy) -> Result<DomainRef, DomainError> {
    create_domain_with_scheduler(policy, FifoScheduler::new())
}

/// Creates a CPU-less domain with the specified scheduler.
pub fn create_domain_with_scheduler(
    policy: DomainPolicy,
    scheduler: impl Scheduler + 'static,
) -> Result<DomainRef, DomainError> {
    create_domain_inner(policy, Box::new(scheduler), CpuMask::new(), 0)
}

/// Create the default single-CPU FIFO cooperative domain for the current CPU.
pub(super) fn bootstrap(cpu: LogicalCpuId) -> DomainRef {
    let mut cpus = CpuMask::new();
    let cpu_index = cpu.into_repr();
    assert!(
        cpu_index < MAX_CPU_NUM,
        "bootstrap CPU outside affinity mask"
    );
    assert!(!cpus.set(cpu_index, true));
    create_domain_inner(
        DomainPolicy::Cooperative,
        Box::new(FifoScheduler::bootstrap(cpu)),
        cpus,
        1,
    )
    .expect("cannot register bootstrap domain")
}

/// Creates a scheduling domain from parts and registers it to the global registry.
fn create_domain_inner(
    policy: DomainPolicy,
    scheduler: Box<dyn Scheduler>,
    cpus: CpuMask<MAX_CPU_NUM>,
    live_tasks: usize,
) -> Result<DomainRef, DomainError> {
    if policy.time_slice().is_some_and(|slice| slice.is_zero())
        || (policy.time_slice().is_some()
            && policy
                .ticks_per_slice(crate::timer::PERIODIC_INTERVAL)
                .is_none())
    {
        return Err(DomainError::InvalidPolicy);
    }
    let id = NEXT_DOMAIN_ID
        .fetch_update(Ordering::AcqRel, Ordering::Acquire, |id| id.checked_add(1))
        .map_err(|_| DomainError::IdentifierExhausted)?;
    let id = DomainId::new(id);
    let domain = Arc::new(SchedulingDomain {
        id,
        policy,
        scheduler,
        state: SpinNoIrq::new(DomainState {
            lifecycle: DomainLifecycle::Active,
            cpus,
            live_tasks,
            migrating: false,
        }),
    });
    DOMAIN_REGISTRY.lock().push(Arc::clone(&domain));
    Ok(domain)
}

/// Looks up a domain and returns a strong reference.
pub fn lookup_domain(id: DomainId) -> Option<DomainRef> {
    DOMAIN_REGISTRY
        .lock()
        .iter()
        .find(|domain| domain.id() == id)
        .cloned()
}

/// Destroys a domain.
///
/// A domain can be destroyed only if:
/// - It has no strong references other than the one hold by the global registry.
/// - It has no live tasks.
/// - It has no CPUs.
/// - No CPU is migrating from or to it.
pub fn destroy_domain(id: DomainId) -> Result<(), DomainError> {
    let mut registry = DOMAIN_REGISTRY.lock();
    let index = registry
        .iter()
        .position(|domain| domain.id() == id)
        .ok_or(DomainError::DomainDestroyed)?;
    {
        let domain = &registry[index];
        let mut state = domain.state.lock();
        if !state.cpus.is_empty()
            || state.live_tasks != 0
            || state.migrating
            || Arc::strong_count(domain) != 1
        {
            return Err(DomainError::Busy);
        }
        state.lifecycle = DomainLifecycle::Destroyed;
    }
    let removed = registry.swap_remove(index);
    // A custom scheduler destructor may itself use the registry.
    drop(registry);
    drop(removed);
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Domain membership bounds, lifecycle, and preemption policy checks.

    use alloc::sync::Arc;

    use crate::mp::LogicalCpuId;
    use nonmax::NonMaxU32;

    use super::{
        CpuMask, DomainError, DomainLifecycle, DomainPolicy, MAX_CPU_NUM, create_domain,
        destroy_domain,
    };

    /// Stores the final task-affinity CPU bit in the domain mask.
    #[test]
    fn cpu_mask_covers_the_task_affinity_width() {
        assert_eq!(MAX_CPU_NUM, u64::BITS as usize);
        let mut cpus = CpuMask::<MAX_CPU_NUM>::new();
        assert!(!cpus.set(MAX_CPU_NUM - 1, true));
        assert!(cpus.get(MAX_CPU_NUM - 1));
        assert_eq!(cpus.len(), 1);
    }

    /// Conflicting moves cannot reserve either endpoint until the first move finishes.
    #[test]
    fn migration_reserves_both_domains() {
        let cpu = LogicalCpuId::new(0);
        let mut cpus = CpuMask::new();
        assert!(!cpus.set(cpu.into_repr(), true));
        let source = Arc::new(super::SchedulingDomain {
            id: super::DomainId::new(1),
            policy: DomainPolicy::Cooperative,
            scheduler: alloc::boxed::Box::new(super::FifoScheduler::bootstrap(cpu)),
            state: exspin::SpinNoIrq::new(super::DomainState {
                lifecycle: DomainLifecycle::Active,
                cpus,
                live_tasks: 1,
                migrating: false,
            }),
        });
        let target = Arc::new(super::SchedulingDomain {
            id: super::DomainId::new(2),
            policy: DomainPolicy::Cooperative,
            scheduler: alloc::boxed::Box::new(super::FifoScheduler::new()),
            state: exspin::SpinNoIrq::new(super::DomainState {
                lifecycle: DomainLifecycle::Active,
                cpus: CpuMask::new(),
                live_tasks: 0,
                migrating: false,
            }),
        });
        assert_eq!(
            source.reserve_transfer(&target, LogicalCpuId::new(MAX_CPU_NUM)),
            Err(DomainError::InvalidTarget)
        );
        source.reserve_transfer(&target, cpu).unwrap();
        assert_eq!(
            target.reserve_transfer(&source, cpu),
            Err(DomainError::Busy)
        );
        source.release_transfer(&target);
        source.reserve_transfer(&target, cpu).unwrap();
        source.release_transfer(&target);
    }

    /// Requires the registry to be the sole strong owner before removal.
    #[test]
    fn destroy_waits_for_external_domain_references() {
        let domain = create_domain(DomainPolicy::Cooperative).unwrap();
        let id = domain.id();
        let extra = Arc::clone(&domain);
        drop(domain);

        assert_eq!(destroy_domain(id), Err(DomainError::Busy));
        assert_eq!(extra.lifecycle(), DomainLifecycle::Active);
        drop(extra);
        assert_eq!(destroy_domain(id), Ok(()));
    }

    /// Rounds a slice that spans one full tick and a fraction up to two ticks.
    #[test]
    fn preemptive_slice_rounds_up_to_next_tick() {
        let policy = DomainPolicy::Preemptive {
            time_slice: core::time::Duration::from_nanos(11),
        };
        assert_eq!(
            policy.ticks_per_slice(core::time::Duration::from_nanos(10)),
            Some(NonMaxU32::new(2).unwrap())
        );
    }

    /// Rejects a slice whose tick count cannot be represented by `NonMaxU32`.
    #[test]
    fn rejects_unrepresentable_preemptive_slice() {
        let result = create_domain(DomainPolicy::Preemptive {
            time_slice: core::time::Duration::from_secs(u64::MAX),
        });
        assert!(matches!(result, Err(DomainError::InvalidPolicy)));
    }
}
