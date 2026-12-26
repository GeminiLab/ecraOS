#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! Two CPU-bound tasks take turns because the Domain uses timer preemption.

extern crate alloc;

use alloc::sync::Arc;
use core::{
    hint::spin_loop,
    sync::atomic::{AtomicUsize, Ordering},
    time::Duration,
};

use ecraos::{app_main_bsp, mp, reexport::exarch::time::monotonic_time, task};

/// Runs two tasks that never call yield or block.
#[app_main_bsp]
fn main() {
    let original = task::current_domain().expect("the BSP has no current domain");
    let domain = task::create_domain(task::DomainPolicy::Preemptive {
        time_slice: Duration::from_millis(10),
    })
    .expect("could not create the preemptive domain");
    task::switch_current_to(&domain).expect("could not enter the preemptive domain");

    let turn = Arc::new(AtomicUsize::new(0));
    let cpu = mp::current_cpu_id();
    let publish = task::RescheduleGuard::new();
    let workers: [task::JoinHandle; 2] = core::array::from_fn(|worker| {
        let turn = Arc::clone(&turn);
        task::spawn(move || {
            for round in 0..4 {
                let expected = round * 2 + worker;
                let deadline = monotonic_time() + Duration::from_secs(1);
                while turn.load(Ordering::Acquire) != expected {
                    assert!(monotonic_time() < deadline, "round-robin worker stalled");
                    spin_loop();
                }
                assert_eq!(mp::current_cpu_id(), cpu);
                turn.store(expected + 1, Ordering::Release);
            }
        })
    });
    drop(publish);

    for mut worker in workers {
        worker.join().expect("round-robin worker failed");
    }
    assert_eq!(turn.load(Ordering::Acquire), 8);

    task::switch_current_to(&original).expect("could not restore the original domain");
    let id = domain.id();
    drop(domain);
    task::destroy_domain(id).expect("the preemptive domain still has live tasks");
    log::info!("Timer preemption example completed on CPU {cpu}");
}
