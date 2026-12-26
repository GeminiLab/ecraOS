#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! A task waits for another task to finish and joins it.

extern crate alloc;

use alloc::sync::Arc;

use ecraos::{app_main_bsp, task};

/// Shows the completion wait path used by the task join API.
#[app_main_bsp]
fn main() {
    let domain = task::current_domain().expect("the BSP has no current domain");
    let gate = Arc::new(task::Semaphore::new(0, 1));

    let target_gate = Arc::clone(&gate);
    let (target, mut target_handle) = domain
        .spawn_joinable(move || {
            target_gate
                .acquire()
                .expect("the target could not wait for its release");
        })
        .expect("could not create the target task");

    let join_target = Arc::clone(&target);
    let (_, mut joiner_handle) = domain
        .spawn_joinable(move || {
            join_target.join().expect("joining the target failed");
        })
        .expect("could not create the joiner task");

    // Let the target block on the gate and let the joiner register with the target.
    task::yield_now();
    gate.release().expect("could not release the target task");

    joiner_handle.join().expect("the joiner did not finish");
    target_handle.join().expect("the target did not finish");
    log::info!("Task completion and join example completed");
}
