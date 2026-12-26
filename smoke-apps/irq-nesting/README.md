# IRQ and preemption guard example

Run it with:

    cargo xtask qemu --crate smoke-apps/irq-nesting --cpus 1,4

Each CPU enters a stack of IRQ and preemption guards, releases the guards in a different order,
and checks that the original IRQ and scheduling state is restored. The example covers the small
scope where a task uses non-sleeping locks while local interrupts are disabled.
