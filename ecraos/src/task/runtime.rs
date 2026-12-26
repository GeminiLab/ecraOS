//! Task execution, including admission, blocking, preemption, and context handoff.
//!
//! The domain's scheduler selects a task. The runtime owns the running context, and only the
//! incoming stack can return the outgoing task to its scheduler.
//! Interrupts stay disabled from selection through handoff. No lock crosses the switch.

use alloc::sync::Arc;
use core::{
    hint,
    sync::atomic::{AtomicU64, Ordering},
};

use exarch::time::{Duration, TimeValue};
use expercpu::def_percpu;
use exspin::SpinNoIrq;
use memory_addr::VirtAddrRange;

#[cfg(feature = "foundation-test")]
use crate::task::sync::run_wait_registration_hook;
use crate::{
    mp::LogicalCpuId,
    task::{
        DomainError, DomainId, DomainPolicy, DomainRef, JoinHandle, Task, TaskError, TaskId,
        TaskRef, domain,
        queues::TimerQueue,
        scheduler::{
            EnqueueReason, SchedTask, ScheduleDecision, ScheduleError, ScheduleRequest,
            SchedulerTaskData,
        },
        stack::{self, KernelStack},
        sync::WaitQueue,
        task_def::Completion,
        trace::{TraceEventKind, TraceRing},
    },
};

mod preempt;

pub use preempt::{
    RescheduleGuard, can_schedule_now, depth as preempt_disable_depth, disable_preempt,
    enable_preempt, request_reschedule, request_reschedule_on, timer_tick,
};

/// The next dynamically assigned scheduler task identifier.
///
/// Stable identifiers are unique across normal and idle tasks.
static NEXT_TASK_ID: AtomicU64 = AtomicU64::new(1);

/// Task and wake action owned by a pending timer.
struct TimerTarget {
    /// Task to wake when the timer expires.
    task: TaskRef,
    /// Task generation captured at registration to distinguish this wait from later waits.
    generation: u64,
    /// Wait queue containing the entry to remove on timeout, or none for a sleep.
    queue: Option<Arc<WaitQueue>>,
}

/// Per-CPU deadlines and the task references they retain.
///
/// The timer handler releases this lock before touching a wait queue or publishing runnable work.
#[def_percpu]
static TIMERS: SpinNoIrq<TimerQueue<TimerTarget>> = SpinNoIrq::new(TimerQueue::new());

/// The running task or, during handoff, the already selected incoming task.
#[def_percpu]
static CURRENT: Option<SchedTask> = None;

/// The saved owner and disposition consumed on the incoming stack.
#[def_percpu]
static OUTGOING: Option<(SchedTask, ScheduleRequest)> = None;

/// Strong domain owner, replaced only on the transferring CPU.
#[def_percpu]
static CURRENT_DOMAIN: Option<DomainRef> = None;

/// Permanent fallback context outside the domain's task count and scheduler.
#[def_percpu]
static IDLE: Option<TaskRef> = None;

/// Whether this CPU has valid root, idle, and ownership state.
///
/// Publication occurs only after all other per-CPU scheduler fields are initialized.
#[def_percpu]
static SCHEDULER_ACTIVE: bool = false;

/// Per-CPU bounded scheduler trace storage.
///
/// Scheduler writers use this ring without allocation or locking because each CPU records only
/// its own events. Readers must obtain a local snapshot at a controlled diagnostic point.
#[def_percpu]
static TRACE: TraceRing<64> = TraceRing::new();

/// Records one local scheduler event without allocation or blocking.
fn record_trace(kind: TraceEventKind, task: &Task) {
    // SAFETY: Scheduling paths record only to the current CPU's private ring. No lock is needed,
    // and this must remain allocation-free for interrupt and handoff paths.
    unsafe {
        TRACE
            .current_ref_mut_raw()
            .push(kind, task.id(), task.domain_id());
    }
}

/// Returns the current CPU's timer queue, including from the BSP's early per-CPU slot.
///
/// The caller must pin execution to this CPU or disable local interrupts.
fn local_timers() -> &'static SpinNoIrq<TimerQueue<TimerTarget>> {
    // SAFETY: The caller stays on this CPU and the queue lock serializes all accesses.
    unsafe { TIMERS.current_ref_raw() }
}

