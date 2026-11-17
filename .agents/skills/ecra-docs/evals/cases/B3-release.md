# B3-release

为私有延迟释放队列补充维护文档及 unsafe 块的 SAFETY 注释。仅改注释，返回完整源码。

## Source

The StackRelease and ReleaseQueue definitions from ecraos/src/task/stack.rs. Existing docs and safety comments removed.

A release node is allocated with each stack. A final task-reference drop calls push when synchronous reclamation is unavailable. An ordinary task safe point calls drain. The callback releases a vmalloc reservation. Producers and consumers may run concurrently.

```rust
use alloc::boxed::Box;
use core::{ptr, sync::atomic::{AtomicPtr, Ordering}};
use memory_addr::VirtAddr;

struct StackRelease {
    address: VirtAddr,
    next: *mut StackRelease,
}

struct ReleaseQueue {
    head: AtomicPtr<StackRelease>,
}

impl ReleaseQueue {
    const fn new() -> Self {
        Self {
            head: AtomicPtr::new(ptr::null_mut()),
        }
    }

    fn push(&self, node: Box<StackRelease>) {
        let node = Box::into_raw(node);
        let mut head = self.head.load(Ordering::Relaxed);
        loop {
            unsafe {
                (*node).next = head;
            }
            match self
                .head
                .compare_exchange_weak(head, node, Ordering::Release, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(observed) => head = observed,
            }
        }
    }

    fn drain(&self, mut release: impl FnMut(VirtAddr)) {
        let mut next = self.head.swap(ptr::null_mut(), Ordering::AcqRel);
        while !next.is_null() {
            let node = unsafe { Box::from_raw(next) };
            next = node.next;
            release(node.address);
        }
    }
}
```
