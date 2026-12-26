//! Kernel tasks definition.

use alloc::{
    boxed::Box,
    sync::{Arc, Weak},
    vec::Vec,
};
use core::{
    cell::UnsafeCell,
    sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering},
};

use exarch::context::TaskContext;
use exspin::SpinNoIrq;
#[cfg(feature = "foundation-test")]
use memory_addr::VirtAddr;
use semantic_types::semantic_type;

use super::{
    DomainId, DomainRef, SchedulerTaskData, SchedulingDomain, TaskError,
    queues::{JoinerQueue, JoinerQueueGuard},
    runtime,
    stack::KernelStack,
};
use crate::{mem::allocs::vmalloc::VMAllocError, mp::LogicalCpuId, timer::PERIODIC_INTERVAL};

mod state;
mod time_slice;

pub use state::{TaskExitStatus, TaskStatus, TimedWaitResult};
use state::{TaskState, TaskStateError, WaitKind, WaitState};
use time_slice::TimeSlice;

/// Kernel task identifier.
///
/// A task keeps its identifier for its entire lifetime. The scheduler never reuses identifiers
/// it allocates.
#[semantic_type(display, eq_repr, ord, hash)]
pub struct TaskId(u64);

/// A strong shared reference to a [`Task`].
pub type TaskRef = Arc<Task>;

/// A weak shared reference to a [`Task`].
pub type WeakTaskRef = Weak<Task>;

/// The body of a [`Task`].
type TaskBody = Box<dyn FnOnce() + Send>;

/// A kernel task.
pub struct Task {
    /// The identifier of the task.
    ///
    /// It is assigned at creation and never changes.
    id: TaskId,
    /// The internal task state.
    state: SpinNoIrq<TaskState>,
    /// Saved CPU execution context.
    context: UnsafeCell<TaskContext>,
    /// The owned guarded kernel stack.
    #[cfg_attr(not(feature = "foundation-test"), expect(dead_code))]
    stack: KernelStack,
    /// The task's completion state.
    ///
    /// Join handles can retain the completion state after the task itself is reclaimed.
    completion: Arc<Completion>,
    /// Whether a CPU may be using the task's stack.
    ///
    /// The scheduler sets this flag before switching to the stack and clears it only after
    /// switching away. Both tasks on the same CPU can have this flag set during a context switch.
    stack_in_use: AtomicBool,
    /// The task's wait state, encoded as [`WaitState`].
    wait_state: AtomicU8,
    /// Immutable scheduler placement constraint.
    ///
    /// TODO: support masks wider than 64 CPUs.
    affinity: u64,
    /// Timer generation shared by sleeps and timed waits.
    sleep_generation: AtomicU64,
    /// The CPU recorded for the current timer entry, or `usize::MAX` if no CPU is recorded.
    timer_cpu: AtomicUsize,
    /// The task's current remaining [`TimeSlice`], stored here for fast timer tick decrement.
    remaining_slice: TimeSlice,
    /// A weak reference to the current scheduling domain.
    ///
    /// Callers must not read this field while transfering the task to another domain.
    domain: UnsafeCell<Weak<SchedulingDomain>>,
    /// Last assigned domain identifier.
    domain_id: AtomicU64,
}

// SAFETY: The task body is Send. Shared mutable state is atomic or protected
// by SpinNoIrq, except the context and domain UnsafeCells. Context access is unique at scheduler
// switch boundaries. Domain access is unsafe and requires excluding a concurrent domain transfer.
/// Allows [`Task`]s to be moved between CPUs.
unsafe impl Send for Task {}

// SAFETY: The same invariants as Send permit shared references. The scheduler allows only one
// CPU to run the task at a time and reclaims its stack only after execution has left it.
// Unsafe domain accessors require their callers to exclude concurrent domain transfers.
/// Allows [`Task`]s to be shared between CPUs.
unsafe impl Sync for Task {}

