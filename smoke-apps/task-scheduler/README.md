# Custom task scheduler example

Run it with:

    cargo xtask qemu --crate smoke-apps/task-scheduler

The application creates a cooperative scheduling Domain with a small Scheduler implementation.
The example Scheduler delegates runnable-task placement and selection to FifoScheduler. Two tasks
run in that Domain, and the application joins both before returning to the original Domain.

This is the entry point to study when an application needs its own scheduler. The important parts
are the Scheduler implementation, create_task_data, enqueue, and schedule. The example keeps the
scheduler policy in the built-in FIFO so the custom code stays focused on connecting an
application-provided Scheduler to a Domain.
