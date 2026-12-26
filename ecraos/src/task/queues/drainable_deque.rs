//! Deques that can be closed for batch transfer.

use alloc::collections::VecDeque;

/// The state that determines which operations a [`DrainableDeque`] accepts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Default)]
pub enum DrainableDequeState {
    /// Open to insertion and individual removal.
    Active,
    /// Closed to insertion and individual removal. Items can be taken as a batch.
    Draining,
    /// Empty and closed to insertion and removal until activation.
    #[default]
    Inactive,
}

/// A deque that can be closed to transfer all its items as a batch.
///
/// # States and transitions
///
/// A deque is in one of three states:
///
/// - [`Active`](DrainableDequeState::Active): Items can be [pushed](Self::push_back) or
///   [appended in a batch](Self::append) at the back. Items can be removed from the
///   [front](Self::pop_front) or [back](Self::pop_back), including by testing
///   [only the back item](Self::pop_back_if) or by finding the
///   [first match from the front](Self::pop_first).
/// - [`Draining`](DrainableDequeState::Draining): The deque is closed to insertion and individual
///   removal. Its items can only be [taken as a batch](Self::drain).
/// - [`Inactive`](DrainableDequeState::Inactive): The deque is empty and closed to insertion and
///   removal. It may never have been activated, or it may have already been drained.
///
/// [`new`](Self::new) and [`default`](Self::default) create an empty, inactive deque.
/// [`activate`](Self::activate) makes an inactive deque active.
/// [`begin_draining`](Self::begin_draining) changes an active deque to draining without removing
/// its items. [`drain`](Self::drain) takes all items from a draining deque and makes it inactive,
/// even if it was already empty.
///
/// [`state`](Self::state), [`len`](Self::len), [`is_empty`](Self::is_empty), and
/// [`try_reserve`](Self::try_reserve) are available in every state.
///
/// # Synchronization
///
/// The deque has no internal synchronization. The caller must handle synchronization if the deque
/// may be shared by multiple contexts.
pub struct DrainableDeque<T> {
    /// The current deque state.
    state: DrainableDequeState,
    /// Items in front-to-back order.
    items: VecDeque<T>,
}

/// Basic deque operations.
impl<T> DrainableDeque<T> {
    /// Creates an empty deque that is in the inactive state.
    pub const fn new() -> Self {
        Self {
            state: DrainableDequeState::Inactive,
            items: VecDeque::new(),
        }
    }

    /// Pushes an item to the back of an active deque or returns it on failure.
    pub fn push_back(&mut self, item: T) -> Result<(), (DrainableDequeError, T)> {
        if let Err(error) = self.reserve_if_active(1) {
            return Err((error, item));
        }
        self.items.push_back(item);
        Ok(())
    }

    /// Appends a batch to the back of an active deque, preserving its order.
    ///
    /// On failure, returns the entire batch in its original order.
    pub fn append(
        &mut self,
        mut items: VecDeque<T>,
    ) -> Result<(), (DrainableDequeError, VecDeque<T>)> {
        if let Err(error) = self.reserve_if_active(items.len()) {
            return Err((error, items));
        }
        self.items.append(&mut items);
        Ok(())
    }

    /// Checks whether the deque is active and then reserves capacity.
    fn reserve_if_active(&mut self, additional: usize) -> Result<(), DrainableDequeError> {
        if self.state != DrainableDequeState::Active {
            return Err(DrainableDequeError::NotActive);
        }
        self.try_reserve(additional)
    }

    /// Returns whether the deque is empty.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Returns the number of items in the deque.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Reserves capacity for additional items without changing the deque state.
    pub fn try_reserve(&mut self, additional: usize) -> Result<(), DrainableDequeError> {
        self.items
            .try_reserve(additional)
            .map_err(|_| DrainableDequeError::AllocationFailed)
    }

    /// Pops the front item of an active deque, or returns `Ok(None)` if empty.
    pub fn pop_front(&mut self) -> Result<Option<T>, DrainableDequeError> {
        if self.state != DrainableDequeState::Active {
            return Err(DrainableDequeError::NotActive);
        }
        Ok(self.items.pop_front())
    }

    /// Pops the back item of an active deque, or returns `Ok(None)` if empty.
    pub fn pop_back(&mut self) -> Result<Option<T>, DrainableDequeError> {
        self.pop_back_if(|_| true)
    }

    /// Pops the back item of an active deque if it satisfies the predicate.
    ///
    /// Tests only the back item. Returns `Ok(None)` if the deque is empty or it does not match.
    pub fn pop_back_if(
        &mut self,
        pred: impl FnOnce(&T) -> bool,
    ) -> Result<Option<T>, DrainableDequeError> {
        if self.state != DrainableDequeState::Active {
            return Err(DrainableDequeError::NotActive);
        }
        if self.items.back().is_some_and(pred) {
            Ok(self.items.pop_back())
        } else {
            Ok(None)
        }
    }

    /// Removes the first matching item in an active deque, searching from the front.
    ///
    /// The remaining items retain their order. Returns `Ok(None)` if no item matches.
    pub fn pop_first(
        &mut self,
        matches: impl FnMut(&T) -> bool,
    ) -> Result<Option<T>, DrainableDequeError> {
        if self.state != DrainableDequeState::Active {
            return Err(DrainableDequeError::NotActive);
        }
        let index = self.items.iter().position(matches);
        Ok(index.and_then(|index| self.items.remove(index)))
    }
}