/// Task creation.
impl Task {
    /// Creates a detached task with an initialized architecture context.
    ///
    /// The caller supplies the task identifier. The task is not assigned to a domain or scheduled.
    /// Joining a detached task can wait indefinitely because it is not scheduled. Use
    /// [`super::spawn`] or [`SchedulingDomain::spawn`] for a task ready to execute.
    pub fn new_detached(
        id: TaskId,
        body: impl FnOnce() + Send + 'static,
    ) -> Result<Arc<Self>, VMAllocError> {
        Self::new_detached_with_affinity(id, body, u64::MAX)
    }

    /// Creates a detached task with a fixed CPU affinity mask.
    ///
    /// The task remains private and Created until it is published.
    pub(super) fn new_detached_with_affinity(
        id: TaskId,
        body: impl FnOnce() + Send + 'static,
        affinity: u64,
    ) -> Result<Arc<Self>, VMAllocError> {
        let stack = KernelStack::allocate()?;
        let mut context = TaskContext::default();
        // SAFETY: The task owns the aligned, writable stack for its entire lifetime. The
        // trampoline obtains the task from the scheduler's current-task slot after switching.
        unsafe {
            exarch::context::init_task_context(&mut context, stack.top(), task_trampoline, 0)
        };
        Ok(Self::from_parts(
            id,
            SpinNoIrq::new(TaskState::new(Box::new(body))),
            context,
            stack,
            false,
            affinity,
        ))
    }

    /// Adopts the current execution continuation as a pinned root task.
    ///
    /// The supplied stack is already active and its context storage is populated by the first
    /// scheduler switch. No trampoline body or fresh context frame is installed.
    pub(super) fn adopt_current(id: TaskId, stack: KernelStack, cpu_id: LogicalCpuId) -> Arc<Self> {
        Self::from_parts(
            id,
            SpinNoIrq::new(TaskState::new_adopted(cpu_id)),
            TaskContext::default(),
            stack,
            true,
            1u64 << cpu_id.into_repr(),
        )
    }

    /// Builds a task from fields shared by fresh and adopted tasks.
    fn from_parts(
        id: TaskId,
        state: SpinNoIrq<TaskState>,
        context: TaskContext,
        stack: KernelStack,
        stack_in_use: bool,
        affinity: u64,
    ) -> Arc<Self> {
        Arc::new(Self {
            id,
            state,
            context: UnsafeCell::new(context),
            stack,
            completion: Arc::new(Completion::new()),
            stack_in_use: AtomicBool::new(stack_in_use),
            wait_state: AtomicU8::new(WaitState::Idle as u8),
            sleep_generation: AtomicU64::new(0),
            timer_cpu: AtomicUsize::new(usize::MAX),
            remaining_slice: TimeSlice::disabled(),
            affinity,
            domain: UnsafeCell::new(Weak::new()),
            domain_id: AtomicU64::new(0),
        })
    }
}

/// Task field accessors.
impl Task {
    /// Returns the task's usable stack start for foundation diagnostics.
    ///
    /// Ownership and current-stack reclamation remain private to the scheduler.
    #[cfg(feature = "foundation-test")]
    pub(crate) fn stack_start(&self) -> VirtAddr {
        self.stack.mapped_start()
    }

    /// Returns the task's stable identifier.
    ///
    /// The value never changes during the task lifetime.
    pub const fn id(&self) -> TaskId {
        self.id
    }

    /// Returns the task's current scheduling domain, if the task is attached to a domain and its
    /// domain remains alive.
    ///
    /// The returned reference is a snapshot. A later domain transfer can change the task's
    /// association.
    ///
    /// # Safety
    ///
    /// No call that changes this task's domain may run concurrently with this access.
    pub unsafe fn domain(&self) -> Option<DomainRef> {
        // SAFETY: The caller excludes the only writer, set_domain.
        unsafe { (&*self.domain.get()).upgrade() }
    }

    /// Returns the most recently assigned domain ID, or zero if none has been assigned.
    pub fn domain_id(&self) -> DomainId {
        DomainId::new(self.domain_id.load(Ordering::Acquire))
    }

