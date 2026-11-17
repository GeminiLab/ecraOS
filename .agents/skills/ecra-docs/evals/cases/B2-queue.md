# B2-queue

补充这个队列接口的文档，包括模块、类型和方法。保留实现，仅改注释，返回完整源码。

## Source

Lifecycle subset of ecraos/src/task/queue.rs. Other query and placement methods omitted.

`DomainId` is a copyable domain identifier with equality. The excerpt is embedded in its existing module. No external locking contract is supplied.

```rust

use alloc::collections::VecDeque;

use super::DomainId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueState {
    Active(DomainId),
    Draining(DomainId),
    Inactive,
}

pub struct PhysicalQueue<T> {
    state: QueueState,
    entries: VecDeque<T>,
}

impl<T> PhysicalQueue<T> {
    pub const fn new() -> Self {
        Self {
            state: QueueState::Inactive,
            entries: VecDeque::new(),
        }
    }

    pub const fn state(&self) -> QueueState {
        self.state
    }

    pub fn activate(&mut self, domain: DomainId) -> Result<(), QueueStateError> {
        if self.state != QueueState::Inactive || !self.entries.is_empty() {
            return Err(QueueStateError::NotInactive);
        }
        self.state = QueueState::Active(domain);
        Ok(())
    }

    pub fn begin_drain(&mut self, domain: DomainId) -> Result<(), QueueStateError> {
        if self.state != QueueState::Active(domain) {
            return Err(QueueStateError::WrongDomain);
        }
        self.state = QueueState::Draining(domain);
        Ok(())
    }

    pub fn finish_drain(&mut self, domain: DomainId) -> Result<(), QueueStateError> {
        if self.state != QueueState::Draining(domain) {
            return Err(QueueStateError::WrongDomain);
        }
        if !self.entries.is_empty() {
            return Err(QueueStateError::NotEmpty);
        }
        self.state = QueueState::Inactive;
        Ok(())
    }

    pub fn push(&mut self, domain: DomainId, entry: T) -> Result<(), QueueStateError> {
        if self.state != QueueState::Active(domain) {
            return Err(QueueStateError::WrongDomain);
        }
        self.entries.push_back(entry);
        Ok(())
    }

    pub fn drain_fifo(&mut self, domain: DomainId) -> Result<VecDeque<T>, QueueStateError> {
        if self.state != QueueState::Draining(domain) {
            return Err(QueueStateError::WrongDomain);
        }
        Ok(core::mem::take(&mut self.entries))
    }

}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueStateError {
    NotInactive,
    WrongDomain,
    NotEmpty,
    AllocationFailed,
}
```
