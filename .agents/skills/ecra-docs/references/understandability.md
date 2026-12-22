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

## Do not focus on one scenario only

```rust
// Not good:
/// A wake changes a waiting state to Runnable exactly once.
struct TaskLifecycle {
   // fields here
}

// Good:
/// The lifecycle state of a [`Task`], expected to be protected by a lock.
struct TaskLifecycle {
   // fields here
}
```