    /// Associates the task with a domain and initializes its time slice.
    ///
    /// Called before first publication or while switching the running task to another domain.
    ///
    /// # Safety
    ///
    /// No call to domain or set_domain may access this task concurrently.
    pub(super) unsafe fn set_domain(&self, domain: &DomainRef) {
        // SAFETY: The caller excludes all readers and writers of the domain cell.
        unsafe { *self.domain.get() = Arc::downgrade(domain) };
        self.domain_id
            .store(domain.id().into_repr(), Ordering::Release);
        self.remaining_slice
            .store(domain.policy().ticks_per_slice(PERIODIC_INTERVAL));
    }

    /// Decrement the remaining slice by one timer tick and reports whether the time slice is
    /// exhausted.
    pub(super) fn decrement_slice(&self) -> bool {
        self.remaining_slice.decrement()
    }

    /// Resets the time slice after yielding or handling a preemption request.
    pub(super) fn reset_slice(&self) {
        // SAFETY: This runs on the task's owning stack, where a domain transfer cannot run
        // concurrently with the same task.
        let ticks = unsafe { self.domain() }
            .and_then(|domain| domain.policy().ticks_per_slice(PERIODIC_INTERVAL));
        self.remaining_slice.store(ticks);
    }

    /// Returns the immutable CPU mask. Bit i permits logical CPU i (0–63).
    ///
    /// The scheduler enforces placement. Zero makes no execution or placement guarantees.
    pub const fn affinity(&self) -> u64 {
        self.affinity
    }

    /// Returns the task status.
    ///
    /// The task may change state as soon as this observation is made.
    pub fn status(&self) -> TaskStatus {
        self.state.lock().status()
    }

    /// Returns the architecture context pointer used by switch assembly.
    ///
    /// The caller must uphold the architecture context's unique-access and running-state rules, see
    /// `exarch::context::switch`.
    pub(crate) const fn context_ptr(&self) -> *mut TaskContext {
        self.context.get()
    }

    /// Returns whether a CPU may be using this task's stack.
    ///
    /// This can be true before the task starts executing and after it exits.
    pub(crate) fn stack_in_use(&self) -> bool {
        self.stack_in_use.load(Ordering::Acquire)
    }

    /// Marks the stack as unused after the CPU has switched to a different stack.
    pub(super) fn mark_stack_unused(&self) {
        self.stack_in_use.store(false, Ordering::Release);
    }
}

/// Task state transitions and wait state updates.
impl Task {
    /// Transitions a created task to [`TaskState::InitialRunnable`] without publishing it.
    ///
    /// Returns an error if the task is no longer in [`TaskState::Created`].
    pub(super) fn mark_initial_runnable(&self) -> Result<(), TaskStateError> {
        let _guard = kernel_guard::NoPreempt::new();
        self.state.lock().mark_initial_runnable()
    }

    /// Assigns a runnable task to the specified CPU and marks its stack in use before switching.
    pub(super) fn start_run(&self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        self.state.lock().start_run(cpu_id)?;
        self.stack_in_use.store(true, Ordering::Release);
        Ok(())
    }

    /// Marks a task assigned to the specified CPU runnable again.
    ///
    /// The CPU may still be using this task's stack until it switches to the next task.
    pub(super) fn end_run(&self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        self.state.lock().end_run(cpu_id)
    }

    /// Returns whether the task state records the task as running on the specified CPU.
    pub(super) fn is_running_on(&self, cpu_id: LogicalCpuId) -> bool {
        self.state.lock().is_running_on(cpu_id)
    }

    /// Marks the calling task as waiting for an event or resource without a deadline.
    ///
    /// The wait state must be [`WaitState::Registered`]. The caller must hold the wait queue lock
    /// when calling this method and keep it held through registration if adding a new entry.
    pub(super) fn block(&self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        let _guard = kernel_guard::NoPreempt::new();
        self.state.lock().block(cpu_id)
    }

    /// Marks the calling task as waiting for a deadline.
    ///
    /// With local interrupts disabled, advance the timer generation and add the timer entry
    /// before calling this method. A sleep does not use a wait queue.
    pub(super) fn sleep(&self, cpu_id: LogicalCpuId) -> Result<(), TaskStateError> {
        let _guard = kernel_guard::NoPreempt::new();
        self.state.lock().sleep(cpu_id)?;
        self.timer_cpu.store(cpu_id.into_repr(), Ordering::Release);
        Ok(())
    }

