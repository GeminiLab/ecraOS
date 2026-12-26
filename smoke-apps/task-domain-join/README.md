# Join across scheduling Domains

Run it with:

    cargo xtask qemu --crate smoke-apps/task-domain-join

The application creates a target task in one Domain and a joiner task in another. The joiner
blocks while its Domain has no attached CPU. The target then exits in its own Domain and wakes the
joiner; the application attaches a CPU to the joiner Domain again so it can finish.

This example shows that a task completion wake belongs to the waiting task even when the waiting
Domain is temporarily inactive.
