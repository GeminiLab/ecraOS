//! Reservation lookup, token validation and per-page mapping records.

use alloc::{boxed::Box, vec, vec::Vec};
use core::{
    range::Range,
    sync::atomic::{AtomicUsize, Ordering},
};

use expt::pte::MappingFlags;
use memory_addr::{AddrRangeBounds, MemoryAddr, PhysAddr, VirtAddr, VirtAddrRange, pa};
use memory_range_set::{RangeId, RangeSet};

use super::{VMAllocError, VMAllocToken, validation::validate_range};

/// Mapping state of one usable page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageStatus {
    /// An unmapped page that can accept backing.
    NotMapped,
    /// A live mapping backed by an owned frame.
    Owned {
        /// The flags used when the mapping was installed.
        flags: MappingFlags,
    },
    /// A live mapping backed by an external frame.
    External {
        /// The mapping flags supplied when mapping the page or registering the reservation.
        flags: MappingFlags,
    },
    /// A page whose mapping change has not completed.
    Pending,
}

/// Queries of a page's recorded mapping state.
impl PageStatus {
    /// Reports whether metadata describes a live mapping.
    const fn is_mapped(self) -> bool {
        matches!(self, Self::Owned { .. } | Self::External { .. })
    }

    /// Reports whether the recorded backing is owned.
    pub const fn is_owned(self) -> bool {
        matches!(self, Self::Owned { .. })
    }
}

/// Indexed physical backing and mapping states.
///
/// Indices are relative to the usable range.
pub struct PageList {
    /// Frame addresses, retained across mapping changes until completion.
    frames: Box<[PhysAddr]>,
    /// Mapping state at each corresponding frame index.
    statuses: Box<[PageStatus]>,
}

/// Construction and updates of the parallel backing and state arrays.
impl PageList {
    /// Creates an empty page list.
    ///
    /// Physical zero is a placeholder for slots with no backing.
    pub fn new(count: usize) -> Self {
        Self {
            frames: vec![pa!(0); count].into_boxed_slice(),
            statuses: vec![PageStatus::NotMapped; count].into_boxed_slice(),
        }
    }

    /// Records already mapped external frames without allocating another frame array.
    pub fn from_external(frames: Box<[PhysAddr]>, flags: MappingFlags) -> Self {
        let statuses = vec![PageStatus::External { flags }; frames.len()];
        Self {
            frames,
            statuses: statuses.into_boxed_slice(),
        }
    }

    /// Returns a page's retained physical address.
    ///
    /// Callers must separately check whether its status is live.
    fn phys_addr(&self, index: usize) -> PhysAddr {
        self.frames[index]
    }

    /// Records backing and the corresponding mapping state.
    fn mark_mapped(&mut self, index: usize, address: PhysAddr, status: PageStatus) {
        self.frames[index] = address;
        self.statuses[index] = status;
    }

    /// Clears a slot after invalidation completes.
    fn mark_unmapped(&mut self, index: usize) {
        self.frames[index] = pa!(0);
        self.statuses[index] = PageStatus::NotMapped;
    }
}

/// The usable range and mapping records of one reservation.
///
/// Its [`RangeSet`] entry also covers any guard pages.
// TODO: optimize storage for reservations with same mapping flags and consecutive backing frames.
pub struct Reservation {
    /// The range that can be mapped.
    usable_range: VirtAddrRange,
    /// Backing records indexed from the start of the usable range.
    pages: PageList,
    /// Whether this reservation was registered with preexisting mappings, possibly huge pages.
    /// This records its origin. Frame ownership is tracked separately for each usable page.
    registered: bool,
    /// Whether incomplete changes prohibit any further use of the reservation.
    quarantined: bool,
    /// Additional backing retained by a failed diagnostic replacement.
    ///
    /// Both old and newly allocated frames remain occupied if replacement completion fails.
    #[cfg(feature = "foundation-test")]
    retained_backing: Vec<PhysAddr>,
}

/// Construction, validation and lookup within a reservation.
impl Reservation {
    /// Creates a reservation from its usable range and initial page records.
    pub fn new(range: VirtAddrRange, pages: PageList, registered: bool) -> Self {
        Self {
            usable_range: range,
            pages,
            registered,
            quarantined: false,
            #[cfg(feature = "foundation-test")]
            retained_backing: Vec::new(),
        }
    }

    /// Returns the recorded usable bounds of this reservation.
    pub const fn range(&self) -> VirtAddrRange {
        self.usable_range
    }

    /// Reports whether an incomplete mapping change made the reservation unusable.
    #[cfg(feature = "foundation-test")]
    pub const fn is_quarantined(&self) -> bool {
        self.quarantined
    }

