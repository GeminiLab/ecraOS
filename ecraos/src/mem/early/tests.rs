//! Allocation, lifecycle, and virtual-layout tests for early memory management.
//!
//! Each test owns independent allocator metadata and models its physical ranges as available.
//! The tests exercise bitmap updates and address calculations without accessing physical memory.

use std::panic::{AssertUnwindSafe, catch_unwind};

use exarch::mem::{MemoryRegionFlags, PhysMemoryRegion};
use memory_addr::{PhysAddrRange, VirtAddrRange, pa, va};

use super::{
    EARLY_PAGE_ALLOCATOR_PAGES, EarlyPageAllocatorImpl, early_vmalloc,
    find_early_page_allocator_range,
};

/// Creates an independent allocator over 512 four-KiB pages starting at one MiB.
fn allocator() -> EarlyPageAllocatorImpl {
    let mut allocator = EarlyPageAllocatorImpl::new_uninit();
    // SAFETY: This test models 512 aligned four-KiB pages at one MiB as available. Initialization
    // and the tested operations use only this instance's metadata, without accessing physical
    // memory.
    unsafe { allocator.init(pa!(0x10_0000), 12) };
    allocator
}

/// Allocates the entire allocator range, including its last page, and reports exhaustion.
#[test]
fn allocation_covers_all_pages_without_overlap() {
    let mut allocator = allocator();
    assert_eq!(allocator.alloc_frames(511), Some(pa!(0x10_0000)));
    assert_eq!(allocator.alloc_frames(1), Some(pa!(0x2f_f000)));
    assert_eq!(allocator.alloc_frames(1), None);
}

/// Leaves the allocator available after zero-sized and oversized allocation requests.
#[test]
fn unsatisfied_requests_preserve_free_pages() {
    let mut allocator = allocator();
    for count in [0, EARLY_PAGE_ALLOCATOR_PAGES + 1, usize::MAX] {
        assert_eq!(allocator.alloc_frames(count), None);
    }
    assert_eq!(allocator.alloc_frames(512), Some(pa!(0x10_0000)));
}

/// Requires consecutive free pages and reuses the earliest suitable released run.
#[test]
fn fragmented_allocations_require_a_contiguous_run() {
    let mut allocator = allocator();
    let first = allocator.alloc_frames(2).unwrap();
    let middle = allocator.alloc_frames(2).unwrap();
    let last = allocator.alloc_frames(508).unwrap();
    allocator.dealloc_frames(first, 2);
    allocator.dealloc_frames(last, 508);
    assert_eq!(allocator.alloc_frames(509), None);
    assert_eq!(allocator.alloc_frames(2), Some(pa!(0x10_0000)));
    allocator.dealloc_frames(middle, 2);
    assert_eq!(allocator.alloc_frames(510), Some(pa!(0x10_2000)));
}

/// Transfers only live allocations to the final allocator and closes the early allocator.
#[test]
fn destruction_transfers_the_live_bitmap() {
    let mut allocator = allocator();
    let first = allocator.alloc_frames(2).unwrap();
    allocator.alloc_frames(3).unwrap();
    allocator.dealloc_frames(first, 2);
    let (bitmap, shift, base) = allocator.destroy();
    assert_eq!(bitmap.into_iter().collect::<Vec<_>>(), vec![2, 3, 4]);
    assert_eq!(shift, 12);
    assert_eq!(base, pa!(0x10_0000));
    assert!(catch_unwind(AssertUnwindSafe(|| allocator.alloc_frames(1))).is_err());
    assert!(
        catch_unwind(AssertUnwindSafe(
            || allocator.dealloc_frames(pa!(0x10_2000), 3)
        ))
        .is_err()
    );
    assert!(catch_unwind(|| allocator.phys_addr_range()).is_err());
    assert!(catch_unwind(|| allocator.page_size_shift()).is_err());
}

/// Rejects allocation before initialization.
#[test]
#[should_panic(expected = "Early page allocator not initialized")]
fn allocation_requires_initialization() {
    EarlyPageAllocatorImpl::new_uninit().alloc_frames(1);
}