/// Allocates a stable scheduler task identifier.
///
/// Exhaustion is treated as a fatal kernel invariant because identifiers must never repeat.
fn allocate_task_id() -> TaskId {
    TaskId::new(
        NEXT_TASK_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
            .expect("kernel task identifier space exhausted"),
    )
}

/// Returns whether the scheduler is initialized on this CPU.
pub fn initialized() -> bool {
    SCHEDULER_ACTIVE.read_current()
}

/// Asserts that the scheduler is initialized on this CPU.
fn assert_scheduler_initialized() {
    assert!(initialized(), "scheduler is not initialized");
}

/// Clones the current task without exposing scheduler-private data.
fn current_task() -> TaskRef {
    CURRENT.with_current(|slot| Arc::clone(&slot.as_ref().unwrap().task))
}

/// Returns the current CPU's domain, or None before scheduler initialization.
pub fn current_domain() -> Option<DomainRef> {
    let _guard = exspin::NoPreemptIrqSave::new();
    // SAFETY: Local interrupts exclude slot replacement. Remote observers only read the slot.
    unsafe { CURRENT_DOMAIN.current_ref_raw().clone() }
}

/// Reads an externally stabilized domain slot for diagnostics.
///
/// # Safety
///
/// The CPU area must be valid and no initialization or migration may modify this slot during
/// the read. The result can become stale immediately and must not control placement or lifetime.
pub unsafe fn domain_id_on(cpu: LogicalCpuId) -> Option<DomainId> {
    let _guard = kernel_guard::NoPreempt::new();
    // SAFETY: The caller guarantees a live area and excludes concurrent slot replacement.
    let slot = unsafe {
        if cpu == crate::mp::current_cpu_id() {
            CURRENT_DOMAIN.current_ref_raw()
        } else {
            CURRENT_DOMAIN.remote_ref_raw(cpu.into_repr())
        }
    };
    slot.as_ref().map(|domain| domain.id())
}

/// Returns the task ID including idle, once this CPU is initialized.
pub fn current_task_id() -> Option<TaskId> {
    let _guard = exspin::NoPreemptIrqSave::new();
    CURRENT.with_current(|slot| slot.as_ref().map(SchedTask::task_id))
}

/// Returns the ordinary task reference without granting scheduling ownership.
pub fn current_task_ref() -> Option<TaskRef> {
    let _guard = exspin::NoPreemptIrqSave::new();
    CURRENT.with_current(|slot| {
        slot.as_ref()
            .filter(|task| !is_idle(task.task()))
            .map(|task| Arc::clone(&task.task))
    })
}

/// Moves the running task and its CPU into the destination scheduling domain.
///
/// Other tasks stay in the source domain, including when its last CPU leaves. Call from an
/// ordinary task with interrupts enabled and no preemption guard held. Otherwise the move is
/// rejected. See [`switch_current_to_with`] for a pre-activation callback.
pub fn switch_current_to(target: &DomainRef) -> Result<(), DomainError> {
    switch_current_to_with(target, || {})
}

/// Checks the identity of this CPU's permanent idle task.
fn is_idle(task: &Task) -> bool {
    IDLE.with_current(|idle| idle.as_ref().is_some_and(|idle| idle.id() == task.id()))
}

/// Lends the current payload without holding a per-CPU borrow across scheduler callbacks.
///
/// The caller excludes local scheduling. Callbacks may still inspect current_task().
fn with_data<T>(f: impl FnOnce(&mut SchedulerTaskData) -> T) -> T {
    let mut data = CURRENT.with_current(|slot| slot.as_mut().unwrap().data.take());
    let result = f(&mut data);
    CURRENT.with_current(|slot| slot.as_mut().unwrap().data = data);
    result
}

/// Publishes only after saving the previous context, outside all task and domain locks.
fn publish(task: SchedTask, reason: EnqueueReason) {
    let _guard = exspin::NoPreemptIrqSave::new();
    // SAFETY: Only a running task can migrate, and we hold its unique runnable token.
    let domain = unsafe { task.task().domain() }.expect("live task lost its domain");
    record_trace(TraceEventKind::Enqueue, task.task());
    domain.scheduler.enqueue(task, reason);
}

