# Exclusive scheduler example

Run it with:

    cargo xtask qemu --crate smoke-apps/task-exclusive

The application enters a Domain with ExclusiveScheduler. The task that enters the Domain owns the
CPU reservation, including while it sleeps. A second task pinned to that CPU is rejected until the
owner leaves the Domain.

This is useful for a one-task-per-CPU workload such as a dedicated service loop.
