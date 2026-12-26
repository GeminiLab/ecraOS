#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! Sends one exact-target IPI and waits for the remote handler to acknowledge it.

use core::time::Duration;

use ecraos::{app_main_bsp, foundation_test as test, mp};

/// Delivers a Test IPI to one other ready CPU.
#[app_main_bsp]
fn main() {
    let current = mp::current_cpu_id();
    let Some(target) = test::ready_cpus().into_iter().find(|&cpu| cpu != current) else {
        log::info!("IPI example skipped: no remote CPU is available");
        return;
    };

    let before = test::counters(target).0;
    let generation = test::test_roundtrip(target, Duration::from_millis(500))
        .expect("the remote CPU did not acknowledge the IPI");
    let after = test::counters(target);

    assert_eq!(after.0, before + 1);
    assert_eq!(after.2, generation);
    log::info!("IPI delivered to logical CPU {target}, generation {generation}");
}