/// Rebuilds the unique runnable owner if this path won the wake/handoff race.
fn publish_wake(task: TaskRef, token: Option<SchedulerTaskData>) {
    if let Some(data) = token {
        publish(SchedTask::new(task, data), EnqueueReason::Waked);
    }
}

/// Completes the handoff on the incoming stack before interrupts or ordinary code resume.
fn finish_switch() {
    let _guard = kernel_guard::NoPreempt::new();
    let (outgoing, request) = OUTGOING
        .with_current(Option::take)
        .expect("missing outgoing task");
    outgoing.task().mark_stack_unused();
    if is_idle(outgoing.task()) {
        return;
    }
    match request {
        ScheduleRequest::Exit | ScheduleRequest::ExitTo(_) => {
            let (task, data) = outgoing.into_parts();
            // SAFETY: An exited task can never initiate another migration.
            let domain = unsafe { task.domain() }.expect("exiting task lost its domain");
            drop(data);
            domain.decrement_live_task();
        }
        ScheduleRequest::Block => {
            let (task, data) = outgoing.into_parts();
            let token = task.park_sched_data(data);
            publish_wake(task, token);
        }
        _ => publish(outgoing, EnqueueReason::Rescheduled),
    }
}

/// Asks the current domain for a decision with no runtime locks held. A rejected directed
/// yield leaves the caller running. All other invalid decisions are scheduler defects.
fn choose(request: ScheduleRequest) -> Result<Option<SchedTask>, ScheduleError> {
    let _guard = kernel_guard::NoPreempt::new();
    let cpu = crate::mp::current_cpu_id();
    let current = current_task();
    let idle = is_idle(&current);
    let domain = current_domain().unwrap();
    let target = match request {
        ScheduleRequest::YieldTo(id) if current.id() == id => return Ok(None),
        ScheduleRequest::YieldTo(id) | ScheduleRequest::ExitTo(id) => Some(id),
        _ => None,
    };
    let decision = with_data(|data| {
        domain
            .scheduler
            .schedule(cpu, (!idle).then_some((&current, data)), request)
    })?;
    let next = match decision {
        ScheduleDecision::Continue => {
            assert!(matches!(
                request,
                ScheduleRequest::Yield | ScheduleRequest::Preempt
            ));
            return Ok(None);
        }
        ScheduleDecision::Idle => {
            assert!(target.is_none());
            if idle {
                return Ok(None);
            }
            IDLE.with_current(|slot| SchedTask::new(slot.clone().unwrap(), None))
        }
        ScheduleDecision::Switch(task) => {
            assert_eq!(
                task.task().domain_id(),
                domain.id(),
                "foreign scheduler token"
            );
            assert!(
                target.is_none_or(|id| id == task.task_id()),
                "wrong directed yield target"
            );
            task
        }
    };
    next.task()
        .start_run(cpu)
        .expect("scheduler returned a non-runnable task");
    record_trace(TraceEventKind::Switch, next.task());
    Ok(Some(next))
}

/// Moves current into outgoing and installs next with interrupts disabled. No local owner or
/// guard may be left on a terminating stack. Both new and resumed stacks call finish_switch.
fn switch(next: SchedTask, request: ScheduleRequest) {
    let next_context = next.task().context_ptr().cast_const();
    let previous = CURRENT.with_current(|slot| slot.replace(next).unwrap());
    let previous_context = previous.task().context_ptr();
    OUTGOING.with_current(|slot| assert!(slot.replace((previous, request)).is_none()));
    // SAFETY: Both slots keep the contexts alive. Only this CPU owns their scheduling tokens,
    // interrupts are disabled and no locks or per-CPU borrows cross the switch.
    unsafe { exarch::context::switch(previous_context, next_context) };
    finish_switch();
}