    /// Marks the calling task as waiting for an event or resource with a deadline.
    ///
    /// Returns the timer generation. Before calling, set the wait state to
    /// [`WaitState::Registered`] and hold the wait queue lock until the timer entry is added and
    /// the task is registered. Keep local interrupts disabled until switching away.
    pub(super) fn timed_wait(&self, cpu_id: LogicalCpuId) -> Result<u64, TaskStateError> {
        let generation = self.next_sleep_generation();
        let _guard = kernel_guard::NoPreempt::new();
        self.state.lock().timed_block(cpu_id)?;
        self.timer_cpu.store(cpu_id.into_repr(), Ordering::Release);
        Ok(generation)
    }

    /// Advances the timer generation and returns the new value.
    ///
    /// A new timer generation invalidates timer entries left by earlier sleeps or timed waits.
    pub(super) fn next_sleep_generation(&self) -> u64 {
        self.sleep_generation
            .fetch_add(1, Ordering::AcqRel)
            .checked_add(1)
            .expect("task sleep generation space exhausted")
    }

    /// Returns the current timer generation.
    pub(super) fn sleep_generation(&self) -> u64 {
        self.sleep_generation.load(Ordering::Acquire)
    }

    /// Parks scheduler data after saving the task's context if the task is still waiting.
    ///
    /// Returns the data for publication if a wake has already made the task runnable.
    pub(super) fn park_sched_data(&self, data: SchedulerTaskData) -> Option<SchedulerTaskData> {
        self.state.lock().park_sched_data(data)
    }

    /// Returns the CPU recorded for the current timer entry, if any.
    pub(super) fn timer_cpu(&self) -> Option<LogicalCpuId> {
        let cpu = self.timer_cpu.load(Ordering::Acquire);
        (cpu != usize::MAX).then_some(LogicalCpuId::new(cpu))
    }

    /// Wakes a task in response to a notification.
    ///
    /// The caller must remove the wait queue entry first. Returns `None` unless the task is
    /// [`Blocked`](WaitKind::Blocked) or [`TimedBlocked`](WaitKind::TimedBlocked). For a timed
    /// wait, records [`TimedWaitResult::Notified`]. For either kind of wait, returns the result
    /// of [`Self::finish_wait`].
    pub(super) fn wake_from_wait(&self) -> Option<SchedulerTaskData> {
        let mut state = self.state.lock();
        match &*state {
            TaskState::Waiting {
                kind: WaitKind::Blocked,
                ..
            } => {
                // A wait without a deadline produces no timed wait result.
            }
            TaskState::Waiting {
                kind: WaitKind::TimedBlocked,
                ..
            } => {
                // Record the timed wait result before making the task runnable.
                self.wait_state
                    .store(WaitState::Notified as u8, Ordering::Release);
                self.timer_cpu.store(usize::MAX, Ordering::Release);
            }
            _ => return None,
        }
        self.finish_wait(&mut state)
    }

    /// Wakes a sleeping task after timer expiration.
    ///
    /// Returns `None` if the task is not sleeping or the timer generation does not match.
    /// Otherwise, returns scheduler data if the context handoff has already parked it.
    pub(super) fn wake_from_sleep(&self, generation: u64) -> Option<SchedulerTaskData> {
        let mut state = self.state.lock();
        if !matches!(
            &*state,
            TaskState::Waiting {
                kind: WaitKind::Sleeping,
                ..
            }
        ) || self.sleep_generation() != generation
        {
            return None;
        }
        self.timer_cpu.store(usize::MAX, Ordering::Release);
        state.wake()
    }

