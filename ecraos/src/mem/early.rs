//! Memory allocation during early boot.
//!
//! The early allocator supplies contiguous physical frames for the first kernel page table and BSP
//! stack, before the buddy allocator and heap are ready. It tracks [`EARLY_PAGE_ALLOCATOR_PAGES`]
//! base pages in a bitmap, without storing metadata in those pages. Allocations use the first
//! suitable free run and do not initialize its contents.
//!
//! # Initialization and handover
//!
//! The BSP initializes this module after physical memory discovery and VMM layout selection.
//! [`init_early_page_allocator`] selects the highest suitable page-aligned range in a `FREE` region
//! from [`pmm`]. Choosing the end leaves the beginning available for buddy metadata, though the
//! buddy allocator still checks for overlap. The region table continues to mark the allocator's
//! physical range as `FREE`, so other allocators must not use it until the handover.
//!
//! [`EarlyPageAllocator`] accesses frames through identity mappings, which must remain
//! available until VMM transfers the page-table tree to its formal allocator. The global allocator
//! is unsynchronized. Only the BSP may access it, with local interrupts disabled, and accesses must
//! not overlap or reenter the allocator. Handover completes before AP startup.
//!
//! After enabling the kernel page table, [`super::allocs::palloc`] calls
//! [`destroy_early_page_allocator`] and marks every live early allocation as used in the buddy
//! allocator. Unused pages become available to the buddy allocator. The early allocator cannot
//! be used or initialized again. Existing frames and mappings remain valid.
//!
//! # BSP stack
//!
//! [`init_bsp_stack`] allocates physical backing and records a virtual range with one guard page
//! on each side. It does not create mappings or reserve space in the vmalloc allocator.
//! [`super::init_and_enable_vmm`] maps only the usable pages, then switches to the new stack.
//! Later initialization registers the entire range with [`super::allocs::vmalloc`]. The stack
//! record remains available after the early page allocator is destroyed.

use bitmaps::Bitmap;
use exarch::mem::{MemoryRegionFlags, PhysMemoryRegion};
use expalloc_trait::PageAllocator;
use expanic::bug;
use lazyinit::LazyInit;
use memory_addr::{AddrRangeBounds, MemoryAddr, PhysAddr, PhysAddrRange, VirtAddr, VirtAddrRange};
use size_disp::SizeDisplay;

use crate::{
    kprintln,
    mem::{pmm, vmm},
};

#[cfg(test)]
mod tests;

/// The early [`PageAllocator`].
///
/// This type is a wrapper around the global early page allocator implementation. It is **NOT**
/// the implementation itself.
///
/// This allocator assumes identity-mapped physical memory and properly initialized early page
/// allocator.
///
/// Only early VMM code may use this implementation, on the BSP with local interrupts disabled
/// and before AP startup. Calls must not overlap other accesses to the global allocator. VMM must
/// switch to its formal allocator before leaving this boot phase.
pub struct EarlyPageAllocator;

/// Adapts the early allocator to the page-table allocator interface.
impl PageAllocator for EarlyPageAllocator {
    /// Returns the base-2 logarithm of the allocator's page size in bytes.
    fn page_size_shift() -> usize {
        // SAFETY: Early VMM uses this implementation only on the BSP with interrupts disabled,
        // before AP startup. No allocator mutation overlaps this shared borrow.
        unsafe {
            (&raw const EARLY_PAGE_ALLOCATOR)
                .as_ref_unchecked()
                .page_size_shift()
        }
    }

    /// Allocates the first free run, or returns `None` for zero or unavailable pages.
    fn alloc_frames(page_count: usize) -> Option<PhysAddr> {
        // SAFETY: Early VMM uses this implementation only on the BSP with interrupts disabled,
        // before AP startup. Allocation does not reenter the global allocator.
        unsafe {
            (&raw mut EARLY_PAGE_ALLOCATOR)
                .as_mut_unchecked()
                .alloc_frames(page_count)
        }
    }

