# Priority scheduler example

Run it with:

    cargo xtask qemu --crate smoke-apps/task-priority

The application assigns a larger priority to two workers than to an older low-priority task. The
workers run in FIFO order among themselves, and one worker yields so the example also shows that a
task can voluntarily give the next turn to an equal-priority peer. The low-priority task runs only
after both higher-priority workers have finished.