    /// Wakes a task in a timed wait after timer expiration.
    ///
    /// The caller must remove the wait queue entry first. Returns `None` if the task is not in a
    /// timed wait or the timer generation does not match. Otherwise, records that the wait timed
    /// out ([`TimedWaitResult::TimedOut`]) and returns the result of [`Self::finish_wait`].
    pub(super) fn wake_from_timed_wait_on_timedout(
        &self,
        generation: u64,
    ) -> Option<SchedulerTaskData> {
        let mut state = self.state.lock();
        if !matches!(
            &*state,
            TaskState::Waiting {
                kind: WaitKind::TimedBlocked,
                ..
            }
        ) || self.sleep_generation() != generation
        {
            return None;
        }
        self.wait_state
            .store(WaitState::TimedOut as u8, Ordering::Release);
        self.timer_cpu.store(usize::MAX, Ordering::Release);
        self.finish_wait(&mut state)
    }

    /// Wakes a task after its wait queue entry has been removed.
    ///
    /// Clears the wait state if it is [`WaitState::Registered`], preserving any pending timed
    /// wait result. If the context handoff has already parked the scheduler data, returns
    /// `Some(data)` and the wake path must publish the task. Otherwise, returns `None` and the
    /// context handoff publishes it via [`Self::park_sched_data`].
    fn finish_wait(&self, state: &mut TaskState) -> Option<SchedulerTaskData> {
        let data = state.wake();
        self.clear_wait_state();
        data
    }

    /// Sets the wait state to [`WaitState::Registered`] before the caller registers the task.
    ///
    /// Returns [`TaskError::AlreadyWaiting`] unless the wait state is [`WaitState::Idle`].
    pub(super) fn set_wait_state(&self) -> Result<(), TaskError> {
        self.wait_state
            .compare_exchange(
                WaitState::Idle as u8,
                WaitState::Registered as u8,
                Ordering::AcqRel,
                Ordering::Acquire,
            )
            .map(|_| ())
            .map_err(|_| TaskError::AlreadyWaiting)
    }

    /// Clears the wait state to [`WaitState::Idle`] only if it is [`WaitState::Registered`].
    ///
    /// Any pending timed wait result is preserved.
    pub(super) fn clear_wait_state(&self) {
        let _ = self.wait_state.compare_exchange(
            WaitState::Registered as u8,
            WaitState::Idle as u8,
            Ordering::AcqRel,
            Ordering::Acquire,
        );
    }

    /// Rolls back a timed wait if its timer entry could not be added.
    ///
    /// Returns `true` if the timer generation matches and the task was restored to running on the
    /// specified CPU before the context handoff.
    pub(super) fn cancel_timed_wait(&self, generation: u64, cpu_id: LogicalCpuId) -> bool {
        if self.sleep_generation.load(Ordering::Acquire) != generation {
            return false;
        }
        let _guard = exspin::NoPreemptIrqSave::new();
        let mut state = self.state.lock();
        if !matches!(
            &*state,
            TaskState::Waiting {
                kind: WaitKind::TimedBlocked,
                parked: None,
            }
        ) {
            return false;
        }
        *state = TaskState::Running { cpu_id };
        self.timer_cpu.store(usize::MAX, Ordering::Release);
        self.wait_state
            .store(WaitState::Idle as u8, Ordering::Release);
        true
    }

    /// Takes the pending timed wait result, if any, leaving [`WaitState::Registered`] unchanged.
    pub(super) fn take_wait_result(&self) -> Option<TimedWaitResult> {
        loop {
            let state = self.wait_state.load(Ordering::Acquire);
            let result = match state {
                value if value == WaitState::Notified as u8 => TimedWaitResult::Notified,
                value if value == WaitState::TimedOut as u8 => TimedWaitResult::TimedOut,
                _ => return None,
            };
            if self
                .wait_state
                .compare_exchange(
                    state,
                    WaitState::Idle as u8,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                )
                .is_ok()
            {
                return Some(result);
            }
        }
    }
}

/// Task joining and completion.
impl Task {
    /// Waits for this task to publish completion.
    ///
    /// Can be called more than once. See [`JoinHandle::join`] for the wait requirements.
    pub fn join(&self) -> Result<(), TaskError> {
        let mut handle = JoinHandle {
            task_id: self.id,
            completion: Arc::clone(&self.completion),
            joined: false,
        };
        handle.join()
    }