    /// Retains replacement frames after diagnostic mapping failure.
    #[cfg(feature = "foundation-test")]
    pub fn retain_replacement(&mut self, backing: Vec<PhysAddr>) {
        assert!(self.quarantined);
        self.retained_backing = backing;
    }

    /// Publishes replacement backing after both invalidations have completed.
    #[cfg(feature = "foundation-test")]
    pub fn complete_replacement(
        &mut self,
        old: &[UnmapPage],
        new: &[PhysAddr],
        flags: MappingFlags,
    ) {
        assert_eq!(old.len(), new.len());
        for (page, &address) in old.iter().zip(new) {
            assert_eq!(self.pages.statuses[page.index], PageStatus::Pending);
            self.pages
                .mark_mapped(page.index, address, PageStatus::Owned { flags });
        }
    }

    /// Returns a retained frame for host-test inspection.
    #[cfg(test)]
    pub fn recorded_frame(&self, index: usize) -> PhysAddr {
        self.pages.phys_addr(index)
    }

    /// Validates a usable subrange and returns its page indices relative to the usable range.
    ///
    /// Rejects quarantined reservations. Use the indices only for this reservation during
    /// the current update.
    pub fn page_index_range(
        &self,
        range: VirtAddrRange,
        size: usize,
    ) -> Result<Range<usize>, VMAllocError> {
        validate_range(range, size)?;
        if self.quarantined {
            return Err(VMAllocError::Quarantined);
        }
        if !self.usable_range.contains_range(range) {
            return Err(VMAllocError::OutOfOuterRange);
        }
        let start = range.start.sub_addr(self.usable_range.start) / size;
        Ok(Range {
            start,
            end: start + range.size() / size,
        })
    }

    /// Checks that every page selected by [`Self::page_index_range`] is unmapped.
    pub fn ensure_unmapped(&self, indices: Range<usize>) -> Result<(), VMAllocError> {
        if self.pages.statuses[indices.start..indices.end]
            .iter()
            .any(|&status| status != PageStatus::NotMapped)
        {
            return Err(VMAllocError::AlreadyMapped);
        }
        Ok(())
    }

    /// Records pending backing before the page-table update begins.
    ///
    /// The caller must check [`Self::ensure_unmapped`] in the same update and supply one
    /// frame per page in index order.
    pub fn prepare_map(&mut self, indices: Range<usize>, frames: &[PhysAddr]) {
        debug_assert_eq!(indices.end - indices.start, frames.len());
        for (index, &frame) in indices.into_iter().zip(frames) {
            self.pages.mark_mapped(index, frame, PageStatus::Pending);
        }
    }

    /// Restores the unmapped slots when the mapper rejected the entire batch.
    pub fn cancel_map(&mut self, indices: Range<usize>) {
        for index in indices {
            assert_eq!(self.pages.statuses[index], PageStatus::Pending);
            self.pages.mark_unmapped(index);
        }
    }

    /// Publishes mappings after page-table changes and TLB invalidations complete.
    ///
    /// Use the same indices passed to [`Self::prepare_map`].
    pub fn complete_map(&mut self, indices: Range<usize>, status: PageStatus) {
        for index in indices {
            assert_eq!(self.pages.statuses[index], PageStatus::Pending);
            self.pages.statuses[index] = status;
        }
    }

    /// Collects mapped pages and marks them pending for removal.
    pub fn prepare_unmap(
        &mut self,
        range: VirtAddrRange,
        size: usize,
    ) -> Result<Vec<UnmapPage>, VMAllocError> {
        let indices = self.page_index_range(range, size)?;
        let mut pages = Vec::new();
        pages
            .try_reserve_exact(indices.end - indices.start)
            .map_err(|_| VMAllocError::AllocationError)?;
        for index in indices {
            let original = self.pages.statuses[index];
            if original == PageStatus::Pending {
                return Err(VMAllocError::AlreadyMapped);
            }
            if original.is_mapped() {
                pages.push(UnmapPage {
                    index,
                    virtual_address: self.usable_range.start + index * size,
                    physical_address: self.pages.phys_addr(index),
                    original,
                });
            }
        }
        for page in &pages {
            self.pages.statuses[page.index] = PageStatus::Pending;
        }
        Ok(pages)
    }

    /// Restores pending metadata when no page-table mutation was attempted.
    pub fn restore_unmutated(&mut self, pages: &[UnmapPage]) {
        for page in pages {
            assert_eq!(self.pages.statuses[page.index], PageStatus::Pending);
            self.pages.statuses[page.index] = page.original;
        }
    }

    /// Clears completed page metadata after the old translations have been invalidated.
    pub fn finalize_unmap(&mut self, pages: &[UnmapPage]) {
        for page in pages {
            assert_eq!(self.pages.statuses[page.index], PageStatus::Pending);
            self.pages.mark_unmapped(page.index);
        }
    }

