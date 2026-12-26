#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! One task waits for a state change and another task announces it.

extern crate alloc;

use alloc::sync::Arc;

use ecraos::{app_main_bsp, task};

/// Waits for a predicate protected by a Mutex and Condvar.
#[app_main_bsp]
fn main() {
    let state = Arc::new((task::Mutex::new(false), task::Condvar::new()));

    let waiter_state = Arc::clone(&state);
    let mut waiter = task::spawn(move || {
        let (lock, changed) = &*waiter_state;
        let mut value = lock.lock().expect("waiter could not lock state");
        while !*value {
            value = changed.wait(value).expect("waiter could not sleep");
        }
    });

    let notifier_state = Arc::clone(&state);
    let mut notifier = task::spawn(move || {
        let (lock, changed) = &*notifier_state;
        *lock.lock().expect("notifier could not lock state") = true;
        changed.notify_one();
    });

    waiter.join().expect("condition-variable waiter failed");
    notifier.join().expect("condition-variable notifier failed");
    log::info!("Condition-variable example completed");
}