/// Handles both voluntary yields and timer preemption with interrupts disabled.
fn reschedule(request: ScheduleRequest) -> Result<(), ScheduleError> {
    let next = choose(request)?;
    let current = current_task();
    current.reset_slice();
    if let Some(next) = next {
        current
            .end_run(crate::mp::current_cpu_id())
            .expect("yield outside Running");
        drop(current);
        switch(next, request);
    }
    Ok(())
}

/// Resumes ordinary task execution. Interrupted tasks return through their trap epilogue instead.
fn resume_task() {
    exarch::trap::enable_local();
    stack::reap_released_stacks();
}

/// Requests a specific task and never falls back to a general yield.
pub fn yield_to(target: TaskRef) -> Result<(), ScheduleError> {
    assert_scheduler_initialized();
    if !preempt::can_schedule_now() || target.domain_id().into_repr() == 0 {
        return Err(ScheduleError::TargetUnavailable);
    }
    exarch::trap::disable_local();
    let result = reschedule(ScheduleRequest::YieldTo(target.id()));
    resume_task();
    result
}

/// Adopts the boot stack directly in a single-CPU FIFO domain.
pub fn init_current_cpu(current_stack: VirtAddrRange) {
    assert!(!initialized(), "scheduler is already initialized");
    let cpu = crate::mp::current_cpu_id();
    assert!(
        cpu.into_repr() < u64::BITS as usize,
        "CPU outside affinity mask"
    );
    let domain = domain::bootstrap(cpu);
    let idle =
        Task::new_detached_with_affinity(allocate_task_id(), idle_body, 1 << cpu.into_repr())
            .expect("cannot allocate idle stack");
    idle.mark_initial_runnable().unwrap();
    let root = Task::adopt_current(
        allocate_task_id(),
        KernelStack::adopt_existing(current_stack),
        cpu,
    );
    // SAFETY: The root has not been published yet.
    unsafe { root.set_domain(&domain) };
    IDLE.with_current(|slot| *slot = Some(idle));
    CURRENT.with_current(|slot| *slot = Some(SchedTask::new(root, None)));
    CURRENT_DOMAIN.with_current(|slot| *slot = Some(domain));
    SCHEDULER_ACTIVE.write_current(true);
}

/// Spawns through the same admission path as explicitly targeted work.
pub fn spawn(body: impl FnOnce() + Send + 'static) -> JoinHandle {
    current_domain()
        .expect("scheduler not initialized")
        .spawn(body)
        .expect("cannot spawn task")
        .join_handle()
}

/// Creates scheduler data before installing the trampoline's owned task reference.
pub fn spawn_in_domain(
    domain: &DomainRef,
    affinity: u64,
    body: impl FnOnce() + Send + 'static,
) -> Result<TaskRef, DomainError> {
    assert_scheduler_initialized();
    let task = Task::new_detached_with_affinity(allocate_task_id(), body, affinity)
        .map_err(|_| DomainError::Busy)?;
    // SAFETY: Admission still owns the unpublished task exclusively.
    unsafe { task.set_domain(domain) };
    let data = domain
        .scheduler
        .create_task_data(&task)
        .map_err(DomainError::Scheduler)?;
    task.mark_initial_runnable().unwrap();
    domain.increment_live_task();
    publish(SchedTask::new(Arc::clone(&task), data), EnqueueReason::New);
    Ok(task)
}