    /// Marks the reservation unusable after an incomplete page-table change.
    pub fn quarantine(&mut self) -> bool {
        self.quarantined = true;
        self.registered
    }

    /// Resolves an address from published mapping records, excluding quarantined reservations.
    pub fn virt_to_phys(&self, address: VirtAddr, size: usize) -> Option<PhysAddr> {
        if self.quarantined || !self.usable_range.contains(address) {
            return None;
        }
        let offset = address.sub_addr(self.usable_range.start);
        self.pages.statuses[offset / size]
            .is_mapped()
            .then(|| self.pages.phys_addr(offset / size) + offset % size)
    }
}

/// A mapped page selected for removal.
pub struct UnmapPage {
    /// The page's index in the reservation records.
    index: usize,
    /// The page's aligned virtual start address.
    pub virtual_address: VirtAddr,
    /// The physical frame retained until invalidation completes.
    pub physical_address: PhysAddr,
    /// The state used to identify owned backing or to restore an unattempted change.
    pub original: PageStatus,
}

/// Next allocator identity. IDs must outlive stale tokens and never wrap.
static NEXT_ALLOCATOR_ID: AtomicUsize = AtomicUsize::new(1);

/// Reservation records borrowed only while the allocator's `reservations` lock is held.
pub struct Reservations {
    /// Distinguishes equal local range IDs in separate address spaces.
    allocator_id: usize,
    /// Virtual spans indexed by ID and address, including guards.
    entries: RangeSet<VirtAddr, Reservation>,
}

/// Allocation, lookup and removal within one allocator.
impl Reservations {
    /// Creates an empty set with a unique allocator ID for validating tokens.
    pub fn new(limit: VirtAddrRange) -> Result<Self, VMAllocError> {
        let allocator_id = NEXT_ALLOCATOR_ID
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |last| {
                last.checked_add(1)
            })
            .map_err(|_| VMAllocError::IdExhausted)?;
        Ok(Self {
            allocator_id,
            entries: RangeSet::new(limit),
        })
    }

    /// Recovers the token for the reservation containing `addr`, including its guards.
    pub fn token_for_addr(&self, addr: VirtAddr) -> Option<VMAllocToken> {
        let (id, full_range, reservation) = self.entries.find_by_addr(addr)?;
        Some(VMAllocToken::new(
            self.allocator_id,
            id,
            full_range,
            reservation.range(),
        ))
    }

    /// Finds the reservation containing `addr`, including its guards.
    pub fn find_by_addr(&self, addr: VirtAddr) -> Option<&Reservation> {
        self.entries
            .find_by_addr(addr)
            .map(|(_, _, reservation)| reservation)
    }

    /// Finds space for a reservation including its guard pages.
    pub fn find_free_range(&self, bytes: usize) -> Option<VirtAddrRange> {
        self.entries.find_free_range(bytes)
    }

    /// Inserts a reservation and returns a token for it.
    pub fn insert(
        &mut self,
        full_range: VirtAddrRange,
        reservation: Reservation,
    ) -> Result<VMAllocToken, VMAllocError> {
        let range = reservation.range();
        let id = self.entries.try_insert(full_range, reservation)?;
        Ok(VMAllocToken::new(self.allocator_id, id, full_range, range))
    }

    /// Borrows a reservation by ID after validating the cached bounds.
    pub fn get(&self, token: VMAllocToken) -> Result<&Reservation, VMAllocError> {
        let (full, reservation) = self
            .entries
            .get(token.id())
            .ok_or(VMAllocError::NotAllocated)?;
        token.validate(self.allocator_id, full, reservation.range())?;
        Ok(reservation)
    }

    /// Mutably borrows a reservation by ID after validating the cached bounds.
    pub fn get_mut(&mut self, token: VMAllocToken) -> Result<&mut Reservation, VMAllocError> {
        let (full, reservation) = self
            .entries
            .get_mut(token.id())
            .ok_or(VMAllocError::NotAllocated)?;
        token.validate(self.allocator_id, full, reservation.range())?;
        Ok(reservation)
    }

    /// Borrows a reservation by ID after validating its token in the same update.
    ///
    /// # Panics
    ///
    /// Panics if the reservation no longer exists. Hold the update lock across both lookups.
    pub fn expect_mut_by_id(&mut self, id: RangeId) -> &mut Reservation {
        self.entries
            .get_mut(id)
            .expect("reservation vanished during update")
            .1
    }

    /// Returns a known reservation's virtual span to the free ranges.
    ///
    /// The caller must have checked that no mappings remain, or completed the full unmap.
    pub fn remove(&mut self, id: RangeId) {
        self.entries
            .remove(id)
            .expect("reservation vanished before removal");
    }
}