    /// Releases a live allocation with the address and count returned by allocation.
    ///
    /// All accesses to the frames must have ended. A zero count changes no bits.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is unavailable, the address is unaligned, or the range exceeds the
    /// allocator's range.
    fn dealloc_frames(phys_addr: PhysAddr, page_count: usize) {
        // SAFETY: Early VMM uses this implementation only on the BSP with interrupts disabled,
        // before AP startup. Deallocation does not reenter the global allocator.
        unsafe {
            (&raw mut EARLY_PAGE_ALLOCATOR)
                .as_mut_unchecked()
                .dealloc_frames(phys_addr, page_count);
        }
    }

    /// Returns the identity-mapped virtual address with the same numerical value.
    ///
    /// Does not check mapping availability or the allocation state.
    fn phys_to_virt(addr: PhysAddr) -> VirtAddr {
        VirtAddr::from_usize(addr.as_usize())
    }
}

/// The unsynchronized early page allocator, accessed exclusively during BSP boot.
///
/// Local interrupts remain disabled, APs have not started, and each borrow ends before another
/// access begins. The global access functions and [`EarlyPageAllocator`] require callers
/// to preserve this discipline.
static mut EARLY_PAGE_ALLOCATOR: EarlyPageAllocatorImpl = EarlyPageAllocatorImpl::new_uninit();

/// Initializes the early page allocator from the discovered physical memory regions.
///
/// The BSP calls this once after PMM discovery and VMM layout selection, before allocating early
/// page tables or the BSP stack. The selected range remains `FREE` in the region table.
///
/// # Safety
///
/// The caller must run on the BSP with local interrupts disabled, before starting APs, and exclude
/// every other access to the global allocator until this call returns.
///
/// # Panics
///
/// Panics if PMM or the VMM layout is unavailable, no free region can hold the allocator's pages,
/// or the allocator has already been initialized or destroyed.
pub unsafe fn init_early_page_allocator() {
    let page_size_shift = vmm::page_size_shift();
    let range = pmm::lock_read_phys_mem_regions(|regions| {
        find_early_page_allocator_range(regions, page_size_shift)
    })
    .expect("Cannot find early page allocator range");
    kprintln!(
        "Early page allocator:\n  Range: {:#x}\n  Size : {} ({} pages, {} each)\n",
        range,
        (EARLY_PAGE_ALLOCATOR_PAGES << page_size_shift).size_display_wide(),
        EARLY_PAGE_ALLOCATOR_PAGES,
        (1usize << page_size_shift).size_display_wide(),
    );
    // SAFETY: The caller guarantees exclusive BSP access to the global allocator. The selected
    // range is valid and large enough for the allocator's pages.
    unsafe {
        (&raw mut EARLY_PAGE_ALLOCATOR)
            .as_mut_unchecked()
            .init(range.start, page_size_shift);
    }
}

/// Finds the physical memory range for the early page allocator.
///
/// Currently, it finds the highest suitable allocator range in sorted physical memory regions,
/// considers only `FREE` regions, rounds them inwards to whole pages, and takes the allocator's
/// range from the end of the last region with enough space. Returns `None` if no such range exists.
fn find_early_page_allocator_range(
    regions: &[PhysMemoryRegion],
    page_size_shift: usize,
) -> Option<PhysAddrRange> {
    let page_size = 1usize << page_size_shift;
    let total_size = EARLY_PAGE_ALLOCATOR_PAGES << page_size_shift;

    for region in regions.iter().rev() {
        if !region.flags.contains(MemoryRegionFlags::FREE) {
            continue;
        }

        let Some(aligned_range) = region.range.align_inwards(page_size) else {
            continue;
        };

        if aligned_range.size() < total_size {
            continue;
        }

        let current_range =
            PhysAddrRange::from_start_size(aligned_range.end - total_size, total_size);
        return Some(current_range);
    }

    None
}