/// Moves the current task and CPU, then calls `finish` before enabling target scheduling.
///
/// Call from ordinary task context with interrupts enabled and no preemption guard held.
/// The callback observes the new domain with interrupts and preemption disabled. It must not
/// block, yield or fail. A same-domain request is a no-op and skips the callback. A concurrent
/// transfer involving either domain returns Busy. Failed preparation keeps the original CPU,
/// task and scheduler data together. Neither domain lock spans a scheduler hook or callback.
pub fn switch_current_to_with(
    target: &DomainRef,
    finish: impl FnOnce(),
) -> Result<(), DomainError> {
    if !preempt::can_schedule_now() {
        return Err(DomainError::Busy);
    }
    let _guard = exspin::NoPreemptIrqSave::new();
    let cpu = crate::mp::current_cpu_id();
    let task = current_task_ref().ok_or(DomainError::InvalidTarget)?;
    let source = current_domain().unwrap();
    if !task.is_running_on(cpu) || task.domain_id() != source.id() {
        return Err(DomainError::InvalidTarget);
    }
    if source.id() == target.id() {
        return Ok(());
    }
    source.reserve_transfer(target, cpu)?;
    let result = (|| {
        let data = target.scheduler.prepare_cpu_join(cpu, &task)?;
        if let Err(error) = source.scheduler.prepare_cpu_leave(cpu, &task) {
            target.scheduler.cancel_cpu_join(cpu, &task);
            return Err(error);
        }
        with_data(|old| source.scheduler.commit_cpu_leave(cpu, &task, old));
        source.commit_transfer(target, cpu, || {
            // SAFETY: Only this Running task can transfer itself. IRQ exclusion and the domain
            // reservations serialize local access; unsafe observers must exclude this update.
            unsafe { task.set_domain(target) };
            CURRENT_DOMAIN.with_current(|slot| *slot = Some(Arc::clone(target)));
        });
        with_data(|slot| {
            *slot = data;
            target.scheduler.commit_cpu_join(cpu, &task, slot);
        });
        finish();
        target.scheduler.activate_cpu(cpu);
        Ok(())
    })();
    source.release_transfer(target);
    result.map_err(DomainError::Scheduler)
}

/// Routes each completion waiter after releasing the completion queue lock.
fn wake_tasks(tasks: alloc::vec::Vec<TaskRef>) {
    for task in tasks {
        wake_waiter(task);
    }
}

/// Registers a timer on the current CPU before the task can switch away.
///
/// The caller disables local interrupts so expiry cannot run before registration commits.
/// Returns `TaskError::AllocationFailed` if the queue cannot grow.
pub fn register_timer(
    task: TaskRef,
    generation: u64,
    deadline: TimeValue,
    queue: Option<Arc<WaitQueue>>,
) -> Result<(), TaskError> {
    let target = TimerTarget {
        task,
        generation,
        queue,
    };
    local_timers()
        .lock()
        .try_push(deadline, target)
        .map_err(|_| TaskError::AllocationFailed)
}

/// Cancels a task's exact timer registration if it has not already been extracted for expiry.
pub fn cancel_timer(task: &Task, generation: u64, cpu_id: LogicalCpuId) {
    let _guard = kernel_guard::NoPreempt::new();
    let timers = if cpu_id == crate::mp::current_cpu_id() {
        local_timers()
    } else {
        // SAFETY: Registration recorded a CPU with a live per-CPU area. The queue lock
        // serializes local and remote access.
        unsafe { TIMERS.remote_ref_raw(cpu_id.into_repr()) }
    };
    let task_id = task.id();
    let target = timers
        .lock()
        .cancel_where(|target| target.generation == generation && target.task.id() == task_id);
    drop(target);
}

/// Makes one generic synchronization waiter runnable in its current scheduling domain.
///
/// Wake paths never context-switch directly. Wait and timer ownership locks must be released
/// before queue publication requests scheduling on the selected CPU.
pub fn wake_waiter(task: TaskRef) {
    let token = task.wake_from_wait();
    publish_wake(task, token);
}

/// Replays a sleep timer callback after the task has blocked without a deadline.
///
/// The callback may be rejected by lifecycle validation. If accepted, publication follows the
/// ordinary sleep-timer path so tests can verify that this wake cannot grant a semaphore permit.
#[cfg(feature = "foundation-test")]
pub(crate) fn wake_from_stale_sleep_timer(task: TaskRef) {
    let generation = task.sleep_generation();
    let token = task.wake_from_sleep(generation);
    publish_wake(task, token);
}

/// Prepares the current task's wait and switches away if the wait was committed.
///
/// Calls `prepare` with the current task, local IRQs disabled and no run-queue lock held. The
/// callback returns true after committing the supplied task's wait, or false without changing
/// that task. It must release resource locks before returning. A true result from this function
/// means the wait resumed. The primitive must still check its grant or predicate.
pub fn block_current_if(
    prepare: impl FnOnce(TaskRef, LogicalCpuId) -> Result<bool, TaskError>,
) -> Result<bool, TaskError> {
    assert_scheduler_initialized();
    if !preempt::can_schedule_now() {
        return Err(TaskError::InCriticalSection);
    }
    #[cfg(feature = "foundation-test")]
    run_wait_registration_hook();
    exarch::trap::disable_local();
    let Some(current) = current_task_ref() else {
        resume_task();
        return Err(TaskError::NotTaskContext);
    };
    let result = prepare(current, crate::mp::current_cpu_id());
    if matches!(result, Ok(true)) {
        block_current_registered();
    }
    resume_task();
    result
}