/// State transition and draining operations.
impl<T> DrainableDeque<T> {
    /// Returns the current deque state.
    pub const fn state(&self) -> DrainableDequeState {
        self.state
    }

    /// Activates an inactive deque for future insertion and removal operations.
    pub fn activate(&mut self) -> Result<(), DrainableDequeError> {
        if self.state != DrainableDequeState::Inactive {
            return Err(DrainableDequeError::NotInactive);
        }

        debug_assert!(self.items.is_empty());

        self.state = DrainableDequeState::Active;
        Ok(())
    }

    /// Changes an active deque to draining without removing any items.
    pub fn begin_draining(&mut self) -> Result<(), DrainableDequeError> {
        if self.state != DrainableDequeState::Active {
            return Err(DrainableDequeError::NotActive);
        }
        self.state = DrainableDequeState::Draining;
        Ok(())
    }

    /// Takes all items from a draining deque in front-to-back order and makes it inactive.
    ///
    /// The returned batch takes ownership of the backing storage. An empty deque returns an
    /// empty batch and still becomes inactive.
    pub fn drain(&mut self) -> Result<VecDeque<T>, DrainableDequeError> {
        if self.state != DrainableDequeState::Draining {
            return Err(DrainableDequeError::NotDraining);
        }
        self.state = DrainableDequeState::Inactive;
        Ok(core::mem::take(&mut self.items))
    }
}

/// Default construction of an inactive deque.
impl<T> Default for DrainableDeque<T> {
    /// Creates an empty, inactive deque.
    fn default() -> Self {
        Self::new()
    }
}

/// Reasons a deque cannot perform the requested operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrainableDequeError {
    /// Activation requires an inactive deque.
    NotInactive,
    /// Insertion, individual removal and starting a drain require an active deque.
    NotActive,
    /// Taking the entire deque requires it to be draining.
    NotDraining,
    /// Capacity overflow or a failed allocation prevented reserving space for more items.
    AllocationFailed,
}

#[cfg(test)]
mod tests {
    //! Ownership and ordering across closure, transfer and selection.

    use super::{DrainableDeque, DrainableDequeError, DrainableDequeState};

    /// An item that cannot be cloned when insertion fails.
    #[derive(Debug, PartialEq)]
    struct Entry(
        /// Original position in the batch.
        usize,
    );

    /// Preserves all entries across rejected insertion and a retried batch transfer.
    #[test]
    fn rejected_insertion_returns_ownership() {
        let mut source = DrainableDeque::new();
        let mut destination = DrainableDeque::default();
        assert_eq!(source.state(), DrainableDequeState::Inactive);
        source.activate().unwrap();
        assert_eq!(source.activate(), Err(DrainableDequeError::NotInactive));
        source.push_back(Entry(1)).unwrap();
        source.push_back(Entry(2)).unwrap();
        source.begin_draining().unwrap();
        let (error, last) = source.push_back(Entry(3)).unwrap_err();
        assert_eq!(error, DrainableDequeError::NotActive);
        assert_eq!(source.pop_front(), Err(DrainableDequeError::NotActive));
        assert_eq!(source.pop_back(), Err(DrainableDequeError::NotActive));
        assert_eq!(
            source.pop_first(|_| true),
            Err(DrainableDequeError::NotActive)
        );
        let batch = source.drain().unwrap();
        assert_eq!(source.state(), DrainableDequeState::Inactive);
        assert_eq!(source.drain(), Err(DrainableDequeError::NotDraining));
        let (error, batch) = destination.append(batch).unwrap_err();
        assert_eq!(error, DrainableDequeError::NotActive);
        destination.activate().unwrap();
        destination.push_back(Entry(0)).unwrap();
        destination.append(batch).unwrap();
        destination.push_back(last).unwrap();
        for id in 0..4 {
            assert_eq!(destination.pop_front().unwrap(), Some(Entry(id)));
        }
        assert!(destination.is_empty());
    }

    /// Leaves the active deque usable after a failed reservation and an empty drain.
    #[test]
    fn failed_reservation_leaves_queue_open() {
        let mut deque = DrainableDeque::<usize>::new();
        deque.activate().unwrap();
        assert_eq!(
            deque.try_reserve(usize::MAX),
            Err(DrainableDequeError::AllocationFailed)
        );
        deque.push_back(1).unwrap();
        assert_eq!(deque.pop_front().unwrap(), Some(1));
        deque.begin_draining().unwrap();
        assert!(deque.drain().unwrap().is_empty());
        deque.activate().unwrap();
        assert!(deque.is_empty());
    }

    /// A rejected back removal and a selective removal preserve the order of the remaining items.
    #[test]
    fn selective_removal_preserves_fifo() {
        let mut deque = DrainableDeque::new();
        deque.activate().unwrap();
        for item in 1..=4 {
            deque.push_back(item).unwrap();
        }
        assert_eq!(deque.pop_back_if(|&item| item == 3), Ok(None));
        assert_eq!(deque.pop_first(|&item| item == 2), Ok(Some(2)));
        assert_eq!(deque.pop_back(), Ok(Some(4)));
        assert_eq!(deque.pop_front(), Ok(Some(1)));
        assert_eq!(deque.pop_front(), Ok(Some(3)));
    }
}
