//! Virtual address allocation, mapping and address queries.

use alloc::{boxed::Box, vec::Vec};
use core::marker::PhantomData;

use expalloc_trait::PageAllocator;
use expt::{opaque::PageTableAction, pte::MappingFlags};
use exspin::{RwLockNoIrq, SpinNoPreempt};
use memory_addr::{AddrRangeBounds, PhysAddr, PhysAddrRange, VirtAddr, VirtAddrRange};

use super::{
    Mapper, MappingBatch, MappingBatchError, VMAllocError, VMAllocToken,
    reservation::{PageList, Reservation, Reservations},
    update::Update,
    validation::{validate_frames, validate_range},
};

/// A virtually contiguous memory allocator.
///
/// The allocator manages a contiguous virtual address range (the limit). Each reservation
/// occupies a contiguous, page-aligned subrange of the limit. It includes a usable range and
/// optional guard pages on either side. Guard pages stay unmapped.
///
/// Each usable page can be unmapped or mapped to an owned or external physical frame.
/// Adjacent virtual pages can map to noncontiguous frames with different owners and mapping
/// flags. The [`PageAllocator`] `P` allocates and deallocates owned frames. The caller owns
/// external frames and must keep them available while mapped. The [`Mapper`] `M` updates the
/// page table and completes the required TLB invalidations.
///
/// Use [`Self::alloc`] to allocate an unmapped reservation. Register manually constructed
/// reservations with [`Self::register_external_pages`] or [`Self::register_external_range`].
/// Registration records the reservation's full and usable ranges and its existing mappings without
/// inspecting or changing the page table.
///
/// Use [`Self::map_owned`] to map newly allocated frames, or [`Self::map_phys_pages`] and
/// [`Self::map_phys_range`] to map external frames. [`Self::unmap`] removes mappings while
/// keeping the reservation allocated.
///
/// [`Self::dealloc`] unmaps all remaining pages and deallocates the reservation and its owned
/// frames. Dropping the allocator does neither. Deallocate each reservation before dropping
/// the allocator, except for [quarantined reservations](super#mapping-changes-and-failures).
/// Those retain their backing and cannot be deallocated through this API.
///
/// This type is [`Sync`] if `M` is `Sync`. `P` must support allocation and deallocation from every
/// thread that uses it. Updates run one at a time per instance. With interrupts disabled,
/// contention on the update lock returns [`VMAllocError::UpdateBusy`]. Address queries can run
/// while an update waits for other CPUs, but do not pin the mapping.
pub struct VMAllocator<P: PageAllocator, M: Mapper> {
    /// The reservation records.
    pub(super) reservations: RwLockNoIrq<Reservations>,
    /// Address space and synchronization policy used by mapping operations.
    pub(super) mapper: M,
    /// Base page size in bytes, cached at construction.
    page_size: usize,
    /// Selects the static frame allocator without owning an instance of it.
    frames: PhantomData<fn() -> P>,
    /// Lock used to serialize updates.
    ///
    /// Used to allow dropping the lock on the reservation records while waiting for page-table
    /// changes and TLB invalidation.
    update_lock: SpinNoPreempt<()>,
}

/// Construction and address queries.
impl<P: PageAllocator, M: Mapper> VMAllocator<P, M> {
    /// Creates an allocator with `limit` as its nonempty, page-aligned virtual address range.
    ///
    /// Dedicate `limit` to this allocator and register any manually constructed reservations
    /// before allocating new ones. The mapper sets the base page size. Each frame allocated
    /// by `P` must have that size.
    pub fn new(limit: VirtAddrRange, mapper: M) -> Result<Self, VMAllocError> {
        let page_size_shift = mapper.page_size_shift();
        if page_size_shift >= usize::BITS as usize || page_size_shift != P::page_size_shift() {
            return Err(VMAllocError::InvalidPageSize);
        }
        let page_size = 1 << page_size_shift;
        validate_range(limit, page_size)?;
        Ok(Self {
            mapper,
            frames: PhantomData,
            update_lock: SpinNoPreempt::new(()),
            reservations: RwLockNoIrq::new(Reservations::new(limit)?),
            page_size,
        })
    }

