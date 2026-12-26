# Task completion and join example

Run it with:

    cargo xtask qemu --crate smoke-apps/task-wait

The application creates a target task and a joiner task. The target waits on a semaphore, while
the joiner calls TaskRef::join. After the BSP releases the target, the target exits and the
completion wake lets the joiner continue. The BSP then joins both handles before returning.

The example focuses on one common use of a task wait queue. It shows how a task reference is used
inside a worker and how a JoinHandle is used by the creator to observe completion.
