# Exact-target IPI example

Run it with at least two CPUs:

    cargo xtask qemu --crate smoke-apps/ipi --cpus 4

The BSP selects one other ready CPU, sends one Test IPI to that exact target, and waits for the
target's acknowledgement. The per-CPU counter and generation are the only results checked. A
single-CPU run reports that the example was skipped because there is no remote target.