/// Rejects repeated initialization without discarding live allocations.
#[test]
fn initialization_cannot_reset_live_allocations() {
    let mut allocator = allocator();
    allocator.alloc_frames(1).unwrap();
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: The proposed aligned range is modeled as available and belongs only to
            // this test. Initialization records metadata without accessing physical memory.
            unsafe { allocator.init(pa!(0x40_0000), 12) };
        }))
        .is_err()
    );
    assert_eq!(allocator.alloc_frames(1), Some(pa!(0x10_1000)));
}

/// Prevents a handed-over allocator from acquiring new ownership of its physical pages.
#[test]
#[should_panic(expected = "Early page allocator already initialized")]
fn destroyed_allocator_cannot_be_reinitialized() {
    let mut allocator = allocator();
    allocator.destroy();
    // SAFETY: The same modeled range remains available after destruction. This test owns the
    // allocator metadata, and initialization does not access physical memory.
    unsafe { allocator.init(pa!(0x10_0000), 12) };
}

/// Prevents the same allocation record from being handed over twice.
#[test]
#[should_panic(expected = "Early page allocator already destroyed")]
fn destruction_cannot_transfer_the_record_twice() {
    let mut allocator = allocator();
    allocator.destroy();
    allocator.destroy();
}

/// Rejects an unaligned release before it can free a different physical frame.
#[test]
fn misaligned_deallocation_preserves_live_pages() {
    let mut allocator = allocator();
    allocator.alloc_frames(512).unwrap();
    let result = catch_unwind(AssertUnwindSafe(|| {
        allocator.dealloc_frames(pa!(0x10_0001), 1);
    }));
    assert!(result.is_err(), "an unaligned release must be rejected");
    assert_eq!(allocator.alloc_frames(1), None);
}

/// Validates addresses, bounds, and count overflow before changing any allocation bits.
#[test]
fn out_of_bounds_deallocation_preserves_live_pages() {
    let mut allocator = allocator();
    allocator.alloc_frames(512).unwrap();
    for (address, count) in [
        (pa!(0x0f_f000), 1),
        (pa!(0x30_0000), 1),
        (pa!(0x2f_f000), 2),
        (pa!(0x10_0000), usize::MAX),
    ] {
        let result = catch_unwind(AssertUnwindSafe(|| {
            allocator.dealloc_frames(address, count);
        }));
        assert!(result.is_err(), "an invalid release must be rejected");
        assert_eq!(allocator.alloc_frames(1), None);
    }
}

/// Accepts a zero-length release at either boundary of the allocator's range without freeing live
/// pages.
#[test]
fn zero_count_deallocation_preserves_live_pages() {
    let mut allocator = allocator();
    allocator.alloc_frames(512).unwrap();
    allocator.dealloc_frames(pa!(0x10_0000), 0);
    allocator.dealloc_frames(pa!(0x30_0000), 0);
    assert_eq!(allocator.alloc_frames(1), None);
}

/// Creates one physical region with the requested ownership role.
fn region(range: PhysAddrRange, flags: MemoryRegionFlags) -> PhysMemoryRegion {
    PhysMemoryRegion {
        range,
        flags,
        desc: "test region",
    }
}

/// Chooses the end of the highest usable free region, skipping higher unsuitable regions.
#[test]
fn allocator_range_selection_uses_the_highest_suitable_aligned_range() {
    let regions = [
        region(
            PhysAddrRange::new(pa!(0x10_0000), pa!(0x30_0000)),
            MemoryRegionFlags::FREE,
        ),
        region(
            PhysAddrRange::new(pa!(0x40_0001), pa!(0x80_0123)),
            MemoryRegionFlags::FREE,
        ),
        region(
            PhysAddrRange::new(pa!(0x90_0000), pa!(0x90_0800)),
            MemoryRegionFlags::FREE,
        ),
        region(
            PhysAddrRange::new(pa!(0xa0_0000), pa!(0xb0_0000)),
            MemoryRegionFlags::FREE,
        ),
        region(
            PhysAddrRange::new(pa!(0xc0_0000), pa!(0xf0_0000)),
            MemoryRegionFlags::RESERVED,
        ),
    ];
    assert_eq!(
        find_early_page_allocator_range(&regions, 12),
        Some(PhysAddrRange::new(pa!(0x60_0000), pa!(0x80_0000))),
    );
}

