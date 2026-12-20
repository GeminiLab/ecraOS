//! Reservation lookup and frame replacement for the TLB shootdown smoke test.

use alloc::vec::Vec;

use expalloc_trait::PageAllocator;
use expt::{opaque::PageTableAction, pt::cleanup::TlbFlushes, pte::MappingFlags};
use memory_addr::{AddrRangeBounds, VirtAddr, VirtAddrRange};

use crate::mem::vmm::{self, FormalPageAllocator};

use super::{
    GLOBAL, MappingBatch, MappingBatchError, VMAllocError, VMAllocToken, global,
    kernel::KernelBatch, validation::validate_range,
};

/// Replaces backing in a reservation with new frames initialized from `values`.
///
/// `values` contains one value for each page in `range`. Returns the TLB generation for the
/// completed replacement. Old frames are deallocated only after all required invalidations succeed.
/// The new frames remain mapped.
pub fn replace_for_foundation(
    token: VMAllocToken,
    range: VirtAddrRange,
    values: &[u64],
    requests: TlbFlushes<VirtAddr>,
) -> Result<u64, VMAllocError> {
    let mut batch = KernelBatch::begin_replacement(matches!(requests, TlbFlushes::Full))?;
    let allocator = global()?;
    let size = allocator.page_size();
    validate_range(range, size)?;
    if values.len() != range.size() / size
        || !match &requests {
            TlbFlushes::Pages(pages) => pages.iter().copied().eq(range.iter(size).unwrap()),
            TlbFlushes::Full => true,
            TlbFlushes::None => false,
        }
    {
        return Err(VMAllocError::RangeSizeMismatch);
    }
    let update = allocator.update()?;
    let mut new_frames = Vec::new();
    new_frames
        .try_reserve_exact(values.len())
        .map_err(|_| VMAllocError::AllocationError)?;
    for &value in values {
        let address = match FormalPageAllocator::alloc_frame() {
            Some(address) => address,
            None => {
                allocator.dealloc_frames(new_frames)?;
                return Err(VMAllocError::AllocationError);
            }
        };
        let direct = vmm::direct_mapping_phys_to_virt(address).expect("allocated frame direct map");
        // SAFETY: This newly allocated frame is uniquely owned and not yet published to readers.
        unsafe {
            direct.as_mut_ptr_of::<u64>().write_volatile(value);
        }
        new_frames.push(address);
    }
    let prepared = match update.prepare_unmap(token, Some(range)) {
        Ok(prepared) => prepared,
        Err(error) => {
            allocator.dealloc_frames(new_frames)?;
            return Err(error);
        }
    };
    if prepared.pages.len() != new_frames.len()
        || prepared.pages.iter().any(|page| !page.original.is_owned())
    {
        update.restore_unmutated(&prepared);
        allocator.dealloc_frames(new_frames)?;
        return Err(VMAllocError::RangeSizeMismatch);
    }
    let flags = MappingFlags::READ.union(MappingFlags::WRITE);
    let unmaps = prepared.pages.iter().map(|old| PageTableAction::Unmap {
        vaddr: old.virtual_address,
        size,
    });
    let maps = prepared
        .pages
        .iter()
        .zip(&new_frames)
        .map(|(old, &new)| PageTableAction::Map {
            vaddr: old.virtual_address,
            paddr: new,
            size,
            flags,
        });
    match batch.apply(unmaps.chain(maps)) {
        Ok(()) => {}
        Err(MappingBatchError::Rejected) => {
            update.restore_unmutated(&prepared);
            allocator.dealloc_frames(new_frames)?;
            return Err(VMAllocError::MappingRejected);
        }
        Err(MappingBatchError::Incomplete) => {
            update.quarantine(&mut batch, prepared.id, range);
            update
                .write()
                .expect_mut_by_id(prepared.id)
                .retain_replacement(new_frames);
            return Err(VMAllocError::MappingIncomplete);
        }
    }
    let generation = vmm::tlb::published_generation();
    update
        .write()
        .expect_mut_by_id(prepared.id)
        .complete_replacement(&prepared.pages, &new_frames, flags);
    allocator.dealloc_frames(prepared.pages.iter().map(|page| page.physical_address))?;
    Ok(generation)
}

/// Reports whether an address is allocated and whether its reservation is quarantined.
///
/// Includes guard pages when looking up the reservation.
pub fn reservation_state(address: VirtAddr) -> (bool, bool) {
    GLOBAL.get().map_or((false, false), |allocator| {
        allocator.reservation_state(address)
    })
}
