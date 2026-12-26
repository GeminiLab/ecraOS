#![doc = include_str!("../README.md")]
#![no_std]
#![no_main]

//! Remote CPUs observe a replaced page after a TLB shootdown.

extern crate alloc;

use alloc::vec::Vec;
use core::{
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
    time::Duration,
};

use ecraos::{app_main_ap, app_main_bsp, foundation_test as test, mp, reexport::exarch, task};

/// The one-CPU Domains used to place readers on remote CPUs.
static DOMAINS: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// The command visible to every remote reader.
static COMMAND: AtomicUsize = AtomicUsize::new(0);

/// The command completed by each remote reader.
static OBSERVED: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

/// Waits for every selected reader to acknowledge one command.
fn wait_for_readers(targets: &[mp::LogicalCpuId], command: usize) {
    let deadline = exarch::time::monotonic_time() + Duration::from_secs(2);
    while !targets
        .iter()
        .all(|&cpu| OBSERVED[cpu.into_repr()].load(Ordering::Acquire) == command)
    {
        assert!(
            exarch::time::monotonic_time() < deadline,
            "remote readers did not acknowledge command {command}"
        );
        core::hint::spin_loop();
    }
}

/// Publishes one command and waits for all remote readers to process it.
fn command(targets: &[mp::LogicalCpuId], value: usize) {
    COMMAND.store(value, Ordering::Release);
    wait_for_readers(targets, value);
}

/// Keeps an AP busy while its Domain schedules the reader task.
#[app_main_ap]
fn remote_main() {
    let cpu = mp::current_cpu_id();
    let domain = task::create_domain(task::DomainPolicy::Preemptive {
        time_slice: Duration::from_secs(5),
    })
    .expect("could not create the remote Domain");
    task::switch_current_to(&domain).expect("could not enter the remote Domain");
    DOMAINS[cpu.into_repr()].store(domain.id().into_repr(), Ordering::Release);
    loop {
        core::hint::spin_loop();
    }
}

/// Replaces one shared page and observes the new value on every remote CPU.
#[app_main_bsp]
fn main() {
    let current = mp::current_cpu_id();
    let cpus = test::ready_cpus();
    let targets = cpus
        .into_iter()
        .filter(|&cpu| cpu != current)
        .collect::<Vec<_>>();
    if targets.is_empty() {
        log::info!("TLB shootdown example skipped: no remote CPU is available");
        return;
    }

    let token = test::allocate_shared(&[0x11, 0x22]).expect("could not map shared pages");
    let range = token.range();
    let size = test::page_size();
    let mut readers = Vec::new();

    for &cpu in &targets {
        wait_for_domain(cpu);
        let domain = task::lookup_domain(task::DomainId::new(
            DOMAINS[cpu.into_repr()].load(Ordering::Acquire),
        ))
        .expect("remote Domain disappeared");
        let reader = domain
            .spawn(move || {
                let mut seen = 0;
                loop {
                    let command = COMMAND.load(Ordering::Acquire);
                    if command == 0 || command == seen {
                        core::hint::spin_loop();
                        continue;
                    }

                    let expected = match command {
                        1 => [0x11, 0x22],
                        2 => [0x33, 0x22],
                        _ => break,
                    };
                    for (index, value) in expected.into_iter().enumerate() {
                        // SAFETY: The BSP keeps the mapping alive until every reader acknowledges
                        // command 2, and the shootdown completes before command 2 is published.
                        let observed = unsafe {
                            (range.start + index * size)
                                .as_ptr_of::<u64>()
                                .read_volatile()
                        };
                        assert_eq!(observed, value, "unexpected shared value on CPU {cpu}");
                    }
                    seen = command;
                    OBSERVED[cpu.into_repr()].store(command, Ordering::Release);
                    if command == 2 {
                        break;
                    }
                }
            })
            .expect("could not create remote reader");
        readers.push(reader);
    }

    command(&targets, 1);
    let generation = test::replace_shared(
        token,
        test::page_range(range.start),
        &[0x33],
        test::TlbFlushes::None + test::TlbFlush::Page(range.start),
    )
    .expect("could not replace the shared page");
    command(&targets, 2);
    test::assert_tlb_completed(&targets, generation);

    for reader in readers {
        reader.join().expect("remote reader did not finish");
    }
    test::deallocate_shared(token).expect("could not release the shared mapping");
    log::info!("TLB shootdown example completed at generation {generation}");
}

/// Waits until an AP has published the Domain used by its reader.
fn wait_for_domain(cpu: mp::LogicalCpuId) {
    let deadline = exarch::time::monotonic_time() + Duration::from_secs(2);
    while DOMAINS[cpu.into_repr()].load(Ordering::Acquire) == 0 {
        assert!(
            exarch::time::monotonic_time() < deadline,
            "remote CPU {cpu} did not publish its Domain"
        );
        core::hint::spin_loop();
    }
}
