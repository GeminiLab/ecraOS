//! Physical page allocation for the kernel.
//!
//! This module manages the global buddy allocator and provides a safe, lock-protected interface for
//! frame allocation and deallocation. This module also provides a way to print the allocator's
//! statistics.
//!
//! # Allocation and deallocation
//!
//! Three pairs of allocation and deallocation functions are provided:
//! - [`alloc_frame`] and [`dealloc_frame`] for single-frame allocations and deallocations.
//! - [`alloc_frames`] and [`dealloc_frames`] for contiguous frame allocations and deallocations.
//! - [`alloc_frames_at`] and [`dealloc_frames_at`] for contiguous frame allocations and
//!   deallocations at a specific address.
//!
//! They must be used in pairs, with exactly matched arguments. Using mismatched arguments or
//! calling non-corresponding functions is dangerous, it may result in panics, errors, silent
//! corruptions of internal state, or, surprisingly, just successes, and the result is not promised
//! to be consistent or predictable.
//!
//! Allocation and deallocation functions must be called after initialization. Calling them before
//! initialization has no promised behavior.
//!
//! # Initialization
//!
//! The BSP calls [`init_palloc`] after activating the kernel page table and before starting APs.
//! Initialization registers the all free physical-memory regions to the buddy allocator, then
//! destroys the early page allocator and transfers its frames to the buddy allocator, marking
//! live early allocations as allocated in the buddy allocator.
//!
//! Early allocations are considered to be separate single-frame allocations, and therefore should
//! be deallocated separately using [`dealloc_frame`].
//!
//! # Synchronization
//!
//! The global buddy allocator is private and protected by a [`SpinNoIrq`]. It must be accessed
//! through [`lock_use_allocator`] and [`try_lock_use_allocator`], which acquire an exclusive lock
//! on the allocator (with local interrupts and preemption disabled) and run a callback while
//! holding it. The user must take care to avoid deadlocks caused by acquiring the same lock
//! multiple times, or using wrong lock order if multiple locks are needed.
//!
//! # Huge pages
//!
//! The buddy allocator knows nothing about huge pages. It uses the base page size of the active
//! virtual address space mode as allocation/deallocation unit. It's still possible, though, to
//! allocate/deallocate one or more huge pages by using the correct frame count and alignment.

use exarch::mem::MemoryRegionFlags;
use exbuddy::{AllocatorStats, BuddyAllocator};
use exspin::SpinNoIrq;
use log::{debug, info};
use memory_addr::{AddrRangeBounds, PhysAddr};
use size_disp::SizeDisplay;

use crate::{
    kprintln,
    mem::{early, pmm, vmm},
};

/// The global buddy allocator, protected by a [`SpinNoIrq`].
static BUDDY: SpinNoIrq<BuddyAllocator> = SpinNoIrq::new(BuddyAllocator::new());

