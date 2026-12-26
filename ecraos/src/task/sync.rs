//! FIFO synchronization primitives for kernel tasks.
//!
//! Resource locks cover the admission check and waiter registration together. To wake a waiter,
//! the release path removes its entry under the same lock, then makes the task runnable after
//! unlocking. For a timed wait, whichever path removes the wait queue entry first wakes the
//! task. The timer path releases the timer queue lock before accessing the wait queue.

use alloc::{collections::VecDeque, sync::Arc, vec::Vec};
use core::{
    ops::{Deref, DerefMut},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};

use exarch::time::{Duration, TimeValue};
use exspin::SpinNoIrq;

use crate::mp::LogicalCpuId;

use super::{Task, TaskError, TaskRef, TimedWaitResult, runtime};

/// One scheduling gap armed only by the deterministic foundation workload.
#[cfg(feature = "foundation-test")]
#[expercpu::def_percpu]
static YIELD_BEFORE_WAIT: bool = false;

/// Arms one yield after a failed acquisition and before waiter registration on this CPU.
#[cfg(feature = "foundation-test")]
pub(crate) fn yield_before_next_sync_wait() {
    YIELD_BEFORE_WAIT.write_current(true);
}

/// Runs an armed scheduling gap before acquiring any synchronization queue lock.
#[cfg(feature = "foundation-test")]
pub(super) fn run_wait_registration_hook() {
    if YIELD_BEFORE_WAIT.read_current() {
        YIELD_BEFORE_WAIT.write_current(false);
        runtime::yield_now();
    }
}

/// A FIFO of blocked mutex or condition variable waiters.
pub(super) struct WaitQueue {
    /// Waiters in registration order. The path that removes an entry wakes the task.
    queue: SpinNoIrq<VecDeque<TaskRef>>,
}

/// Registration and wakeup for a FIFO wait queue.
impl WaitQueue {
    /// Creates an empty wait queue.
    const fn new() -> Self {
        Self {
            queue: SpinNoIrq::new(VecDeque::new()),
        }
    }

    /// Atomically registers and blocks the current task while holding the wait-queue lock.
    ///
    /// Scheduler code calls this helper with local interrupts disabled. The queue lock covers the
    /// lifecycle transition, so a concurrent wake cannot observe a published-but-running task.
    fn prepare_block(&self, task: TaskRef, cpu_id: LogicalCpuId) -> Result<(), TaskError> {
        self.prepare_block_if(task, cpu_id, |_| true).map(|_| ())
    }

    /// Rechecks a resource predicate and commits the current task's wait under the queue lock.
    ///
    /// Returns false without changing task state when `should_block` is false. The predicate must
    /// not block or reacquire this queue. Resource acquisition and release must use this queue
    /// lock too, so neither can pass between the predicate check and waiter publication.
    fn prepare_block_if(
        &self,
        task: TaskRef,
        cpu_id: LogicalCpuId,
        should_block: impl FnOnce(&VecDeque<TaskRef>) -> bool,
    ) -> Result<bool, TaskError> {
        let mut queue = self.queue.lock();
        if !should_block(&queue) {
            return Ok(false);
        }
        task.set_wait_state()?;
        if task.block(cpu_id).is_err() {
            task.clear_wait_state();
            return Err(TaskError::CannotBlock);
        }
        queue.push_back(task);
        Ok(true)
    }

    /// Commits the current task's timed wait before publishing it to notifiers.
    ///
    /// Local interrupts must remain disabled until the caller releases its mutex and schedules
    /// away. The timer retains a strong queue reference even after expiry starts on another CPU.
    fn prepare_timed_block(
        self: &Arc<Self>,
        task: TaskRef,
        cpu_id: LogicalCpuId,
        deadline: TimeValue,
    ) -> Result<(), TaskError> {
        let mut queue = self.queue.lock();
        task.set_wait_state()?;
        let generation = match task.timed_wait(cpu_id) {
            Ok(generation) => generation,
            Err(_) => {
                task.clear_wait_state();
                return Err(TaskError::CannotBlock);
            }
        };
        if let Err(error) = runtime::register_timer(
            Arc::clone(&task),
            generation,
            deadline,
            Some(Arc::clone(self)),
        ) {
            task.cancel_timed_wait(generation, cpu_id);
            task.clear_wait_state();
            return Err(error);
        }
        queue.push_back(task);
        Ok(())
    }