/// Destroys the early allocator and transfers its allocation record to the caller.
///
/// Returns the live-page bitmap, the base-2 page-size shift, and the allocator's physical base.
/// Each set bit identifies a page that the buddy allocator must preserve as allocated. This does
/// not free frames or remove mappings. No further early allocations are allowed.
///
/// # Safety
///
/// The caller must run on the BSP with local interrupts disabled, before starting APs, and exclude
/// every other access to the global allocator until this call returns.
///
/// # Panics
///
/// Panics if the allocator has not been initialized or has already been destroyed.
pub unsafe fn destroy_early_page_allocator() -> (Bitmap<EARLY_PAGE_ALLOCATOR_PAGES>, usize, PhysAddr)
{
    // SAFETY: The caller guarantees exclusive BSP access to the global allocator.
    unsafe { (&raw mut EARLY_PAGE_ALLOCATOR).as_mut_unchecked().destroy() }
}

/// Returns the physical range of the early allocator, including currently unused pages.
///
/// # Safety
///
/// The caller must run on the BSP with local interrupts disabled, before starting APs, and exclude
/// mutations of the global allocator until this call returns.
///
/// # Panics
///
/// Panics if the allocator has not been initialized or has already been destroyed.
#[inline]
pub unsafe fn phys_addr_range() -> PhysAddrRange {
    // SAFETY: The caller excludes mutations of the global allocator during this shared borrow.
    unsafe {
        (&raw const EARLY_PAGE_ALLOCATOR)
            .as_ref_unchecked()
            .phys_addr_range()
    }
}

/// The capacity of the early allocator in base pages.
pub const EARLY_PAGE_ALLOCATOR_PAGES: usize = 512;

/// The implementation of the early page allocator.
#[derive(Debug)]
enum EarlyPageAllocatorImpl {
    /// The allocator is not initialized.
    Uninit,
    /// The allocator is initialized.
    Inited {
        /// A bitmap of the allocator's pages, set while that page belongs to a live allocation.
        bitmap: Bitmap<EARLY_PAGE_ALLOCATOR_PAGES>,
        /// The base-2 logarithm of the selected base page size in bytes.
        page_size_shift: usize,
        /// The page-aligned start of the allocator's physical range.
        base_paddr: PhysAddr,
    },
    /// The allocator has been destroyed.
    Destroyed,
}

/// Construction, allocation, and destruction of the early page allocator.
impl EarlyPageAllocatorImpl {
    /// Creates an uninitialized allocator.
    const fn new_uninit() -> Self {
        Self::Uninit
    }

    /// Initializes the allocator over a page-aligned, available physical range.
    ///
    /// # Safety
    ///
    /// The caller must ensure that there are at least [`EARLY_PAGE_ALLOCATOR_PAGES`] consecutive
    /// available pages at `base_paddr`.
    ///
    /// # Panics
    ///
    /// Panics if the allocator has already been initialized or destroyed.
    unsafe fn init(&mut self, base_paddr: PhysAddr, page_size_shift: usize) {
        if !matches!(self, Self::Uninit) {
            bug!("Early page allocator already initialized");
        }

        *self = Self::Inited {
            bitmap: Bitmap::new(),
            page_size_shift,
            base_paddr,
        };
    }

    /// Destroys the allocator and returns its live-page bitmap, page-size shift, and physical base.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is uninitialized or has already been destroyed.
    fn destroy(&mut self) -> (Bitmap<EARLY_PAGE_ALLOCATOR_PAGES>, usize, PhysAddr) {
        let original_value = core::mem::replace(self, Self::Destroyed);

        match original_value {
            Self::Inited {
                bitmap,
                page_size_shift,
                base_paddr,
            } => (bitmap, page_size_shift, base_paddr),
            Self::Uninit => bug!("Early page allocator not initialized"),
            Self::Destroyed => bug!("Early page allocator already destroyed"),
        }
    }

