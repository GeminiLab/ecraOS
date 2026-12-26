#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! An exclusive scheduler keeps a CPU reserved for its current task.

use core::time::Duration;

use ecraos::{app_main_bsp, task};

/// Keeps the BSP's CPU reserved while the owner is sleeping.
#[app_main_bsp]
fn main() {
    let original = task::current_domain().expect("the BSP has no current domain");
    let domain = task::create_domain_with_scheduler(
        task::DomainPolicy::Cooperative,
        task::ExclusiveScheduler::new(),
    )
    .expect("could not create the exclusive Domain");

    task::switch_current_to(&domain).expect("could not enter the exclusive Domain");
    task::sleep(Duration::from_millis(1)).expect("exclusive owner could not sleep");

    let result = domain.spawn_with_affinity(1, || {});
    assert!(matches!(
        result,
        Err(task::DomainError::Scheduler(task::SchedulerError::Busy))
    ));

    task::switch_current_to(&original).expect("could not restore the original Domain");
    let id = domain.id();
    drop(domain);
    task::destroy_domain(id).expect("the exclusive Domain could not be destroyed");
    log::info!("Exclusive scheduler example completed");
}
