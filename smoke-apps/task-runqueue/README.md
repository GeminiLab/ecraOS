# Per-CPU run queue example

Run it with:

    cargo xtask qemu --crate smoke-apps/task-runqueue

The application uses the built-in PerCpuFifoScheduler. It queues work, leaves the Domain with no
attached CPU, adds another task while the Domain is inactive, and then attaches the BSP again.
The queued tasks run in FIFO order after the Domain becomes active; work is retained while no CPU
is attached.