    /// Removes and wakes the oldest waiter, if any.
    ///
    /// The wait queue lock is released before cancelling a timer or publishing runnable work.
    fn wake_one(&self) {
        let task = self.queue.lock().pop_front();
        if let Some(task) = task {
            Self::notify(task);
        }
    }

    /// Removes all current waiters, then wakes them in FIFO order outside the queue lock.
    fn wake_all(&self) {
        let tasks: Vec<_> = self.queue.lock().drain(..).collect();
        for task in tasks {
            Self::notify(task);
        }
    }

    /// Finishes a notification after removing the waiter from its queue.
    ///
    /// Timeout processing cannot wake this waiter once the notifier has removed the entry.
    fn notify(task: TaskRef) {
        if let Some(cpu_id) = task.timer_cpu() {
            runtime::cancel_timer(&task, task.sleep_generation(), cpu_id);
        }
        runtime::wake_waiter(task);
    }

    /// Removes the entry for a timed wait and records a timeout if the entry is still present.
    ///
    /// A later generation stays queued. Only a winning timeout after stack handoff takes the
    /// parked token. An earlier timeout leaves publication to the incoming stack.
    pub(super) fn expire(&self, task: &Task, generation: u64) -> Option<super::SchedulerTaskData> {
        {
            let mut queue = self.queue.lock();
            let index = queue.iter().position(|entry| {
                entry.id() == task.id() && entry.sleep_generation() == generation
            })?;
            queue.remove(index);
        }
        task.wake_from_timed_wait_on_timedout(generation)
    }

    /// Returns the number of registered waiters.
    fn len(&self) -> usize {
        let _guard = kernel_guard::NoPreempt::new();
        self.queue.lock().len()
    }
}

/// A non-reentrant blocking mutex with FIFO ownership handoff.
///
/// The wait-queue lock serializes admission, waiter registration, value return and reservation.
/// No lock is retained across a scheduler context switch or wake publication.
pub struct Mutex<T> {
    /// Protected value and ownership state.
    value: SpinNoIrq<Option<T>>,
    /// Current owner task identity, or zero outside task context.
    owner: AtomicUsize,
    /// FIFO waiters used for admission ordering.
    waiters: WaitQueue,
    /// Task ID reserved by unlock for the next FIFO waiter, or zero when no handoff is pending.
    reserved: AtomicUsize,
}

/// Acquisition and FIFO handoff for a mutex.
impl<T> Mutex<T> {
    /// Creates an unlocked mutex containing `value`.
    pub const fn new(value: T) -> Self {
        Self {
            value: SpinNoIrq::new(Some(value)),
            owner: AtomicUsize::new(0),
            waiters: WaitQueue::new(),
            reserved: AtomicUsize::new(0),
        }
    }