/// Initializes the buddy page allocator and takes over early allocations.
///
/// This function adds the page-aligned portions of all `FREE` physical memory
/// regions from [`crate::mem::pmm`] to the buddy allocator. It also destroys
/// the early page allocator and takes over its frames, with frames of all live
/// early allocations marked as allocated.
///
/// # Safety
///
/// The BSP must call this exactly once after activating the kernel page table,
/// with local interrupts disabled and before starting APs.
///
/// The direct mapping area must provide read-write access for every `FREE`
/// region, at least for the page-aligned portions of the regions, for the
/// entire lifetime of the buddy allocator.
///
/// No other access to the early page allocator or buddy allocator may overlap
/// this call.
///
/// # Panics
///
/// Panics if the VMM layout or physical memory region table is unavailable, a
/// free region cannot be registered, a free region's metadata overlaps the
/// early allocator, no usable memory region is found, or a live early
/// allocation cannot be preserved.
pub unsafe fn init_palloc() {
    let page_size_shift = vmm::page_size_shift();
    let page_size = vmm::page_size();
    let dmo = vmm::direct_mapping_offset();

    info!("Initializing page allocator...");

    // SAFETY: The caller guarantees exclusive BSP access to the early allocator.
    let early_alloc_range = unsafe { early::phys_addr_range() };
    // SAFETY: Exclusive BSP access continues, and the range query's borrow has ended.
    let (early_alloc_bitmap, _, early_allocbase_paddr) =
        unsafe { early::destroy_early_page_allocator() };

    debug!(
        "Early page allocator at {:x} destroyed, {} pages allocated",
        early_alloc_range.start,
        early_alloc_bitmap.len()
    );

    let mut buddy = BUDDY.lock();
    // SAFETY: The caller guarantees that the direct mapping area provides writable mappings for
    // every section to be registered below.
    unsafe { buddy.init(page_size_shift, dmo) }.expect("failed to init buddy allocator");

    pmm::lock_read_phys_mem_regions(|phys_regions| {
        for region in phys_regions {
            if !region.flags.contains(MemoryRegionFlags::FREE) {
                continue;
            }

            let Some(range) = region.range.align_inwards(page_size) else {
                continue;
            };

            if range.is_empty() {
                continue;
            }

            if early_alloc_range.overlaps(range)
                && buddy
                    .check_metadata_overlap(range, early_alloc_range)
                    .expect("invalid free region for buddy allocator")
            {
                panic!(
                    "Buddy metadata overlaps early allocator for region {:x} ({})",
                    range, region.desc
                );
            }

            debug!(
                "Adding region {:x} ({}) to buddy allocator",
                range, region.desc
            );
            // SAFETY: The caller guarantees writable direct mappings for these page-aligned `FREE`
            // regions. PMM supplies the physical ranges and the active VMM supplies the mapping.
            unsafe { buddy.add_section(range) }
                .expect("failed to add physical memory region to buddy allocator");
        }
    });

    assert!(
        buddy.section_count() > 0,
        "no usable memory region found for buddy allocator"
    );

    debug!("Marking early allocator's in-use pages as allocated in the buddy");
    for index in &early_alloc_bitmap {
        buddy
            .alloc_blocks_at(early_allocbase_paddr + (index * page_size), 1)
            .expect("failed to mark early allocator page as in-use");
    }
    drop(buddy);

    info!(
        "Page allocator initialized, {} pages allocatable in total",
        stats().heap_pages()
    );
    print_buddy_stats("Initial buddy allocator stats");
}

/// Acquires an exclusive lock on the global buddy allocator and runs a callback while holding it.
///
/// Local interrupts and preemption are disabled throughout the callback. The callback must not
/// acquire another lock on the buddy allocator.
///
/// It's the caller's responsibility to use the correct lock order if multiple locks are needed.
///
/// This function is safe to call before the buddy allocator is initialized, and will provide a
/// unitialized allocator to the callback.
pub fn lock_use_allocator<F: FnOnce(&mut BuddyAllocator) -> R, R>(f: F) -> R {
    let mut buddy = BUDDY.lock();
    f(&mut buddy)
}

/// Tries to acquire an exclusive lock on the global buddy allocator and run a callback while
/// holding it, returning `None` if the lock could not be acquired.
///
/// Local interrupts and preemption are disabled throughout the callback. The callback must not
/// acquire another lock on the buddy allocator.
///
/// It's the caller's responsibility to use the correct lock order if multiple locks are needed.
///
/// This function is safe to call before the buddy allocator is initialized, and will provide a
/// unitialized allocator to the callback.
pub fn try_lock_use_allocator<F: FnOnce(&mut BuddyAllocator) -> R, R>(f: F) -> Option<R> {
    let mut buddy = BUDDY.try_lock()?;
    Some(f(&mut buddy))
}

/// Allocates a single physical frame.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the allocation cannot be completed.
pub fn alloc_frame() -> exbuddy::BuddyResult<PhysAddr> {
    lock_use_allocator(|b| b.alloc_frame())
}

