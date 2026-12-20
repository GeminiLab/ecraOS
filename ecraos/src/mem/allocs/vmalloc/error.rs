//! Errors reported by vmalloc reservation and mapping operations.

use memory_addr::MemoryAddr;
use memory_range_set::TryInsertError;

/// Failure to allocate, register, map, unmap or deallocate a reservation.
#[derive(Debug, thiserror::Error)]
pub enum VMAllocError {
    /// The frame allocator and mapper disagree on the page size or specify an invalid shift.
    #[error("incompatible page sizes")]
    InvalidPageSize,
    /// Another update is in progress and local interrupts are disabled, so waiting is unsafe.
    #[error("vmalloc update in progress")]
    UpdateBusy,
    /// An overlapping reservation.
    ///
    /// Existing reservations are unchanged.
    #[error("overlapping reservation")]
    Overlap,
    /// A reservation outside the allocator limit.
    #[error("outside the allocator limit")]
    OutOfRange,
    /// No virtual range large enough for the usable pages and their guards.
    #[error("no free virtual range")]
    NoFreeRange,
    /// No unused allocator or reservation identifier remains.
    #[error("allocator or reservation identifiers exhausted")]
    IdExhausted,
    /// An address not aligned to the active base page size.
    #[error("unaligned range")]
    RangeNotAligned,
    /// An empty or reversed range.
    #[error("empty or reversed range")]
    EmptyRange,
    /// A subrange outside the usable range of its reservation.
    #[error("outside usable range")]
    OutOfOuterRange,
    /// A mapped page in a mapping request, or a page with a pending change.
    #[error("page already mapped or pending")]
    AlreadyMapped,
    /// Failure to allocate frames or temporary metadata before changing page tables.
    #[error("allocation failed")]
    AllocationError,
    /// The mapper declined the update before changing any mappings.
    #[error("mapping update rejected")]
    MappingRejected,
    /// Mappings may have changed. The allocator quarantined the reservation and kept its backing.
    #[error("mapping update incomplete")]
    MappingIncomplete,
    /// The number of virtual pages and backing frames differs.
    #[error("mapping sizes differ")]
    RangeSizeMismatch,
    /// The receiving allocator has no reservation with this ID.
    #[error("no such reservation")]
    NotAllocated,
    /// The ID exists, but the issuing allocator or a cached range does not match the record.
    #[error("token does not match the reservation")]
    InvalidToken,
    /// The kernel's [`VMAllocator`](super::VMAllocator) has not been initialized.
    #[error("vmalloc is not initialized")]
    NotInitialized,
    /// The physical allocator rejected deallocation of an owned frame.
    #[error("physical deallocation failed")]
    DeallocationError,
    /// A reservation quarantined by an earlier update.
    #[error("quarantined reservation")]
    Quarantined,
}

/// Conversion of range insertion errors to vmalloc reservation errors.
impl<A: MemoryAddr, P> From<TryInsertError<A, P>> for VMAllocError {
    /// Converts the insertion failure, discarding its payload.
    fn from(error: TryInsertError<A, P>) -> Self {
        match error {
            TryInsertError::Overlap { .. } => Self::Overlap,
            TryInsertError::OutOfLimit { .. } => Self::OutOfRange,
            TryInsertError::Empty { .. } => Self::EmptyRange,
            TryInsertError::IdExhausted { .. } => Self::IdExhausted,
        }
    }
}