    /// Allocates a contiguous run of `page_count` free physical frames.
    ///
    /// Returns `None` for a zero count or when such an allocation is not possible.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is uninitialized or destroyed.
    fn alloc_frames(&mut self, page_count: usize) -> Option<PhysAddr> {
        let (bitmap, page_size_shift, base_paddr) = self.assert_inited_mut();

        let mut start_index = 0;
        for index in 0..EARLY_PAGE_ALLOCATOR_PAGES {
            if bitmap.get(index) {
                start_index = index + 1;
            } else if index - start_index + 1 == page_count {
                for page in start_index..=index {
                    bitmap.set(page, true);
                }
                return Some(base_paddr + (start_index << page_size_shift));
            }
        }

        None
    }

    /// Deallocates a contiguous run of `page_count` physical frames starting at `addr`.
    ///
    /// The address range must be within the allocator's range. The specified range may not match
    /// the original allocation exactly.
    ///
    /// # Panics
    ///
    /// Panics before changing the bitmap if the allocator is unavailable, `addr` is not
    /// page-aligned, or the range is not wholly inside the allocator's range. A zero-length range
    /// may start at its end.
    fn dealloc_frames(&mut self, addr: PhysAddr, page_count: usize) {
        let (bitmap, page_size_shift, base_paddr) = self.assert_inited_mut();
        assert!(
            addr.is_aligned(1usize << page_size_shift),
            "unaligned early frame address"
        );
        assert!(
            addr >= base_paddr,
            "early frame address below allocator range"
        );
        let start_index = (addr - base_paddr) >> page_size_shift;
        assert!(
            start_index <= EARLY_PAGE_ALLOCATOR_PAGES
                && page_count <= EARLY_PAGE_ALLOCATOR_PAGES - start_index,
            "early frame range outside allocator range"
        );

        for index in start_index..start_index + page_count {
            bitmap.set(index, false);
        }
    }

    /// Returns the physical range of all pages in the initialized allocator.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is uninitialized or destroyed.
    fn phys_addr_range(&self) -> PhysAddrRange {
        let (_, page_shift, base_paddr) = self.assert_inited();

        PhysAddrRange::from_start_size(base_paddr, EARLY_PAGE_ALLOCATOR_PAGES << page_shift)
    }

    /// Returns the base-2 logarithm of the initialized allocator's page size in bytes.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is uninitialized or destroyed.
    fn page_size_shift(&self) -> usize {
        let (_, page_shift, _) = self.assert_inited();
        page_shift
    }

    /// Asserts that the allocator is initialized and returns a reference to the bitmap, the
    /// page-size shift, and the physical base.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is uninitialized or destroyed.
    fn assert_inited(&self) -> (&Bitmap<EARLY_PAGE_ALLOCATOR_PAGES>, usize, PhysAddr) {
        match self {
            Self::Uninit => panic!("Early page allocator not initialized"),
            Self::Inited {
                bitmap,
                page_size_shift,
                base_paddr,
            } => (bitmap, *page_size_shift, *base_paddr),
            Self::Destroyed => panic!("Early page allocator destroyed"),
        }
    }

    /// Asserts that the allocator is initialized and returns a mutable reference to the bitmap, the
    /// page-size shift, and the physical base.
    ///
    /// # Panics
    ///
    /// Panics if the allocator is uninitialized or destroyed.
    fn assert_inited_mut(&mut self) -> (&mut Bitmap<EARLY_PAGE_ALLOCATOR_PAGES>, usize, PhysAddr) {
        match self {
            Self::Uninit => panic!("Early page allocator not initialized"),
            Self::Inited {
                bitmap,
                page_size_shift,
                base_paddr,
            } => (bitmap, *page_size_shift, *base_paddr),
            Self::Destroyed => panic!("Early page allocator destroyed"),
        }
    }
}

