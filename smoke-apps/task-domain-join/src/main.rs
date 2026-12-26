#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! A task joins a task in another scheduling Domain.

extern crate alloc;

use alloc::sync::Arc;

use ecraos::{app_main_bsp, task};

/// Completes a join while the joiner's Domain is temporarily without a CPU.
#[app_main_bsp]
fn main() {
    let original = task::current_domain().expect("the BSP has no current domain");
    let join_domain =
        task::create_domain(task::DomainPolicy::Cooperative).expect("could not create join Domain");
    let target_domain = task::create_domain(task::DomainPolicy::Cooperative)
        .expect("could not create target Domain");
    let join_domain_id = join_domain.id();
    let target_domain_id = target_domain.id();

    let (target, mut target_handle) = target_domain
        .spawn_joinable(|| {})
        .expect("could not create target task");
    let target_for_joiner = Arc::clone(&target);
    let (_, mut joiner_handle) = join_domain
        .spawn_joinable(move || {
            target_for_joiner.join().expect("cross-Domain join failed");
        })
        .expect("could not create joiner task");

    task::switch_current_to(&join_domain).expect("could not enter joiner Domain");
    task::yield_now();

    task::switch_current_to(&target_domain).expect("could not enter target Domain");
    task::yield_now();
    target_handle.join().expect("target task did not finish");

    task::switch_current_to(&join_domain).expect("could not return to joiner Domain");
    joiner_handle.join().expect("joiner task did not finish");

    task::switch_current_to(&original).expect("could not restore the original Domain");
    drop((join_domain, target_domain));
    task::destroy_domain(join_domain_id).expect("join Domain could not be destroyed");
    task::destroy_domain(target_domain_id).expect("target Domain could not be destroyed");
    log::info!("Cross-Domain join example completed");
}
