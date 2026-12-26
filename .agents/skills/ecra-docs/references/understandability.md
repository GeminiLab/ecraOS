# Examples about understandability standard

You **MUST** only use this file as a **non-exhaustive list of examples**, and **MUST NOT** use it as a **comprehensive list of rules**.

For a documentation to be checked, passing all examples here **DOES NOT** means it passes the understandability check.

## Describe "what it is"/"what it represents", not "what it contains"

```rust
// BAD:
/// Execution state and owned resources for one kernel task.
pub struct Task {
    // fields here
}

// GOOD:
/// A kernel task.
pub struct Task {
    // fields here
}
```

## Describe "what it is"/"what it represents", not "who uses it now"

```rust
// BAD:
mod run_queue {
    //! FIFO storage for schedulers that open and drain CPU-local queues.
}

// GOOD:
mod run_queue {
    //! FIFO task queue with inactive/draining status flag.
}
```

## Do not focus on one scenario only

```rust
// BAD:
/// A wake changes a waiting state to Runnable exactly once.
struct TaskLifecycle {
   // fields here
}

// GOOD:
/// The lifecycle state of a [`Task`], expected to be protected by a lock.
struct TaskLifecycle {
   // fields here
}
```

## Do not add non-related and distractive information

```rust
// BAD:
impl Task {
    /// Creates a join handle for this task's completion state.
    ///
    /// The returned handle does not retain the task stack after task exit.
    pub(crate) fn join_handle(self: &Arc<Self>) -> JoinHandle {
        // Function body
    }
}

// Good:
impl Task {
    /// Creates a join handle for this task's completion state.
    ///
    /// The returned handle can only be used once. Use `join` directly or create a separate handle
    /// every time if you really need to join a task multiple times.
    pub(crate) fn join_handle(self: &Arc<Self>) -> JoinHandle {
        // Function body
    }
}
```
