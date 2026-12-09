//! Address-range wrappers that define the ordering keys for internal indexes.

use core::{cmp::Ordering, ops::Deref};

use memory_addr::{AddrRange, AddrRangeBounds, MemoryAddr};

/// An address range ordered by its size.
///
/// This wrapper lets the free-range size index search for the smallest range that satisfies a
/// requested allocation size.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct AddrRangeBySize<M: MemoryAddr>(
    /// The range stored in or compared against the size index.
    pub AddrRange<M>,
);

/// Constructs size-ordered ranges and lookup sentinels.
impl<M: MemoryAddr> AddrRangeBySize<M> {
    /// Wraps a range for storage in the size-ordered free-range index.
    pub const fn new(range: AddrRange<M>) -> Self {
        Self(range)
    }

    /// Creates a lower sentinel for the requested size.
    ///
    /// The sentinel sorts before every valid range of the same size.
    pub fn dummy_lower(size: usize) -> Self {
        // SAFETY: Zero and size are representable addresses for the selected address type.
        unsafe { Self(AddrRange::new_unchecked(0.into(), size.into())) }
    }
}

/// Provides immutable range access through a size-ordered wrapper.
impl<M: MemoryAddr> Deref for AddrRangeBySize<M> {
    /// The wrapped address-range type.
    type Target = AddrRange<M>;

    /// Returns the wrapped range.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Partially orders ranges using their total size ordering.
impl<M: MemoryAddr> PartialOrd for AddrRangeBySize<M> {
    /// Compares ranges by size and then start address.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Orders ranges by size, then start address.
impl<M: MemoryAddr> Ord for AddrRangeBySize<M> {
    /// Compares ranges by size with start address as a deterministic tie-breaker.
    fn cmp(&self, other: &Self) -> Ordering {
        match self.size().cmp(&other.size()) {
            Ordering::Equal => self.0.start.cmp(&other.0.start),
            other => other,
        }
    }
}

/// An address range ordered by its start address.
///
/// This wrapper lets the free-range address index search ranges by their position in the managed
/// address space.
#[derive(Debug, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct AddrRangeByStart<M: MemoryAddr>(
    /// The range stored in or compared against the address index.
    pub AddrRange<M>,
);

/// Constructs start-ordered ranges and lookup sentinels.
impl<M: MemoryAddr> AddrRangeByStart<M> {
    /// Wraps a range for storage in the address-ordered free-range index.
    pub const fn new(range: AddrRange<M>) -> Self {
        Self(range)
    }

    /// Creates a lower sentinel for the given start address.
    ///
    /// The sentinel sorts before every valid range with that start.
    pub fn dummy_lower(addr: M) -> Self {
        // SAFETY: Equal valid addresses define an empty sentinel range.
        unsafe { Self(AddrRange::new_unchecked(addr, addr)) }
    }
}

/// Provides immutable range access through a start-ordered wrapper.
impl<M: MemoryAddr> Deref for AddrRangeByStart<M> {
    /// The wrapped address-range type.
    type Target = AddrRange<M>;

    /// Returns the wrapped range.
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Partially orders ranges using their total start-address ordering.
impl<M: MemoryAddr> PartialOrd for AddrRangeByStart<M> {
    /// Compares ranges by start address and then end address.
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Orders ranges by start address, then end address.
impl<M: MemoryAddr> Ord for AddrRangeByStart<M> {
    /// Compares ranges to support address lookup and deterministic boundary ordering.
    fn cmp(&self, other: &Self) -> Ordering {
        match self.0.start.cmp(&other.0.start) {
            Ordering::Equal => self.0.end.cmp(&other.0.end),
            other => other,
        }
    }
}
