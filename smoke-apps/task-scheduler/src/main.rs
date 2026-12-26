#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! A small custom scheduler that keeps one piece of private data per task.

extern crate alloc;

use alloc::boxed::Box;
use core::sync::atomic::{AtomicUsize, Ordering};

use ecraos::{app_main_bsp, task};

/// The value returned by the example tasks after they have run.
static COMPLETED: AtomicUsize = AtomicUsize::new(0);

/// Data created by the scheduler for each admitted task.
struct TaskData {
    /// The task ID associated with this scheduler record.
    task_id: task::TaskId,
}

/// A scheduler that delegates placement to ecraOS's FIFO scheduler.
///
/// The wrapper is deliberately small. It shows the part an application supplies, while the
/// built-in FIFO handles runnable-task storage and task selection.
struct ExampleScheduler(task::FifoScheduler);

impl task::Scheduler for ExampleScheduler {
    /// Creates the record that travels with a task through the scheduler.
    fn create_task_data(
        &self,
        task: &task::Task,
    ) -> Result<task::SchedulerTaskData, task::SchedulerError> {
        Ok(Some(Box::new(TaskData { task_id: task.id() })))
    }

    /// Publishes a task to the FIFO.
    fn enqueue(&self, scheduled: task::SchedTask, reason: task::EnqueueReason) {
        let data = scheduled
            .downcast_ref::<TaskData>()
            .expect("the example scheduler lost its task data");
        assert_eq!(data.task_id, scheduled.task_id());
        self.0.enqueue(scheduled, reason);
    }

    /// Delegates runnable-task selection to the FIFO.
    fn schedule(
        &self,
        cpu: ecraos::mp::LogicalCpuId,
        current: Option<(&task::Task, &mut task::SchedulerTaskData)>,
        request: task::ScheduleRequest,
    ) -> Result<task::ScheduleDecision, task::ScheduleError> {
        self.0.schedule(cpu, current, request)
    }
}

/// Runs two tasks in an application-provided scheduling domain.
#[app_main_bsp]
fn main() {
    let original = task::current_domain().expect("the BSP has no current domain");
    let domain = task::create_domain_with_scheduler(
        task::DomainPolicy::Cooperative,
        ExampleScheduler(task::FifoScheduler::new()),
    )
    .expect("could not create the example scheduling domain");

    task::switch_current_to(&domain).expect("could not enter the example scheduling domain");
    let first = domain
        .spawn(|| {
            COMPLETED.fetch_add(1, Ordering::Relaxed);
        })
        .expect("could not spawn the first task");
    let second = domain
        .spawn(|| {
            COMPLETED.fetch_add(1, Ordering::Relaxed);
        })
        .expect("could not spawn the second task");

    task::yield_now();
    first.join().expect("the first task did not finish");
    second.join().expect("the second task did not finish");
    assert_eq!(COMPLETED.load(Ordering::Relaxed), 2);
    task::switch_current_to(&original).expect("could not leave the example scheduling domain");
    let id = domain.id();
    drop(domain);
    task::destroy_domain(id).expect("the example domain still has live scheduling state");
    log::info!("Custom scheduler example completed");
}
