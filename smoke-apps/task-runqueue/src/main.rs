#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! Runnable work survives while a PerCpuFifoScheduler has no attached CPU.

use core::sync::atomic::{AtomicUsize, Ordering};

use ecraos::{app_main_bsp, task};

/// The order in which the three queued tasks finish.
static ORDER: AtomicUsize = AtomicUsize::new(0);

/// Shows that a per-CPU run queue retains work across a temporary CPU departure.
#[app_main_bsp]
fn main() {
    let original = task::current_domain().expect("the BSP has no current domain");
    let domain = task::create_domain_with_scheduler(
        task::DomainPolicy::Cooperative,
        task::PerCpuFifoScheduler::new(),
    )
    .expect("could not create the run-queue Domain");

    task::switch_current_to(&domain).expect("could not attach the BSP to the run-queue Domain");
    let first = domain
        .spawn(|| assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 0))
        .expect("could not queue the first task");
    let second = domain
        .spawn(|| assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 1))
        .expect("could not queue the second task");

    task::switch_current_to(&original).expect("could not detach the BSP from the run-queue Domain");
    assert!(domain.cpu_snapshot().is_empty());

    let third = domain
        .spawn(|| assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 2))
        .expect("could not queue work while the Domain was inactive");
    task::yield_now();
    assert_eq!(ORDER.load(Ordering::Acquire), 0);

    task::switch_current_to(&domain).expect("could not reattach the BSP to the run-queue Domain");
    let local = domain
        .spawn(|| assert_eq!(ORDER.load(Ordering::Acquire), 1))
        .expect("could not queue local work");
    for task in [first, second, third, local] {
        task.join().expect("queued task did not finish");
    }
    assert_eq!(ORDER.load(Ordering::Acquire), 3);

    task::switch_current_to(&original).expect("could not restore the original Domain");
    let id = domain.id();
    drop(domain);
    task::destroy_domain(id).expect("the run-queue Domain could not be destroyed");
    log::info!("Per-CPU run queue example completed");
}