    /// Attempts to acquire the mutex without blocking.
    ///
    /// Returns [`TaskError::WouldDeadlock`] if the caller already owns it, or
    /// [`TaskError::CannotBlock`] if the value is held or reserved for another waiter.
    pub fn try_lock(&self) -> Result<MutexGuard<'_, T>, TaskError> {
        let caller = runtime::current_task_id().map_or(0, |id| id.into_repr() as usize);
        let queue = self.waiters.queue.lock();
        if self.owner.load(Ordering::Acquire) == caller && caller != 0 {
            return Err(TaskError::WouldDeadlock);
        }
        if self.admission_blocked(caller, &queue) {
            return Err(TaskError::CannotBlock);
        }
        let mut value = self.value.lock();
        let Some(inner) = value.take() else {
            return Err(TaskError::CannotBlock);
        };
        self.owner.store(caller, Ordering::Release);
        if self.reserved.load(Ordering::Acquire) == caller {
            self.reserved.store(0, Ordering::Release);
        }
        Ok(MutexGuard {
            mutex: self,
            value: Some(inner),
        })
    }

    /// Acquires the mutex, blocking in FIFO order while another task owns it.
    ///
    /// Returns [`TaskError::WouldDeadlock`] if the calling task already owns the mutex.
    pub fn lock(&self) -> Result<MutexGuard<'_, T>, TaskError> {
        let caller = runtime::current_task_id()
            .ok_or(TaskError::NotTaskContext)?
            .into_repr() as usize;
        loop {
            match self.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TaskError::CannotBlock) => {
                    runtime::block_current_if(|task, cpu_id| {
                        self.waiters.prepare_block_if(task, cpu_id, |queue| {
                            self.admission_blocked(caller, queue)
                        })
                    })?;
                }
                Err(error) => return Err(error),
            }
        }
    }

    /// Returns the number of queued waiters.
    pub fn waiter_count(&self) -> usize {
        self.waiters.len()
    }

    /// Tests FIFO admission and value availability while the caller holds this mutex's queue.
    fn admission_blocked(&self, caller: usize, queue: &VecDeque<TaskRef>) -> bool {
        let reserved = self.reserved.load(Ordering::Acquire);
        (reserved != 0 && reserved != caller)
            || (!queue.is_empty() && reserved == 0)
            || self.value.lock().is_none()
    }

    /// Returns the value and reserves FIFO ownership before waking a waiter.
    ///
    /// Remote queue notification follows release of the IRQ-saving publication guard.
    fn unlock(&self, value: T) {
        let waiter = {
            let mut queue = self.waiters.queue.lock();
            *self.value.lock() = Some(value);
            self.owner.store(0, Ordering::Release);
            let waiter = queue.pop_front();
            self.reserved.store(
                waiter
                    .as_ref()
                    .map_or(0, |task| task.id().into_repr() as usize),
                Ordering::Release,
            );
            waiter
        };
        if let Some(task) = waiter {
            runtime::wake_waiter(task);
        }
    }
}

/// A guard holding one mutex value.
pub struct MutexGuard<'a, T> {
    /// The mutex that owns the protected value.
    mutex: &'a Mutex<T>,
    /// Value temporarily moved out of the mutex storage.
    value: Option<T>,
}

/// Shared access to the value held by the guard.
impl<T> Deref for MutexGuard<'_, T> {
    /// Value protected by the mutex.
    type Target = T;

    /// Borrows the protected value.
    fn deref(&self) -> &Self::Target {
        self.value.as_ref().expect("mutex guard value missing")
    }
}

/// Exclusive access to the value held by the guard.
impl<T> DerefMut for MutexGuard<'_, T> {
    /// Borrows the protected value mutably.
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.value.as_mut().expect("mutex guard value missing")
    }
}

/// Returns the value and passes ownership to the next waiter, if any.
impl<T> Drop for MutexGuard<'_, T> {
    /// Releases the mutex.
    fn drop(&mut self) {
        if let Some(value) = self.value.take() {
            self.mutex.unlock(value);
        }
    }
}

/// A condition variable for waiting on a predicate protected by a mutex.
///
/// Check the predicate with the mutex held and recheck it after every successful wait.
/// Notifications apply only to waiters already registered and do not transfer mutex ownership.
pub struct Condvar {
    /// Shared with any outstanding timer callback. Created on the first wait.
    waiters: SpinNoIrq<Option<Arc<WaitQueue>>>,
}

/// Waiting and notification on a condition variable.
impl Condvar {
    /// Creates an empty condition variable without allocating a wait queue.
    pub const fn new() -> Self {
        Self {
            waiters: SpinNoIrq::new(None),
        }
    }

