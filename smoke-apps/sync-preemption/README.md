# Timer preemption example

Run it with:

    cargo xtask qemu --crate smoke-apps/sync-preemption

The application creates a preemptive Domain with a ten millisecond time slice. Two tasks run on
the boot CPU and take turns through a shared counter. Neither task calls yield or waits for a
resource, so progress requires timer driven preemption.

The example is intentionally small: the Domain policy, the task creation, and the observable
alternation are the parts to read when learning how to enable preemptive scheduling.