/// Allocates an exact amount of contiguous physical frames with the given alignment.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the frame count is zero, the effective alignment is invalid,
/// or the allocation cannot be completed.
pub fn alloc_frames(frame_count: usize, align: usize) -> exbuddy::BuddyResult<PhysAddr> {
    let page_size = vmm::page_size();
    lock_use_allocator(|b| b.alloc_frames(frame_count, align.max(page_size)))
}

/// Allocates an exact amount of contiguous physical frames starting at the given address.
///
/// On success, this function returns the input address.
///
/// The address must be page-aligned, and the entire range must be free within one free memory
/// region.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the requested range is invalid, unavailable, or not free.
pub fn alloc_frames_at(addr: PhysAddr, frame_count: usize) -> exbuddy::BuddyResult<PhysAddr> {
    lock_use_allocator(|b| b.alloc_frames_at(addr, frame_count).map(|_| addr))
}

/// Deallocates a single physical frame allocated by [`alloc_frame`].
///
/// Early allocations must be deallocated frame-by-frame using this function.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the address does not identify an valid single-frame
/// allocation.
pub fn dealloc_frame(addr: PhysAddr) -> exbuddy::BuddyResult {
    lock_use_allocator(|b| b.dealloc_frame(addr))
}

/// Deallocates a range of contiguous physical frames allocated with [`alloc_frames`].
///
/// The address and frame count must match the allocation exactly.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the deallocation cannot be completed.
pub fn dealloc_frames(addr: PhysAddr, frame_count: usize) -> exbuddy::BuddyResult {
    lock_use_allocator(|b| b.dealloc_frames(addr, frame_count))
}

/// Deallocates a range of contiguous physical frames allocated with [`alloc_frames_at`].
///
/// The address and frame count must match the allocation exactly.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the deallocation cannot be completed.
pub fn dealloc_frames_at(addr: PhysAddr, frame_count: usize) -> exbuddy::BuddyResult {
    lock_use_allocator(|b| b.dealloc_frames_at(addr, frame_count))
}

/// Returns whether the page containing the given address is allocated.
///
/// The address does not need to be page-aligned.
///
/// # Errors
///
/// Returns [`exbuddy::BuddyError`] if the address is not managed by the buddy allocator.
pub fn is_allocated(addr: PhysAddr) -> exbuddy::BuddyResult<bool> {
    lock_use_allocator(|b| b.is_allocated(addr))
}

/// Returns aggregate statistics for all registered buddy sections.
///
/// The counts include metadata, allocatable heap, free and used heap pages, and pages left unused
/// within registered sections. Before initialization, the returned statistics are zero.
pub fn stats() -> AllocatorStats {
    lock_use_allocator(|b| b.stats())
}

/// Prints aggregate buddy allocator statistics.
///
/// The heading is printed before the statistics. The VMM layout must be initialized so the page
/// counts can be converted to byte sizes.
pub fn print_buddy_stats(heading: &str) {
    let stats = stats();
    let page_size_shift = vmm::page_size_shift();
    let total = stats.total_pages();
    let meta = stats.meta_pages();
    let heap = stats.heap_pages();
    let used = stats.used_pages();
    let free = stats.free_pages();
    let unused = stats.unused_pages();

    kprintln!("{heading}:");
    kprintln!(
        "  Total pages      : {: <10}({})",
        total,
        (total << page_size_shift).size_display_wide()
    );
    kprintln!(
        "    Metadata pages : {: <10}({})",
        meta,
        (meta << page_size_shift).size_display_wide()
    );
    kprintln!(
        "    Heap pages     : {: <10}({})",
        heap,
        (heap << page_size_shift).size_display_wide()
    );
    kprintln!(
        "      Used pages   : {: <10}({})",
        used,
        (used << page_size_shift).size_display_wide()
    );
    kprintln!(
        "      Free pages   : {: <10}({})",
        free,
        (free << page_size_shift).size_display_wide()
    );
    kprintln!(
        "    Unused pages   : {: <10}({})",
        unused,
        (unused << page_size_shift).size_display_wide()
    );
}