/// Accepts an exact fit and rejects regions whose boundary pages cannot be used in full.
#[test]
fn allocator_range_selection_requires_enough_complete_pages() {
    for (start, end, expected) in [
        (
            pa!(0x10_0000),
            pa!(0x30_0000),
            Some(PhysAddrRange::new(pa!(0x10_0000), pa!(0x30_0000))),
        ),
        (pa!(0x10_0001), pa!(0x30_0000), None),
        (pa!(0x10_0000), pa!(0x2f_ffff), None),
    ] {
        let regions = [region(
            PhysAddrRange::new(start, end),
            MemoryRegionFlags::FREE,
        )];
        assert_eq!(find_early_page_allocator_range(&regions, 12), expected);
    }
    assert_eq!(find_early_page_allocator_range(&[], 12), None);
}

/// Uses the selected page size rather than assuming four-KiB frames.
#[test]
fn allocator_supports_sixty_four_kib_pages() {
    let regions = [region(
        PhysAddrRange::new(pa!(0x10_0001), pa!(0x300_ffff)),
        MemoryRegionFlags::FREE,
    )];
    assert_eq!(
        find_early_page_allocator_range(&regions, 16),
        Some(PhysAddrRange::new(pa!(0x100_0000), pa!(0x300_0000))),
    );
    let mut allocator = EarlyPageAllocatorImpl::new_uninit();
    // SAFETY: This test models 512 aligned 64-KiB pages starting at 16 MiB as available. The
    // allocator operates only on this test's metadata and does not access physical memory.
    unsafe { allocator.init(pa!(0x100_0000), 16) };
    assert_eq!(allocator.alloc_frames(1), Some(pa!(0x100_0000)));
    assert_eq!(allocator.alloc_frames(511), Some(pa!(0x101_0000)));
    assert_eq!(
        allocator.phys_addr_range(),
        PhysAddrRange::new(pa!(0x100_0000), pa!(0x300_0000))
    );
}

/// Accounts for guards in the virtual layout without allocating physical frames for them.
#[test]
fn early_virtual_layout_leaves_guards_without_physical_backing() {
    for (shift, frames, guards, full_end, usable_start, usable_end, physical_end) in [
        (12, 16, 1, 0x11_2000, 0x10_1000, 0x11_1000, 0x11_0000),
        (16, 1, 1, 0x13_0000, 0x11_0000, 0x12_0000, 0x11_0000),
        (12, 2, 0, 0x10_2000, 0x10_0000, 0x10_2000, 0x10_2000),
        (12, 2, 2, 0x10_6000, 0x10_2000, 0x10_4000, 0x10_2000),
    ] {
        let mut allocator = EarlyPageAllocatorImpl::new_uninit();
        // SAFETY: Each case models 512 available pages with its selected page size. One MiB is
        // aligned to both tested sizes, and all operations use metadata without physical access.
        unsafe { allocator.init(pa!(0x10_0000), shift) };
        let allocation = early_vmalloc(&mut allocator, va!(0x10_0000), frames, guards).unwrap();
        assert_eq!(
            allocation.full_range,
            VirtAddrRange::new(va!(0x10_0000), va!(full_end))
        );
        assert_eq!(
            allocation.alloc_range,
            VirtAddrRange::new(va!(usable_start), va!(usable_end))
        );
        assert_eq!(
            allocation.pa_range,
            PhysAddrRange::new(pa!(0x10_0000), pa!(physical_end))
        );
        assert_eq!(
            allocator.alloc_frames(512 - frames),
            Some(pa!(physical_end))
        );
    }
}

/// Reports physical exhaustion without returning a partial stack allocation.
#[test]
fn early_virtual_allocation_reports_physical_exhaustion() {
    let mut allocator = allocator();
    allocator.alloc_frames(511).unwrap();
    assert!(early_vmalloc(&mut allocator, va!(0x10_0000), 2, 1).is_none());
    assert_eq!(allocator.alloc_frames(1), Some(pa!(0x2f_f000)));
}
