# Remote TLB shootdown example

Run it with multiple CPUs:

    cargo xtask qemu --crate smoke-apps/tlb-shootdown --cpus 4

Each AP publishes a reader task in a Domain owned by that CPU. The BSP first asks every reader to
observe two mapped values, then replaces the first page and performs a page TLB shootdown. After
the shootdown completes, the readers observe the new first-page value and acknowledge the second
command before the mapping is released.

The command handshakes make the order visible: readers must observe the old mapping before the
replacement and the new mapping after the shootdown. A single-CPU run reports that the example was
skipped because it has no remote reader.
