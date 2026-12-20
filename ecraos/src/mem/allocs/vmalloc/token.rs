//! The token type for vmalloc reservations.

use memory_addr::VirtAddrRange;
use memory_range_set::RangeId;

use super::error::VMAllocError;

/// An identifier for a vmalloc reservation.
///
/// This token is returned by allocation functions and can be used to update or deallocate the
/// reservation. Copying or dropping a token does not affect the reservation. A token can be
/// re-created from looking up any address in the reservation. The token becomes stale when the
/// reservation is deallocated, even if the same addresses are subsequently reused.
///
/// IDs are local to the issuing allocator. The module-level mapping functions require tokens
/// from the kernel's [`VMAllocator`](super::VMAllocator). Other allocators reject these tokens
/// even if they issued the same range ID for the same virtual addresses.
///
/// The identifier also caches the reservation's bounds, including its guards, for fast and
/// lock-free boundary reads. The cached bounds are read-only and do not check whether the
/// reservation still exists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VMAllocToken {
    /// The identifier of the issuing allocator.
    allocator_id: usize,
    /// The identifier issued for this reservation.
    id: RangeId,
    /// The entire reservation, including its guards.
    full_range: VirtAddrRange,
    /// The usable range, excluding guards.
    range: VirtAddrRange,
}

/// Access to cached details of a reservation.
impl VMAllocToken {
    /// Creates a new token for a reservation.
    ///
    /// This function is only callable by the allocator itself, and is not part of the public API.
    pub(super) const fn new(
        allocator_id: usize,
        id: RangeId,
        full_range: VirtAddrRange,
        range: VirtAddrRange,
    ) -> Self {
        Self {
            allocator_id,
            id,
            full_range,
            range,
        }
    }

    /// Returns the issuing allocator's identifier.
    pub const fn allocator_id(self) -> usize {
        self.allocator_id
    }

    /// Returns the reservation identifier.
    pub const fn id(self) -> RangeId {
        self.id
    }

    /// Returns the cached bounds of the full reservation, including guards.
    ///
    /// Reading these bounds does not check whether the reservation still exists.
    pub const fn full_range(self) -> VirtAddrRange {
        self.full_range
    }

    /// Returns the cached usable bounds, excluding guards.
    ///
    /// Reading these bounds does not check whether the reservation still exists.
    pub const fn range(self) -> VirtAddrRange {
        self.range
    }

    /// Checks if the token matches the given allocator and bounds.
    pub(super) fn validate(
        self,
        allocator_id: usize,
        full: VirtAddrRange,
        usable: VirtAddrRange,
    ) -> Result<(), VMAllocError> {
        if self.allocator_id != allocator_id || self.full_range != full || self.range != usable {
            return Err(VMAllocError::InvalidToken);
        }
        Ok(())
    }
}
