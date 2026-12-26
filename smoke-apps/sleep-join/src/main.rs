#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

use core::sync::atomic::{AtomicUsize, Ordering};

use ecraos::{app_main_ap, app_main_bsp, mp::current_cpu_id, reexport::exarch, task};
use log::info;

/// Runs the per-CPU task sleep and join smoke workload.
///
/// Four tasks sleep for one second four times. A fifth task joins all four workers before the
/// application hook returns to the kernel's BSP or AP terminal path.
fn run_sleep_join_smoke(is_bsp: bool) {
    /// Number of sleeping workers on this CPU.
    const WORKER_COUNT: usize = 4;
    /// Number of times each worker sleeps and resumes.
    const SLEEP_ROUNDS: usize = 4;
    /// Count of APs that have finished the sleep and join smoke.
    static AP_FINISHED_COUNT: AtomicUsize = AtomicUsize::new(0);

    let workers: [task::JoinHandle; WORKER_COUNT] = core::array::from_fn(|worker_index| {
        task::spawn(move || {
            for round in 1..=SLEEP_ROUNDS {
                task::sleep(exarch::time::Duration::from_secs(1)).expect("worker sleep failed");
                info!(
                    "Sleep task {worker_index} on CPU {} completed round {round}/{SLEEP_ROUNDS}",
                    current_cpu_id()
                );
            }
        })
    });

    let mut joiner = task::spawn(move || {
        for (worker_index, mut worker) in workers.into_iter().enumerate() {
            worker.join().expect("sleeping worker join failed");
            info!(
                "Join task on CPU {} joined sleep task {worker_index}/{WORKER_COUNT}",
                current_cpu_id()
            );
        }
        info!(
            "Join task on CPU {} joined all {WORKER_COUNT} sleep tasks",
            current_cpu_id()
        );
    });

    joiner.join().expect("worker joiner did not finish");

    if is_bsp {
        let ap_count = ecraos::mp::cpu_count() - 1;

        while AP_FINISHED_COUNT.load(Ordering::Acquire) < ap_count {
            task::sleep(exarch::time::Duration::from_millis(100)).expect("bsp sleep failed");
        }

        info!("All AP done, BSP exiting...");
    } else {
        AP_FINISHED_COUNT.fetch_add(1, Ordering::Release);
    }
}

/// Runs the sleep and join smoke from the BSP application hook.
#[app_main_bsp]
fn main() {
    run_sleep_join_smoke(true);
}

/// Runs the sleep and join smoke from each AP application hook.
#[app_main_ap]
fn ap_main() {
    run_sleep_join_smoke(false);
}
