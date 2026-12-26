# Condition-variable notification example

Run it with:

    cargo xtask qemu --crate smoke-apps/task-condvar

The application starts a waiter that checks a predicate while holding a Mutex. A notifier updates
the predicate and calls notify_one; the waiter wakes, checks the new state, and exits. The BSP
joins both tasks.

The loop around the predicate is intentional. A condition variable reports that a waiter may run;
the waiter still decides whether the condition it needs is true.