/// Switches away after the current task commits to waiting, with interrupts disabled.
///
/// Even an early wake goes through the handoff so the scheduler sees Block followed by exactly
/// one Waked publication.
pub fn block_current_registered() {
    preempt::take_reschedule_request();
    record_trace(TraceEventKind::Block, &current_task());
    let next = choose(ScheduleRequest::Block).unwrap().unwrap();
    switch(next, ScheduleRequest::Block);
}

/// Tests whether the interrupted task may consume a deferred request.
///
/// Cooperative policy, a critical section, or an exit handoff leaves the pending bit intact.
fn interrupt_exit_permitted(
    policy: DomainPolicy,
    running_on_current_cpu: bool,
    allowed: bool,
) -> bool {
    allowed && matches!(policy, DomainPolicy::Preemptive { .. }) && running_on_current_cpu
}

/// Consumes a deferred request at the shared interrupt-exit safe point.
///
/// Source acknowledgement precedes this callback. The saved interrupt frame resumes through
/// normal trap return when its preempted task is selected again.
pub(crate) fn interrupt_exit() {
    if !preempt::can_preempt_from_interrupt() || !SCHEDULER_ACTIVE.read_current() {
        return;
    }
    let cpu = crate::mp::current_cpu_id();
    let task = current_task();
    let permitted = interrupt_exit_permitted(
        current_domain().unwrap().policy(),
        task.is_running_on(cpu),
        true,
    );
    if preempt::take_reschedule_request_if(permitted) {
        record_trace(TraceEventKind::ReschedulePending, &task);
        reschedule(ScheduleRequest::Preempt).unwrap();
    }
}

/// Returns the earliest timer deadline registered on this CPU.
pub fn next_sleep_deadline() -> Option<TimeValue> {
    let _guard = kernel_guard::NoPreempt::new();
    local_timers().lock().next_deadline()
}

/// Wakes tasks with timers due at or before `now` on the current CPU.
pub fn wake_sleepers(now: TimeValue) {
    let _guard = kernel_guard::NoPreempt::new();
    let timers = local_timers();
    loop {
        let target = timers.lock().pop_first_expired(now);
        let Some(TimerTarget {
            task,
            generation,
            queue,
        }) = target
        else {
            break;
        };
        let publish = match queue {
            // Only the path that removes the wait queue entry may wake the task. A notifier
            // may have removed it after this timer left the timer queue.
            Some(queue) => queue.expire(&task, generation),
            None => task.wake_from_sleep(generation),
        };
        publish_wake(task, publish);
    }
}

/// Registers a timer before committing sleep, rolling back if lifecycle validation fails.
pub fn sleep_until(deadline: TimeValue) -> Result<(), TaskError> {
    if !preempt::can_schedule_now() {
        return Err(TaskError::InCriticalSection);
    }
    if deadline <= exarch::time::monotonic_time() {
        yield_now();
        return Ok(());
    }
    block_current_if(|current, cpu| {
        let generation = current.next_sleep_generation();
        register_timer(Arc::clone(&current), generation, deadline, None)?;
        if current.sleep(cpu).is_err() {
            cancel_timer(&current, generation, cpu);
            return Err(TaskError::CannotBlock);
        }
        Ok(true)
    })
    .map(|_| ())
}

/// Sleeps the current task for a relative duration.
///
/// A zero duration yields immediately. A positive duration computes a saturated absolute
/// deadline and follows [`sleep_until`].
pub fn sleep(duration: Duration) -> Result<(), TaskError> {
    sleep_until(exarch::time::monotonic_time().saturating_add(duration))
}

