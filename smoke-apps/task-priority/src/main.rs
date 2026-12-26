#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! A priority scheduler chooses the highest eligible priority first.

use core::sync::atomic::{AtomicUsize, Ordering};

use ecraos::{app_main_bsp, task};

/// Records the observable order of the three worker steps.
static ORDER: AtomicUsize = AtomicUsize::new(0);

/// Runs high-priority work before an older low-priority task.
#[app_main_bsp]
fn main() {
    let original = task::current_domain().expect("the BSP has no current domain");
    let root = task::current_task_id().expect("the BSP has no current task");
    let scheduler = task::PriorityScheduler::new(move |scheduled| {
        if scheduled.id() == root {
            1
        } else if scheduled.affinity() == 1 {
            2
        } else {
            0
        }
    });
    let domain = task::create_domain_with_scheduler(task::DomainPolicy::Cooperative, scheduler)
        .expect("could not create the priority Domain");

    let low = domain
        .spawn(|| assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 3))
        .expect("could not create the low-priority task");
    let first = domain
        .spawn_with_affinity(1, || {
            assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 0);
            task::yield_now();
            assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 2);
        })
        .expect("could not create the first high-priority task");
    let second = domain
        .spawn_with_affinity(1, || {
            assert_eq!(ORDER.fetch_add(1, Ordering::Relaxed), 1);
        })
        .expect("could not create the second high-priority task");

    task::switch_current_to(&domain).expect("could not enter the priority Domain");
    task::yield_now();
    task::yield_to(low.clone()).expect("the low-priority task was not schedulable");

    for worker in [first, second, low] {
        worker.join().expect("priority worker did not finish");
    }
    assert_eq!(ORDER.load(Ordering::Acquire), 4);

    task::switch_current_to(&original).expect("could not restore the original Domain");
    let id = domain.id();
    drop(domain);
    task::destroy_domain(id).expect("the priority Domain could not be destroyed");
    log::info!("Priority scheduler example completed");
}
