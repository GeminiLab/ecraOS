#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! Deterministic synchronization handoff regressions.

extern crate alloc;

use ecraos::app_main_bsp;

mod regressions;

/// Runs the forced synchronization interleavings.
#[app_main_bsp]
fn main() {
    regressions::check();
    log::info!("Synchronization regression suite completed");
}
