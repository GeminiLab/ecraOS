//! Changes made while holding one allocator's update lock.
//!
//! Each operation locks the reservation records briefly to read or update them. Address queries
//! can proceed during frame allocation, page-table changes and TLB invalidation.

use alloc::vec::Vec;
use core::range::Range;

use expalloc_trait::PageAllocator;
use expt::{opaque::PageTableAction, pte::MappingFlags};
use exspin::{RwLockNoIrqReadGuard, RwLockNoIrqWriteGuard, SpinNoPreemptGuard};
use log::error;
use memory_addr::{PhysAddr, VirtAddrRange};
use memory_range_set::RangeId;

use super::{
    Mapper, MappingBatch, MappingBatchError, VMAllocError, VMAllocToken, VMAllocator,
    reservation::{PageList, PageStatus, Reservation, Reservations, UnmapPage},
};

/// Exclusive permission to update one [`VMAllocator`] until publication or rollback.
pub struct Update<'a, P: PageAllocator, M: Mapper> {
    /// The allocator.
    pub allocator: &'a VMAllocator<P, M>,
    /// The guard that excludes other updates until this one finishes.
    pub _guard: SpinNoPreemptGuard<'a, ()>,
}

/// Reservation record access, allocation and rollback.
impl<P: PageAllocator, M: Mapper> Update<'_, P, M> {
    /// Acquires the read lock on the reservation records while holding the update lock.
    pub fn read(&self) -> RwLockNoIrqReadGuard<'_, Reservations> {
        self.allocator.reservations.read()
    }

    /// Acquires the write lock on the reservation records while holding the update lock.
    pub fn write(&self) -> RwLockNoIrqWriteGuard<'_, Reservations> {
        self.allocator.reservations.write()
    }

    /// Allocates an unmapped reservation.
    pub fn alloc(&self, count: usize, guards: usize) -> Result<VMAllocToken, VMAllocError> {
        if count == 0 {
            return Err(VMAllocError::EmptyRange);
        }

        // Calculate the layout of the reservation and find a free range for it.
        let size = self.allocator.page_size();
        let bytes = guards
            .checked_mul(2)
            .and_then(|g| count.checked_add(g))
            .and_then(|n| n.checked_mul(size))
            .ok_or(VMAllocError::NoFreeRange)?;
        let free = self
            .read()
            .find_free_range(bytes)
            .ok_or(VMAllocError::NoFreeRange)?;
        let full = VirtAddrRange::from_start_size(free.start, bytes);
        let range = VirtAddrRange::new(full.start + guards * size, full.end - guards * size);
        let reservation = Reservation::new(range, PageList::new(count), false);

        // Insert the reservation and return the token.
        self.write().insert(full, reservation)
    }

    /// Deallocates a new reservation after a failed mapping attempt if all pages remain unmapped.
    ///
    /// Keeps the reservation if it is quarantined or any page has a pending mapping change.
    pub fn dealloc_if_unmapped(&self, token: VMAllocToken) {
        let mut records = self.write();
        let Ok(reservation) = records.get(token) else {
            return;
        };
        let Ok(indices) =
            reservation.page_index_range(reservation.range(), self.allocator.page_size())
        else {
            return;
        };
        if reservation.ensure_unmapped(indices).is_ok() {
            records.remove(token.id());
        }
    }
}

/// The virtual addresses and corresponding reservation slots of a pending mapping.
struct PreparedMap {
    /// The reservation validated before the page-table update.
    id: RangeId,
    /// Virtual addresses to map.
    range: VirtAddrRange,
    /// Page indices to publish after invalidation completes.
    indices: Range<usize>,
}