/// Blocks the current task if the target has not yet published completion.
pub fn block_current_on(completion: &Completion) -> Result<(), TaskError> {
    block_current_if(|current, cpu| {
        let mut waiters = completion.lock_waiters();
        // On exit, the target sets its completion flag, takes the registered joiners
        // under this lock, then wakes them after releasing it. If the target already
        // took the joiners, this recheck sees the flag and skips blocking. If the flag
        // is still clear, the target can't take the joiners until we've registered.
        if completion.is_completed() {
            return Ok(false);
        }
        waiters.register(current, cpu)?;
        // Returning drops the queue lock before block_current_if switches tasks.
        Ok(true)
    })
    .map(|_| ())
}

/// Offers the current CPU to its domain scheduler, including from the idle loop.
pub fn yield_now() {
    assert_scheduler_initialized();
    assert!(
        preempt::can_schedule_now(),
        "yield while scheduling disabled"
    );
    stack::reap_released_stacks();
    exarch::trap::disable_local();
    preempt::take_reschedule_request();
    reschedule(ScheduleRequest::Yield).unwrap();
    resume_task();
}

/// Completes the first context-switch handoff from a newly entered task.
///
/// A fresh task has no saved trap frame. Even when selected at interrupt exit it must enable
/// interrupts after the handoff so it can receive timers and reciprocal IPIs.
pub(crate) fn finish_initial_switch() -> TaskRef {
    finish_switch();
    let task = current_task();
    resume_task();
    task
}

/// Publishes completion with interrupts disabled and relinquishes all temporary references
/// before leaving a stack that will never resume.
pub fn exit_current(request: ScheduleRequest) -> ! {
    assert!(
        preempt::can_schedule_now(),
        "exit while scheduling disabled"
    );
    exarch::trap::disable_local();
    let task = current_task_ref().expect("idle cannot exit");
    wake_tasks(task.complete(crate::mp::current_cpu_id()));
    record_trace(TraceEventKind::Exit, &task);
    drop(task);
    let next = choose(request).expect("exit target unavailable").unwrap();
    switch(next, request);
    unreachable!("exited task resumed")
}

/// Completes the current task and switches permanently to an exact target in the same domain.
///
/// # Panics
///
/// Panics if the target is detached, scheduling is disabled or the target cannot be selected.
pub fn exit_and_yield_to(target: TaskRef) -> ! {
    assert_ne!(target.domain_id().into_repr(), 0, "detached exit target");
    let id = target.id();
    drop(target);
    exit_current(ScheduleRequest::ExitTo(id))
}

/// Exits the current task and transfers control to the domain's permanent idle task.
///
/// Secondary CPUs use this after startup. Idle polls the domain scheduler by yielding.
///
/// # Panics
///
/// Panics outside a running task or when scheduling is disabled.
pub fn run_idle() -> ! {
    exit_current(ScheduleRequest::Exit)
}

/// Runs the owned idle task body.
///
/// Explicit yields poll the domain scheduler without adding timer-driven preemption.
fn idle_body() {
    loop {
        yield_now();
        hint::spin_loop();
    }
}

#[cfg(test)]
mod interrupt_exit_tests {
    //! Interrupt exit policy for preemptive and cooperative domains.

    use core::time::Duration;

    use super::{DomainPolicy, interrupt_exit_permitted};

    /// Retains cooperative requests and requests protected by a preemption guard.
    ///
    /// A software interrupt must preserve the same domain policy as a timer interrupt.
    #[test]
    fn respects_domain_policy_and_guard() {
        let preemptive = DomainPolicy::Preemptive {
            time_slice: Duration::from_millis(10),
        };
        assert!(!interrupt_exit_permitted(
            DomainPolicy::Cooperative,
            true,
            true
        ));
        assert!(!interrupt_exit_permitted(preemptive, true, false));
        assert!(interrupt_exit_permitted(preemptive, true, true));
    }

    /// Defers requests whenever the current task is not currently running on this CPU.
    #[test]
    fn rejects_non_running_current_tasks() {
        let policy = DomainPolicy::Preemptive {
            time_slice: Duration::from_millis(10),
        };
        assert!(!interrupt_exit_permitted(policy, false, true));
    }
}