    /// Releases the supplied mutex, blocks, and reacquires it after a notification.
    ///
    /// On error, the supplied guard is dropped and no guard is returned.
    pub fn wait<'a, T>(&self, guard: MutexGuard<'a, T>) -> Result<MutexGuard<'a, T>, TaskError> {
        self.wait_inner(guard, None).map(|(guard, _)| guard)
    }

    /// Releases the mutex while waiting for a notification with a deadline.
    ///
    /// Reacquires the mutex before returning the [`TimedWaitResult`]. Reacquisition can finish
    /// after the deadline. On error, the supplied guard is dropped and no guard is returned.
    pub fn wait_timeout<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        timeout: Duration,
    ) -> Result<(MutexGuard<'a, T>, TimedWaitResult), TaskError> {
        let deadline = exarch::time::monotonic_time().saturating_add(timeout);
        self.wait_inner(guard, Some(deadline))
    }

    /// Registers before releasing the mutex, then waits with no queue lock held.
    fn wait_inner<'a, T>(
        &self,
        guard: MutexGuard<'a, T>,
        deadline: Option<TimeValue>,
    ) -> Result<(MutexGuard<'a, T>, TimedWaitResult), TaskError> {
        if !runtime::can_schedule_now() {
            return Err(TaskError::InCriticalSection);
        }
        let task = runtime::current_task_ref().ok_or(TaskError::NotTaskContext)?;
        let mutex = guard.mutex;
        let waiters = Arc::clone(
            self.waiters
                .lock()
                .get_or_insert_with(|| Arc::new(WaitQueue::new())),
        );
        exarch::trap::disable_local();
        let cpu_id = crate::mp::current_cpu_id();
        let registered = match deadline {
            Some(deadline) => waiters.prepare_timed_block(Arc::clone(&task), cpu_id, deadline),
            None => waiters.prepare_block(Arc::clone(&task), cpu_id),
        };
        if registered.is_ok() {
            drop(guard);
            runtime::block_current_registered();
        }
        exarch::trap::enable_local();
        registered?;
        let result = if deadline.is_some() {
            task.take_wait_result()
                .expect("resumed timed wait without a result")
        } else {
            TimedWaitResult::Notified
        };
        Ok((mutex.lock()?, result))
    }

    /// Notifies the oldest blocked waiter without transferring mutex ownership.
    pub fn notify_one(&self) {
        let waiters = self.waiters.lock().clone();
        if let Some(waiters) = waiters {
            waiters.wake_one();
        }
    }

    /// Notifies all registered waiters without transferring mutex ownership.
    pub fn notify_all(&self) {
        let waiters = self.waiters.lock().clone();
        if let Some(waiters) = waiters {
            waiters.wake_all();
        }
    }
}

/// Default construction of a condition variable.
impl Default for Condvar {
    /// Creates a condition variable with no waiters.
    fn default() -> Self {
        Self::new()
    }
}

/// A bounded FIFO counting semaphore with one permit per acquisition.
///
/// The wait-queue lock serializes permit consumption, waiter registration and release. A release
/// either increments the available count or transfers one permit directly to the selected waiter.
/// Each waiter retains its own grant, so unrelated wakes do not complete an acquisition and later
/// releases cannot overwrite permits already assigned to other waiters.
pub struct Semaphore {
    /// Number of currently available permits.
    permits: AtomicUsize,
    /// Maximum permit count.
    max: usize,
    /// FIFO acquisition records, retained across wakes that do not supply a permit.
    waiters: SpinNoIrq<VecDeque<Arc<SemaphoreWaiter>>>,
}

/// One semaphore acquisition and its independent, monotonic permit grant.
///
/// The acquiring task retains this record until success. The release path removes its queue
/// reference and publishes `granted` before wakeup. An unrelated wake preserves queue membership
/// and cannot consume another acquisition's grant, even when the same task waits again later.
struct SemaphoreWaiter {
    /// The task whose acquisition owns this queue position.
    task: TaskRef,
    /// Whether one release has transferred its permit to this exact acquisition.
    granted: AtomicBool,
}

/// Permit accounting and FIFO handoff for a semaphore.
impl Semaphore {
    /// Creates a semaphore with `initial` permits and a fixed `max`.
    ///
    /// # Panics
    ///
    /// Panics if `initial` exceeds `max`.
    pub const fn new(initial: usize, max: usize) -> Self {
        assert!(initial <= max);
        Self {
            permits: AtomicUsize::new(initial),
            max,
            waiters: SpinNoIrq::new(VecDeque::new()),
        }
    }