    /// Returns the configured base page size in bytes.
    pub fn page_size(&self) -> usize {
        self.page_size
    }

    /// Recovers the token for a reservation containing an address, including its guards.
    pub fn token_for_addr(&self, addr: VirtAddr) -> Option<VMAllocToken> {
        self.reservations.read().token_for_addr(addr)
    }

    /// Looks up a physical address in the current mapping records.
    ///
    /// Returns [`None`] for guards, unmapped pages, pending changes, or quarantined reservations.
    pub fn virt_to_phys(&self, address: VirtAddr) -> Option<PhysAddr> {
        self.reservations
            .read()
            .find_by_addr(address)?
            .virt_to_phys(address, self.page_size())
    }

    /// Reports whether a reservation exists and whether it is quarantined.
    #[cfg(feature = "foundation-test")]
    pub(super) fn reservation_state(&self, address: VirtAddr) -> (bool, bool) {
        self.reservations
            .read()
            .find_by_addr(address)
            .map_or((false, false), |reservation| {
                (true, reservation.is_quarantined())
            })
    }
}

/// Allocation and registration of reservations.
impl<P: PageAllocator, M: Mapper> VMAllocator<P, M> {
    /// Allocates a reservation of `count` usable pages with `guards` guard pages on each side.
    ///
    /// Returns a token for the new reservation. All pages are initially unmapped.
    pub fn alloc(&self, count: usize, guards: usize) -> Result<VMAllocToken, VMAllocError> {
        self.update()?.alloc(count, guards)
    }

    /// Registers a manually constructed reservation backed by a contiguous physical range.
    ///
    /// The usable range `range` must already map to `physical`. See
    /// [`Self::register_external_pages`] for the guard page and frame ownership requirements.
    pub fn register_external_range(
        &self,
        full: VirtAddrRange,
        range: VirtAddrRange,
        physical: PhysAddrRange,
        flags: MappingFlags,
    ) -> Result<VMAllocToken, VMAllocError> {
        let size = self.page_size();
        validate_range(physical, size)?;
        validate_range(range, size)?;
        validate_range(full, size)?;
        if physical.size() != range.size() {
            return Err(VMAllocError::RangeSizeMismatch);
        }
        let frames = physical
            .iter(size)
            .expect("validated external range")
            .collect::<Vec<_>>()
            .into_boxed_slice();
        self.register_external_pages(full, range, frames, flags)
    }

    /// Registers a manually constructed reservation backed by a list of external frames.
    ///
    /// `full` covers the entire reservation, including guards. The page table must already map
    /// the usable range `range` to `frames` in order with the given `flags`. Guard pages in
    /// `full` outside `range` must be unmapped.
    ///
    /// Returns a token for the reservation without inspecting or changing the page table.
    /// The caller retains ownership of the frames.
    pub fn register_external_pages(
        &self,
        full: VirtAddrRange,
        range: VirtAddrRange,
        frames: Box<[PhysAddr]>,
        flags: MappingFlags,
    ) -> Result<VMAllocToken, VMAllocError> {
        let size = self.page_size();
        validate_range(full, size)?;
        validate_range(range, size)?;
        if !full.contains_range(range) {
            return Err(VMAllocError::OutOfOuterRange);
        }
        if frames.len() != range.size() / size {
            return Err(VMAllocError::RangeSizeMismatch);
        }
        validate_frames(&frames, size)?;
        let reservation = Reservation::new(range, PageList::from_external(frames, flags), true);
        self.update()?.write().insert(full, reservation)
    }
}

/// Mappings within existing reservations.
impl<P: PageAllocator, M: Mapper> VMAllocator<P, M> {
    /// Maps newly allocated frames into an unmapped usable subrange.
    ///
    /// The allocator owns the frames and returns them to `P` on successful unmap.
    /// If a page-table change may be incomplete, the reservation and the frames are quarantined.
    pub fn map_owned(
        &self,
        token: VMAllocToken,
        range: VirtAddrRange,
        flags: MappingFlags,
    ) -> Result<(), VMAllocError> {
        let mut batch = self.mapper.begin()?;
        let update = self.update()?;
        update.map_owned(&mut batch, token, range, flags)
    }