/// Mapping of owned and external frames.
impl<P: PageAllocator, M: Mapper> Update<'_, P, M> {
    /// Allocates and maps owned frames, returning them if preparation fails.
    pub fn map_owned(
        &self,
        batch: &mut impl MappingBatch,
        token: VMAllocToken,
        range: VirtAddrRange,
        flags: MappingFlags,
    ) -> Result<(), VMAllocError> {
        // Get the indices of the pages to map and ensure they are unmapped.
        let indices = {
            let records = self.read();
            let reservation = records.get(token)?;
            let indices = reservation.page_index_range(range, self.allocator.page_size())?;
            reservation.ensure_unmapped(indices)?;
            indices
        };
        // The update lock keeps the checked pages still unmapped while we allocate frames.
        let mut frames = Vec::new();
        let count = indices.end - indices.start;
        frames
            .try_reserve_exact(count)
            .map_err(|_| VMAllocError::AllocationError)?;
        for _ in 0..count {
            match P::alloc_frame() {
                Some(frame) => frames.push(frame),
                None => {
                    self.allocator.dealloc_frames(frames)?;
                    return Err(VMAllocError::AllocationError);
                }
            }
        }
        self.write()
            .expect_mut_by_id(token.id())
            .prepare_map(indices, &frames);
        let prepared = PreparedMap {
            id: token.id(),
            range,
            indices,
        };
        self.apply_map(batch, prepared, &frames, true, flags)
    }

    /// Records and maps validated caller-owned frames in the current update.
    pub fn map_external(
        &self,
        batch: &mut impl MappingBatch,
        token: VMAllocToken,
        range: VirtAddrRange,
        frames: &[PhysAddr],
        flags: MappingFlags,
    ) -> Result<(), VMAllocError> {
        let indices = {
            let mut records = self.write();
            let reservation = records.get_mut(token)?;
            let indices = reservation.page_index_range(range, self.allocator.page_size())?;
            if indices.end - indices.start != frames.len() {
                return Err(VMAllocError::RangeSizeMismatch);
            }
            reservation.ensure_unmapped(indices)?;
            reservation.prepare_map(indices, frames);
            indices
        };
        let prepared = PreparedMap {
            id: token.id(),
            range,
            indices,
        };
        self.apply_map(batch, prepared, frames, false, flags)
    }

    /// Installs prepared mappings and publishes them after TLB invalidation.
    fn apply_map(
        &self,
        batch: &mut impl MappingBatch,
        prepared: PreparedMap,
        frames: &[PhysAddr],
        owned: bool,
        flags: MappingFlags,
    ) -> Result<(), VMAllocError> {
        let size = self.allocator.page_size();
        let actions = frames
            .iter()
            .enumerate()
            .map(|(index, &paddr)| PageTableAction::Map {
                vaddr: prepared.range.start + index * size,
                paddr,
                size,
                flags,
            });
        match batch.apply(actions) {
            Ok(()) => {}
            Err(MappingBatchError::Rejected) => {
                self.write()
                    .expect_mut_by_id(prepared.id)
                    .cancel_map(prepared.indices);
                if owned {
                    self.allocator.dealloc_frames(frames.iter().copied())?;
                }
                return Err(VMAllocError::MappingRejected);
            }
            Err(MappingBatchError::Incomplete) => {
                self.quarantine(batch, prepared.id, prepared.range);
                return Err(VMAllocError::MappingIncomplete);
            }
        }
        let status = if owned {
            PageStatus::Owned { flags }
        } else {
            PageStatus::External { flags }
        };
        self.write()
            .expect_mut_by_id(prepared.id)
            .complete_map(prepared.indices, status);
        Ok(())
    }
}

/// Unmap work carried from metadata preparation to page-table mutation and completion.
pub struct PreparedUnmap {
    /// The reservation to update once the records are locked again.
    pub id: RangeId,
    /// The requested usable subrange, including slots that were already unmapped.
    pub range: VirtAddrRange,
    /// The mapped pages that need page-table changes.
    pub pages: Vec<UnmapPage>,
    /// Whether to remove the full reservation after a successful unmap.
    dealloc_reservation: bool,
}

/// Preparation, rollback and completion of unmapping.
impl<P: PageAllocator, M: Mapper> Update<'_, P, M> {
    /// Selects a usable subrange, or the full usable range for deallocation.
    ///
    /// The update guard prevents a competing deallocation before completion.
    pub fn prepare_unmap(
        &self,
        token: VMAllocToken,
        range: Option<VirtAddrRange>,
    ) -> Result<PreparedUnmap, VMAllocError> {
        let size = self.allocator.page_size();
        let mut records = self.write();
        let reservation = records.get_mut(token)?;
        let dealloc_reservation = range.is_none();
        let range = range.unwrap_or_else(|| reservation.range());
        let pages = reservation.prepare_unmap(range, size)?;
        Ok(PreparedUnmap {
            id: token.id(),
            range,
            pages,
            dealloc_reservation,
        })
    }

    /// Restores recorded mappings when execution stopped before attempting page-table changes.
    pub fn restore_unmutated(&self, prepared: &PreparedUnmap) {
        self.write()
            .expect_mut_by_id(prepared.id)
            .restore_unmutated(&prepared.pages);
    }

    /// Clears removed mappings and optionally returns the guarded span to the address allocator.
    pub fn finalize_unmap(&self, prepared: &PreparedUnmap) {
        let mut records = self.write();
        records
            .expect_mut_by_id(prepared.id)
            .finalize_unmap(&prepared.pages);
        if prepared.dealloc_reservation {
            records.remove(prepared.id);
        }
    }
}

/// Isolation of reservations after an incomplete mapping change.
impl<P: PageAllocator, M: Mapper> Update<'_, P, M> {
    /// Retains the reservation before the mapper resolves any outstanding invalidations.
    pub fn quarantine(&self, batch: &mut impl MappingBatch, id: RangeId, range: VirtAddrRange) {
        let registered = self.write().expect_mut_by_id(id).quarantine();
        error!("vmalloc quarantined reservation containing {range:#x}");
        batch.quarantine(registered);
    }
}