    /// Acquires one permit, blocking in FIFO order while none is available.
    ///
    /// A blocked acquisition consumes only its own release-side grant. An unrelated wake rechecks
    /// that grant and blocks again without losing its FIFO position.
    pub fn acquire(&self) -> Result<(), TaskError> {
        runtime::current_task_id().ok_or(TaskError::NotTaskContext)?;
        let mut waiter = None;
        loop {
            if self.try_acquire_permit(waiter.as_deref()) {
                return Ok(());
            }
            runtime::block_current_if(|task, cpu_id| {
                self.prepare_acquire(&mut waiter, task, cpu_id)
            })?;
        }
    }

    /// Releases one permit and rejects over-release.
    ///
    /// A queued waiter receives the permit directly. With no waiter, returns
    /// [`TaskError::InvalidTarget`] if the available permit count is already at its maximum.
    pub fn release(&self) -> Result<(), TaskError> {
        let waiter = {
            let mut queue = self.waiters.lock();
            let waiter = queue.pop_front();
            if let Some(waiter) = &waiter {
                waiter.granted.store(true, Ordering::Release);
            } else {
                let current = self.permits.load(Ordering::Acquire);
                if current >= self.max {
                    return Err(TaskError::InvalidTarget);
                }
                self.permits.store(current + 1, Ordering::Release);
            }
            waiter
        };
        if let Some(waiter) = waiter {
            runtime::wake_waiter(Arc::clone(&waiter.task));
        }
        Ok(())
    }

    /// Returns the number of available permits, excluding grants already assigned to waiters.
    pub fn available(&self) -> usize {
        self.permits.load(Ordering::Acquire)
    }

    /// Consumes an unassigned permit while excluding waiter registration and release.
    fn try_acquire_permit(&self, waiter: Option<&SemaphoreWaiter>) -> bool {
        let queue = self.waiters.lock();
        if waiter.is_some_and(|waiter| waiter.granted.load(Ordering::Acquire)) {
            return true;
        }
        let current = self.permits.load(Ordering::Acquire);
        if current == 0 || !queue.is_empty() {
            return false;
        }
        self.permits.store(current - 1, Ordering::Release);
        true
    }

    /// Rechecks admission and commits or renews this acquisition's wait under the resource lock.
    ///
    /// A waiter resumed without a grant can block again using its existing wait queue entry,
    /// keeping its position in the queue.
    fn prepare_acquire(
        &self,
        waiter: &mut Option<Arc<SemaphoreWaiter>>,
        task: TaskRef,
        cpu_id: LogicalCpuId,
    ) -> Result<bool, TaskError> {
        let mut queue = self.waiters.lock();
        if waiter
            .as_ref()
            .is_some_and(|waiter| waiter.granted.load(Ordering::Acquire))
            || (self.permits.load(Ordering::Acquire) != 0 && queue.is_empty())
        {
            return Ok(false);
        }
        let waiter = waiter.get_or_insert_with(|| {
            Arc::new(SemaphoreWaiter {
                task,
                granted: AtomicBool::new(false),
            })
        });
        let position = queue.iter().position(|entry| Arc::ptr_eq(entry, waiter));
        match waiter.task.set_wait_state() {
            Ok(()) => {}
            Err(TaskError::AlreadyWaiting) if position.is_some() => {}
            Err(error) => return Err(error),
        }
        if waiter.task.block(cpu_id).is_err() {
            if let Some(position) = position {
                queue.remove(position);
            }
            waiter.task.clear_wait_state();
            return Err(TaskError::CannotBlock);
        }
        if position.is_none() {
            queue.push_back(Arc::clone(waiter));
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    //! Semaphore permit accounting without a scheduler.

    use super::{Semaphore, TaskError};

    /// Rejects a release at the configured limit without changing the count.
    #[test]
    fn semaphore_release_never_exceeds_its_bound() {
        let semaphore = Semaphore::new(0, 1);
        assert_eq!(semaphore.release(), Ok(()));
        assert_eq!(semaphore.available(), 1);
        assert_eq!(semaphore.release(), Err(TaskError::InvalidTarget));
        assert_eq!(semaphore.available(), 1);
    }
}