    /// Maps caller-owned frames into an unmapped usable subrange.
    ///
    /// Supply one aligned physical address per virtual page, in virtual address order. The
    /// frames need not be physically contiguous. The caller retains ownership and must keep
    /// the frames available while mapped. A request rejected before any page-table change
    /// leaves the frames untouched. Retain the frames if a failed update quarantines the
    /// reservation.
    pub fn map_phys_pages(
        &self,
        token: VMAllocToken,
        range: VirtAddrRange,
        frames: &[PhysAddr],
        flags: MappingFlags,
    ) -> Result<(), VMAllocError> {
        let mut batch = self.mapper.begin()?;
        let update = self.update()?;
        validate_frames(frames, self.page_size())?;
        update.map_external(&mut batch, token, range, frames, flags)
    }

    /// Maps physically contiguous external frames into an unmapped usable subrange.
    ///
    /// The sizes must match. See [`Self::map_phys_pages`] for backing ownership.
    pub fn map_phys_range(
        &self,
        token: VMAllocToken,
        range: VirtAddrRange,
        physical: PhysAddrRange,
        flags: MappingFlags,
    ) -> Result<(), VMAllocError> {
        let size = self.page_size();
        validate_range(physical, size)?;
        validate_range(range, size)?;
        if physical.size() != range.size() {
            return Err(VMAllocError::RangeSizeMismatch);
        }
        let frames = physical.iter(size).unwrap().collect::<Vec<_>>();
        self.map_phys_pages(token, range, &frames, flags)
    }
}

/// Allocation and mapping in a single update.
impl<P: PageAllocator, M: Mapper> VMAllocator<P, M> {
    /// Allocates a reservation and maps newly allocated frames into its usable range.
    ///
    /// Returns the token for the mapped reservation. On error, deallocates the reservation if
    /// untouched or quarantines it if a page-table change may have occurred.
    pub fn alloc_and_map_owned(
        &self,
        count: usize,
        guards: usize,
        flags: MappingFlags,
    ) -> Result<VMAllocToken, VMAllocError> {
        let mut batch = self.mapper.begin()?;
        let update = self.update()?;
        let token = update.alloc(count, guards)?;
        if let Err(error) = update.map_owned(&mut batch, token, token.range(), flags) {
            update.dealloc_if_unmapped(token);
            return Err(error);
        }
        Ok(token)
    }

    /// Allocates a guarded reservation mapped to external frames.
    ///
    /// Returns the new token. See [`Self::map_phys_pages`] for backing ownership.
    pub fn alloc_and_map_phys_pages(
        &self,
        guards: usize,
        frames: &[PhysAddr],
        flags: MappingFlags,
    ) -> Result<VMAllocToken, VMAllocError> {
        validate_frames(frames, self.page_size())?;
        let mut batch = self.mapper.begin()?;
        let update = self.update()?;
        let token = update.alloc(frames.len(), guards)?;
        if let Err(error) = update.map_external(&mut batch, token, token.range(), frames, flags) {
            update.dealloc_if_unmapped(token);
            return Err(error);
        }
        Ok(token)
    }

    /// Allocates a guarded reservation mapped to physically contiguous external frames.
    ///
    /// Returns the new token. See [`Self::map_phys_pages`] for backing ownership.
    pub fn alloc_and_map_phys_range(
        &self,
        guards: usize,
        physical: PhysAddrRange,
        flags: MappingFlags,
    ) -> Result<VMAllocToken, VMAllocError> {
        validate_range(physical, self.page_size())?;
        let frames = physical.iter(self.page_size()).unwrap().collect::<Vec<_>>();
        self.alloc_and_map_phys_pages(guards, &frames, flags)
    }
}