    /// Creates a join handle for this task's completion state.
    ///
    /// The returned handle can only be used once. Use `join` directly or create a separate handle
    /// every time if you really need to join a task multiple times.
    pub(crate) fn join_handle(self: &Arc<Self>) -> JoinHandle {
        JoinHandle {
            task_id: self.id,
            completion: Arc::clone(&self.completion),
            joined: false,
        }
    }

    /// Transitions the task to `Exited` on the specified CPU, then publishes completion.
    ///
    /// Returns the join waiters after releasing their wait queue lock. The caller must wake them.
    pub(super) fn complete(&self, cpu_id: LogicalCpuId) -> Vec<TaskRef> {
        self.state
            .lock()
            .exit(cpu_id)
            .expect("task completed on a CPU it is not currently running on");
        self.completion.publish_completed();
        self.completion.take_waiters()
    }
}

/// Checks stack safety when the final task reference is dropped.
impl Drop for Task {
    /// Ensures the task's stack is no longer active before its resources are dropped.
    fn drop(&mut self) {
        assert!(
            !self.stack_in_use(),
            "attempted to reclaim a task stack that may still be in use"
        );
    }
}

/// Runs the task body, publishes completion, and switches away permanently.
///
/// # Safety
///
/// The architecture must enter once on the task's stack after the scheduler installs it as
/// the current task on this CPU.
unsafe extern "C" fn task_trampoline(_: usize) -> ! {
    let task = runtime::finish_initial_switch();
    let body = task
        .state
        .lock()
        .take_body()
        .expect("task body already consumed");
    drop(task);
    body();
    runtime::exit_current(super::ScheduleRequest::Exit)
}

/// Completion state shared by a task and its join handles.
pub(super) struct Completion {
    /// Whether the task has published completion.
    completed: AtomicBool,
    /// The internal wait queue used by joiners.
    waiters: JoinerQueue,
}

/// Publishes task completion and manages its join waiters.
impl Completion {
    /// Creates unpublished completion state.
    ///
    /// Neither completion nor waiter notification is visible initially.
    const fn new() -> Self {
        Self {
            completed: AtomicBool::new(false),
            waiters: JoinerQueue::new(),
        }
    }

    /// Publishes task completion.
    ///
    /// Release ordering makes all closure effects visible before completion is observed.
    fn publish_completed(&self) {
        self.completed.store(true, Ordering::Release);
    }

    /// Returns whether the task completion has been published.
    ///
    /// The acquire load observes closure effects before a joiner returns.
    pub(super) fn is_completed(&self) -> bool {
        self.completed.load(Ordering::Acquire)
    }

    /// Returns the published exit outcome, if the task has completed.
    pub(super) fn status(&self) -> Option<TaskExitStatus> {
        if self.is_completed() {
            Some(TaskExitStatus::Completed)
        } else {
            None
        }
    }

    /// Locks the join wait queue.
    ///
    /// The caller must release this guard before any scheduler context switch.
    pub(super) fn lock_waiters(&self) -> JoinerQueueGuard<'_> {
        self.waiters.lock()
    }

    /// Removes all joiners' wait queue entries and returns the tasks to wake.
    ///
    /// The wait queue lock is released before returning. The caller must wake the joiners.
    pub(super) fn take_waiters(&self) -> Vec<TaskRef> {
        self.waiters.take_all()
    }
}

/// A handle for observing a task's completion and joining it once.
pub struct JoinHandle {
    /// Stable identity used to reject self-join.
    task_id: TaskId,
    /// Completion state shared with the task and all observers.
    completion: Arc<Completion>,
    /// Whether this handle has consumed its join operation.
    joined: bool,
}

