#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! IRQ and preemption guards restore the state they observed on entry.

use ecraos::{app_main_ap, app_main_bsp, mp, reexport::exarch, task};
use exspin::{NoPreemptIrqSave, RwLockNoIrq, SpinNoIrq};

/// Checks guard nesting and non-LIFO release on the current CPU.
fn check() {
    assert!(exarch::trap::local_enabled());
    for initially_enabled in [false, true] {
        if !initially_enabled {
            exarch::trap::disable_local();
        }
        let spin = SpinNoIrq::new(1);
        let read_write = RwLockNoIrq::new(2);
        let other = RwLockNoIrq::new(3);
        let execution = NoPreemptIrqSave::new();
        let first = spin.lock();
        let second = read_write.read();
        let third = other.write();

        assert!(!exarch::trap::local_enabled());
        assert!(!task::can_schedule_now());
        drop(execution);
        drop(first);
        drop(second);
        assert!(!exarch::trap::local_enabled());
        assert!(other.try_read().is_none());
        assert!(other.try_write().is_none());
        drop(third);

        assert_eq!(exarch::trap::local_enabled(), initially_enabled);
        if !initially_enabled {
            exarch::trap::enable_local();
        }
        assert!(task::can_schedule_now());
    }
    log::info!(
        "IRQ and preemption guards passed on CPU {}",
        mp::current_cpu_id()
    );
}

/// Runs the guard example on the BSP.
#[app_main_bsp]
fn main() {
    check();
}

/// Runs the guard example on each AP.
#[app_main_ap]
fn ap_main() {
    check();
}