/// Partial unmapping and deallocation.
impl<P: PageAllocator, M: Mapper> VMAllocator<P, M> {
    /// Unmaps a usable subrange while keeping the reservation allocated.
    ///
    /// Already unmapped pages are skipped. On success, the allocator returns owned frames to `P`.
    /// The caller can reclaim external frames once any other mappings allow it.
    ///
    /// # Errors
    ///
    /// [`VMAllocError::DeallocationError`] after an unmap means the pages are already unmapped, but
    /// not all owned frames could be returned to the physical allocator.
    ///
    /// # Panics
    ///
    /// The kernel mapper panics if it cannot complete invalidation after a failed update to a
    /// registered reservation. Its original page-table leaves may extend beyond its bounds.
    pub fn unmap(&self, token: VMAllocToken, range: VirtAddrRange) -> Result<(), VMAllocError> {
        self.unmap_inner(token, Some(range))
    }

    /// Unmaps all usable pages and deallocates the entire reservation.
    ///
    /// The span includes both guards. See [`Self::unmap`] for how frames are deallocated.
    ///
    /// # Errors
    ///
    /// [`VMAllocError::DeallocationError`] can occur after the reservation has been deallocated.
    ///
    /// # Panics
    ///
    /// Has the same panic conditions as [`Self::unmap`].
    pub fn dealloc(&self, token: VMAllocToken) -> Result<(), VMAllocError> {
        self.unmap_inner(token, None)
    }

    /// Unmaps a subrange, or deallocates the reservation when no subrange is supplied.
    fn unmap_inner(
        &self,
        token: VMAllocToken,
        range: Option<VirtAddrRange>,
    ) -> Result<(), VMAllocError> {
        let mut batch = self.mapper.begin()?;
        let update = self.update()?;
        let prepared = update.prepare_unmap(token, range)?;
        if !prepared.pages.is_empty() {
            let actions = prepared.pages.iter().map(|page| PageTableAction::Unmap {
                vaddr: page.virtual_address,
                size: self.page_size(),
            });
            match batch.apply(actions) {
                Ok(()) => {}
                Err(MappingBatchError::Rejected) => {
                    update.restore_unmutated(&prepared);
                    return Err(VMAllocError::MappingRejected);
                }
                Err(MappingBatchError::Incomplete) => {
                    update.quarantine(&mut batch, prepared.id, prepared.range);
                    return Err(VMAllocError::MappingIncomplete);
                }
            }
        }
        update.finalize_unmap(&prepared);
        self.dealloc_frames(
            prepared
                .pages
                .iter()
                .filter(|page| page.original.is_owned())
                .map(|page| page.physical_address),
        )
    }

    /// Deallocates owned frames after all mappings and stale translations are gone.
    ///
    /// Call without holding the reservation records or a page-table lock. Attempts every frame
    /// and returns [`VMAllocError::DeallocationError`] if the physical allocator rejects any.
    pub(super) fn dealloc_frames(
        &self,
        frames: impl IntoIterator<Item = PhysAddr>,
    ) -> Result<(), VMAllocError> {
        frames
            .into_iter()
            .map(P::try_dealloc_frame)
            .fold(true, |all, current| all & current)
            .ok_or(VMAllocError::DeallocationError)
    }
}

/// Exclusive access for one complete update.
impl<P: PageAllocator, M: Mapper> VMAllocator<P, M> {
    /// Acquires the update lock, waiting only if local interrupts are enabled.
    ///
    /// If interrupts are disabled and the lock is busy, returns [`VMAllocError::UpdateBusy`].
    /// For example, if an interrupt occurs while this CPU holds the lock, waiting for the lock
    /// in the handler would deadlock. The CPU can only unlock it after the handler returns.
    pub(super) fn update(&self) -> Result<Update<'_, P, M>, VMAllocError> {
        if !exarch::trap::local_enabled() {
            return self.try_update();
        }
        Ok(Update {
            allocator: self,
            _guard: self.update_lock.lock(),
        })
    }

    /// Tries to acquire the update lock without waiting. Returns [`VMAllocError::UpdateBusy`] if
    /// the lock is already held.
    pub(super) fn try_update(&self) -> Result<Update<'_, P, M>, VMAllocError> {
        let guard = self
            .update_lock
            .try_lock()
            .ok_or(VMAllocError::UpdateBusy)?;
        Ok(Update {
            allocator: self,
            _guard: guard,
        })
    }
}