/// Provides completion queries and one-shot waiting for a task.
impl JoinHandle {
    /// Waits for the target task to publish completion.
    ///
    /// A successful join observes the effects of the task body and consumes this handle's join
    /// operation. Completion queries remain available. Joining the calling task itself fails.
    /// If the target has not yet published completion, the caller must be an ordinary task with
    /// interrupts enabled and no preemption guard held.
    pub fn join(&mut self) -> Result<(), TaskError> {
        if self.joined {
            return Err(TaskError::AlreadyJoined);
        }
        if runtime::current_task_id() == Some(self.task_id) {
            return Err(TaskError::WouldDeadlock);
        }
        while !self.completion.is_completed() {
            if runtime::current_task_ref().is_none() {
                return Err(TaskError::NotTaskContext);
            }
            if !runtime::can_schedule_now() {
                return Err(TaskError::InCriticalSection);
            }
            runtime::block_current_on(&self.completion)?;
        }
        self.joined = true;
        Ok(())
    }

    /// Returns whether the target task has published completion.
    ///
    /// This query never blocks or changes scheduler state.
    pub fn is_finished(&self) -> bool {
        self.completion.is_completed()
    }

    /// Returns the completed task outcome without consuming the join handle.
    pub fn status(&self) -> Option<TaskExitStatus> {
        self.completion.status()
    }
}

#[cfg(test)]
mod tests {
    //! Wake publication before or after the task's context has been saved.

    use alloc::{boxed::Box, sync::Arc};
    use core::sync::atomic::{AtomicUsize, Ordering};

    use crate::mp::LogicalCpuId;

    use super::{SchedulerTaskData, TaskState, TaskStatus, WaitKind};

    /// Carries a new task's body through publication and consumes it exactly once on first run.
    #[test]
    fn initial_body_moves_with_state_until_taken() {
        let calls = Arc::new(AtomicUsize::new(0));
        let body_calls = Arc::clone(&calls);
        let mut state = TaskState::new(Box::new(move || {
            body_calls.fetch_add(1, Ordering::Relaxed);
        }));
        let cpu_id = LogicalCpuId::new(0);

        assert_eq!(state.status(), TaskStatus::Created);
        state.mark_initial_runnable().unwrap();
        assert_eq!(state.status(), TaskStatus::Runnable);
        assert!(matches!(&state, TaskState::InitialRunnable { .. }));
        state.start_run(cpu_id).unwrap();
        assert_eq!(state.status(), TaskStatus::Running);
        assert!(matches!(&state, TaskState::InitialRunning { .. }));
        assert!(state.is_running_on(cpu_id));
        assert!(!state.is_running_on(LogicalCpuId::new(1)));

        state.end_run(cpu_id).unwrap();
        assert_eq!(state.status(), TaskStatus::Runnable);
        assert!(matches!(&state, TaskState::InitialRunnable { .. }));
        state.start_run(cpu_id).unwrap();

        state.take_body().unwrap()();
        assert!(matches!(&state, TaskState::Running { .. }));
        assert!(state.take_body().is_none());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    /// Both orderings deliver the scheduler data to exactly one publisher.
    #[test]
    fn wake_and_handoff_have_one_publisher() {
        for kind in [
            WaitKind::Blocked,
            WaitKind::Sleeping,
            WaitKind::TimedBlocked,
        ] {
            for wake_first in [true, false] {
                let mut state = TaskState::Waiting { kind, parked: None };
                let data: SchedulerTaskData = Some(Box::new(42u32));
                let published = if wake_first {
                    assert!(state.wake().is_none());
                    state.park_sched_data(data)
                } else {
                    assert!(state.park_sched_data(data).is_none());
                    state.wake()
                };
                assert_eq!(*published.unwrap().unwrap().downcast::<u32>().unwrap(), 42);
                assert!(matches!(&state, TaskState::Runnable));
                assert_eq!(state.status(), TaskStatus::Runnable);
            }
        }
    }

    /// Records a completed handoff even when the scheduler has no per-task data.
    #[test]
    fn records_handoff_without_scheduler_data() {
        let mut state = TaskState::Waiting {
            kind: WaitKind::Blocked,
            parked: None,
        };

        assert!(state.park_sched_data(None).is_none());
        assert!(matches!(
            &state,
            TaskState::Waiting {
                parked: Some(None),
                ..
            }
        ));
        assert!(matches!(state.wake(), Some(None)));
        assert_eq!(state.status(), TaskStatus::Runnable);
    }
}
