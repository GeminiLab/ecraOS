//! Page-table changes and synchronization for [`VMAllocator`](super::VMAllocator).

use expt::opaque::PageTableAction;
use memory_addr::VirtAddr;

use super::VMAllocError;

/// Failure of a [`MappingBatch::apply`] call, classified by its effect on the page table.
#[derive(Debug, thiserror::Error)]
pub enum MappingBatchError {
    /// No action took effect and no invalidation is pending. The allocator can roll back.
    #[error("mapping batch rejected")]
    Rejected,
    /// An action may have taken effect, even if an earlier part of the batch completed.
    /// The allocator must quarantine the reservation and retain all backing.
    #[error("mapping batch incomplete")]
    Incomplete,
}

/// The page table and synchronization policy for one [`VMAllocator`](super::VMAllocator).
///
/// Each allocator owns a mapper. A mapper may borrow an address space or manage its own. It
/// must coordinate with other users of that page table and leave the reservation records to
/// the allocator.
pub trait Mapper {
    /// Returns the base page shift, which must stay constant and match the frame allocator.
    fn page_size_shift(&self) -> usize;

    /// Starts a batch before the allocator takes its update lock or changes any reservation.
    ///
    /// Return [`VMAllocError::MappingRejected`] if the batch cannot start. Leave the address
    /// space untouched. Check action-specific requirements in [`MappingBatch::apply`].
    /// The batch stays alive through publication or quarantine and may be dropped unused if
    /// validation or frame allocation fails, or if there are no mappings to remove.
    fn begin(&self) -> Result<impl MappingBatch + '_, VMAllocError>;
}

/// One batch of page-table changes and the invalidations needed to complete them.
///
/// The allocator holds its update lock but no reservation lock during these calls. Address
/// queries may run concurrently. Neither method may start another update on the same allocator.
pub trait MappingBatch {
    /// Applies maps and unmaps in order and completes the required invalidations.
    ///
    /// Each action covers one aligned base page in the same reservation. A batch may mix
    /// actions. To replace a mapping, unmap the old frame before mapping the new one at that
    /// address. The mapper must complete any required invalidation between those actions.
    /// The caller keeps both frames alive and prevents access until the entire batch succeeds.
    ///
    /// Called at most once. Return [`MappingBatchError::Rejected`] only if the entire batch
    /// left the page table untouched. Otherwise return [`MappingBatchError::Incomplete`] on
    /// failure. The allocator then calls [`Self::quarantine`] before dropping the batch.
    fn apply(
        &mut self,
        actions: impl Iterator<Item = PageTableAction<VirtAddr>>,
    ) -> Result<(), MappingBatchError>;

    /// Finishes any outstanding work after an error has made the reservation unusable.
    ///
    /// `registered` indicates that preexisting mappings may span other reservations. The mapper
    /// must still complete invalidations affecting those neighbors. The default is suitable for
    /// mappers with no outstanding work on failure.
    fn quarantine(&mut self, registered: bool) {
        let _ = registered;
    }
}
