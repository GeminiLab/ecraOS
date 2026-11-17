# B1-deadline

为下面的小模块补充模块和函数文档。仅改注释，返回完整源码。

## Source

Extracted from ecraos/src/timer/deadline.rs, without documentation or tests.



```rust

pub(super) const fn select_next_deadline(
    now_ns: u64,
    scheduled_ns: u64,
    interval_ns: u64,
) -> (u64, u64) {
    let deadline_ns = if scheduled_ns == 0 || now_ns >= scheduled_ns {
        now_ns.saturating_add(interval_ns)
    } else {
        scheduled_ns
    };
    let following_ns = deadline_ns.saturating_add(interval_ns);
    (deadline_ns, following_ns)
}
```