/// The result of a early vmalloc allocation.
///
/// Returned by [`early_vmalloc`], should be passed to formal vmalloc allocator after its
/// initialization.
#[derive(Debug, Clone, Copy)]
pub struct EarlyVMAllocResult {
    /// The entire virtual range, including guard pages on both sides of the usable pages.
    pub full_range: VirtAddrRange,
    /// The usable virtual range, excluding guards, with the same size as [`Self::pa_range`].
    pub alloc_range: VirtAddrRange,
    /// The contiguous physical frames backing the usable virtual pages.
    pub pa_range: PhysAddrRange,
}

/// Allocates a contiguous run of physical frames for the specified vmalloc-compatible virtual
/// address range.
///
/// This function is the naive, early-stage version of the vmalloc allocator.
///
/// `base` must be page-aligned and `frame_count` must be nonzero. The complete virtual range must
/// fit at `base` and be available for the caller to map. `guard_count` is the number of unmapped
/// pages on each side. Returns `None` if the physical allocation cannot be satisfied.
///
/// # Panics
///
/// Panics if the allocator is unavailable. Debug builds also check alignment and a nonzero frame
/// count.
fn early_vmalloc(
    allocator: &mut EarlyPageAllocatorImpl,
    base: VirtAddr,
    frame_count: usize,
    guard_count: usize,
) -> Option<EarlyVMAllocResult> {
    let page_size = 1usize << allocator.page_size_shift();

    debug_assert!(base.is_aligned(page_size));
    debug_assert!(frame_count > 0);

    let guard_start = base;
    let real_start = guard_start + guard_count * page_size;
    let real_end = real_start + frame_count * page_size;
    let guard_end = real_end + guard_count * page_size;

    let full_range = VirtAddrRange::new(guard_start, guard_end);
    let alloc_range = VirtAddrRange::new(real_start, real_end);

    let start_pa = allocator.alloc_frames(frame_count)?;
    let pa_range = PhysAddrRange::from_start_size(start_pa, frame_count * page_size);

    Some(EarlyVMAllocResult {
        full_range,
        alloc_range,
        pa_range,
    })
}

/// The BSP stack.
///
/// It's allocated with the early vmalloc allocator, should be passed to formal vmalloc allocator
/// after its initialization.
static BSP_STACK: LazyInit<EarlyVMAllocResult> = LazyInit::new();

/// The requested usable size of the BSP startup stack in bytes, excluding guard pages.
pub const BSP_STACK_SIZE: usize = 64 * 1024;

/// Allocates and records the BSP stack.
///
/// The BSP calls this once after early allocator initialization and before switching stacks.
/// `base` must be the page-aligned start of an available virtual range large enough for the
/// stack and its guards. The usable stack size is [`BSP_STACK_SIZE`] rounded up to whole pages.
/// The caller must map only the usable pages before using the stack.
///
/// # Safety
///
/// The caller must run on the BSP with local interrupts disabled, before starting APs, and exclude
/// every other access to the global allocator until this call returns.
///
/// # Panics
///
/// Panics if the VMM layout or early allocator is unavailable, physical memory is exhausted, or the
/// stack record has already been initialized.
pub unsafe fn init_bsp_stack(base: VirtAddr) {
    let bsp_stack_pages = vmm::page_count_for_bytes(BSP_STACK_SIZE);
    // SAFETY: The caller guarantees exclusive BSP access to the global allocator.
    let stack = unsafe {
        early_vmalloc(
            (&raw mut EARLY_PAGE_ALLOCATOR).as_mut_unchecked(),
            base,
            bsp_stack_pages,
            1,
        )
    }
    .expect("failed to allocate kernel stack for the BSP");
    BSP_STACK.init_once(stack);
}

/// Returns the BSP stack's early vmalloc record.
///
/// # Panics
///
/// Panics before [`init_bsp_stack`] has initialized the stack record.
pub fn bsp_stack() -> EarlyVMAllocResult {
    *BSP_STACK
}

/// Returns the BSP stack's early vmalloc record, or `None` before stack initialization.
///
/// Used by address translation while boot initialization may still be in progress.
pub fn try_bsp_stack() -> Option<EarlyVMAllocResult> {
    BSP_STACK.get().copied()
}
