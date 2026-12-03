//! Kernel heap allocator.
//!
//! This module provides the heap allocator for ecraOS, as Rust's `#[global_allocator]`.
//!
//! The heap allocator uses per-CPU slab allocators (from [`exslab`]) for small objects whose size
//! and alignment both equal or less than [`SLAB_MAX_SIZE`] (2048 bytes). Large objects, whose size
//! or alignment is larger than [`SLAB_MAX_SIZE`], use contiguous frames from [`palloc`]. Both paths
//! return addresses in the direct mapping area.
//!
//! # Per-CPU allocator and object ownership
//!
//! Each CPU has its own slab allocator.
//!
//! Small objects are always allocated with the local allocator, which is their **owner**. When
//! deallocating a small object, if its owner is the local allocator of the current CPU, the
//! deallocation is performed locally and synchronously. Otherwise, the deallocation is performed
//! remotely and asynchronously by putting it into the remote free list of the slab page containing
//! it. Its owner will drain the remote free list the next time that slab is used.
//!
//! Large objects are always allocated with the physical page allocator on the current CPU.
//!
//! Preemption and local interrupts are disabled when necessary to prevent concurrent local malloc
//! operations or task migrations.
//!
//! # Initialization
//!
//! The boot code calls [`init_malloc_current_cpu`] on each CPU before it uses the heap. The
//! physical page allocator and the kernel direct map must already be ready. No frames are allocated
//! during initialization.

use core::{
    alloc::{GlobalAlloc, Layout},
    ptr::{self, NonNull},
};

use expanic::UnwrapOrBug;
use expercpu::def_percpu;
use exslab::{
    AllocResult, SizeClass, SlabAllocResult, SlabAllocator, SlabDeallocResult,
    size_class::SLAB_MAX_SIZE,
};
use exspin::{NoPreemptIrqSave, SpinNoIrq};
use lazyinit::LazyInit;
use log::{error, info};
use memory_addr::{VirtAddr, pa, va};

use crate::{
    mem::{allocs::palloc, vmm},
    mp,
};

/// Per-CPU slab allocator.
#[def_percpu]
static CURRENT_SLAB: LazyInit<PerCpuSlab> = LazyInit::new();

/// A CPU's slab allocator and locally cached CPU ID.
struct PerCpuSlab {
    /// The logical CPU ID cached for simplicity.
    cpu_id: u16,
    /// The caches and the lock that serializes their local operations.
    inner: SpinNoIrq<SlabAllocator>,
}

/// Operations on the locked slab caches of one CPU.
impl PerCpuSlab {
    /// Creates a slab allocator for the given CPU and kernel base page size.
    ///
    /// # Panics
    ///
    /// Panics if [`SlabAllocator`] does not support the page size.
    fn new(cpu_id: u16, page_size: usize) -> Self {
        Self {
            cpu_id,
            inner: SpinNoIrq::new(
                SlabAllocator::new(page_size).expect_or_bug("unsupported slab hardware page size"),
            ),
        }
    }

    /// Allocates an object or reports how many pages its size class needs before retrying.
    fn alloc(&self, layout: Layout) -> AllocResult<SlabAllocResult> {
        self.inner.lock().alloc(layout)
    }

    /// Registers a slab to the slab allocator.
    ///
    /// # Safety
    ///
    /// `base` must identify exclusive, writable slab memory of the exact span required for
    /// `size_class`, aligned to that span. Keep the mapping valid until the slab allocator returns
    /// the slab or all its users have finished.
    unsafe fn add_slab(&self, size_class: SizeClass, base: VirtAddr) -> AllocResult {
        // SAFETY: The caller guarantees that the supplied frames are valid slab memory.
        unsafe { self.inner.lock().add_slab(size_class, base, self.cpu_id) }
    }

    /// Deallocates an object and reports frames to deallocate if the slab allocator detaches it.
    ///
    /// # Safety
    ///
    /// `ptr` must identify a live object from this allocator. Deallocate it once with its
    /// original `layout`.
    unsafe fn dealloc_local(&self, ptr: NonNull<u8>, layout: Layout) -> SlabDeallocResult {
        // SAFETY: The caller upholds the local deallocation contract.
        unsafe { self.inner.lock().dealloc(ptr, layout) }
    }
}

/// Runs a callback on the local slab allocator, with preemption and local interrupts disabled.
///
/// # Panics
///
/// Panics if the local slab allocator is not initialized.
fn with_current_slab<R>(f: impl FnOnce(&PerCpuSlab) -> R) -> R {
    let _guard = NoPreemptIrqSave::new();
    CURRENT_SLAB.with_current(|slot| f(&*slot))
}

/// Initializes the current CPU's local slab allocator.
///
/// Should be called during CPU startup after the per-CPU storage and the logical CPU identifier are
/// ready, with local interrupts disabled. The BSP calls this after [`palloc::init_palloc`].
/// APs call this before enabling interrupts or entering the scheduler.
///
/// # Panics
///
/// Panics if the local slab allocator is already initialized, the logical CPU identifier does not
/// fit in a slab header, or the VMM page size is unavailable or unsupported by [`SlabAllocator`].
pub fn init_malloc_current_cpu() {
    let cpu_id = mp::current_cpu_id();
    let slab_cpu_id = u16::try_from(cpu_id.into_repr()).expect("CPU id exceeds slab owner range");

    CURRENT_SLAB.with_current(|slot| {
        slot.init_once(PerCpuSlab::new(slab_cpu_id, vmm::page_size()));
    });
    info!("Small object allocator initialized for CPU {}", cpu_id);
}

/// Returns whether an allocation or deallocation with the given `layout` should use the slab
/// allocator or the physical page allocator directly.
fn uses_slab(layout: Layout) -> bool {
    layout.size().max(layout.align()) <= SLAB_MAX_SIZE
}

/// Allocates contiguous backing frames for a slab or large object.
///
/// Returns the base address in the direct mapping area. The physical page allocator raises `align`
/// to the base page size if it is smaller.
fn alloc_backing_frames(pages: usize, align: usize) -> exbuddy::BuddyResult<VirtAddr> {
    palloc::alloc_frames(pages, align)
        .map(|addr| va!(vmm::direct_mapping_offset() + addr.as_usize()))
}

/// Deallocates the backing frames of a slab or large object.
///
/// The arguments must match the original allocation exactly.
///
/// # Panics
///
/// Panics if the physical page allocator rejects the deallocation.
fn dealloc_backing_frames(base: VirtAddr, pages: usize) {
    let addr = pa!(base.as_usize() - vmm::direct_mapping_offset());
    palloc::dealloc_frames(addr, pages).expect_or_bug("failed to deallocate heap backing frames");
}

/// Allocates an object from the local slab allocator, obtaining backing frames when needed.
///
/// Returns null if the allocation fails or the backing frames cannot be allocated and registered
/// to the slab allocator.
///
/// This function acquires and holds the slab allocator's lock only when allocating objects from it
/// or adding slabs to it. This function does not hold the locks of the physical page allocator and
/// the local slab allocator simultaneously.
fn alloc_small_object(layout: Layout) -> *mut u8 {
    let page_size = vmm::page_size();

    loop {
        match with_current_slab(|slab| slab.alloc(layout)) {
            Ok(SlabAllocResult::Allocated(ptr)) => return ptr.as_ptr(),
            Ok(SlabAllocResult::NeedsSlab { size_class, pages }) => {
                let span = pages * page_size;

                let base = match alloc_backing_frames(pages, span) {
                    Ok(base) => base,
                    Err(e) => {
                        error!("failed to allocate backing frames for small object: {}", e);
                        return ptr::null_mut();
                    }
                };

                // SAFETY: palloc exclusively supplies the requested writable frames. The direct
                // mapping preserves whole-slab alignment and keeps the frames mapped while cached.
                let add_result =
                    with_current_slab(|slab| unsafe { slab.add_slab(size_class, base) });
                if let Err(e) = add_result {
                    error!("failed to register slab for small object: {}", e);
                    dealloc_backing_frames(base, pages);
                    return ptr::null_mut();
                }
            }
            Err(e) => {
                error!("failed to allocate small object: {}", e);
                return ptr::null_mut();
            }
        }
    }
}

/// Returns the number of backing frames for a large object.
///
/// Uses the larger one of the object's size and alignment, rounded up to the base page size.
fn large_object_frame_count(layout: Layout) -> usize {
    vmm::page_count_for_bytes(layout.size().max(layout.align()))
}

/// Deallocates an object to its owner slab allocator.
///
/// If the object is owned by the local slab allocator, it is deallocated locally and synchronously.
/// Otherwise, if the object is owned by a remote slab allocator, it is deallocated remotely and
/// asynchronously.
///
/// If the local cache detaches a slab, its frames are deallocated after dropping the cache lock.
/// This function does not hold the locks of the physical page allocator and the local slab
/// allocator simultaneously.
///
/// # Safety
///
/// `ptr` must be a live allocation from the slab path. Deallocate it once with its original
/// `layout`, after all accesses to the object have finished.
unsafe fn dealloc_small_object(ptr: *mut u8, layout: Layout) {
    let page_size = vmm::page_size();
    // SAFETY: GlobalAlloc promises a non-null live allocation with its original layout.
    let nn_ptr = unsafe { NonNull::new_unchecked(ptr) };
    // SAFETY: The live object keeps the slab mapped. Its original layout and the VMM page size
    // locate the header, whose owner field is immutable after registration.
    let owner_cpu = unsafe { SlabAllocator::owner_cpu(nn_ptr, layout, page_size) }
        .expect_or_bug("cannot locate slab owner for slab object deallocation");

    let local_result = with_current_slab(|slab| {
        if owner_cpu == slab.cpu_id {
            // SAFETY: The guard pins this CPU from the owner check through local deallocation.
            Some(unsafe { slab.dealloc_local(nn_ptr, layout) })
        } else {
            None
        }
    });
    match local_result {
        Some(SlabDeallocResult::Done) => {}
        Some(SlabDeallocResult::FreeSlab { base, pages }) => {
            dealloc_backing_frames(base, pages);
        }
        None => {
            // SAFETY: The live slot keeps the mapped slab valid until publication. The original
            // layout and VMM page size identify its geometry, and publication consumes the slot.
            unsafe { SlabAllocator::remote_free_object(nn_ptr, layout, page_size) }
                .expect_or_bug("cannot deallocate slab object remotely");
        }
    }
}

/// The Rust global allocator implementation of ecraOS.
struct GlobalAllocImpl;

// SAFETY: Both paths provide exclusive storage with the requested size and alignment. The same
// layout selects the original path and backing span when the caller deallocates the object.
/// Rust Global allocator implementation.
unsafe impl GlobalAlloc for GlobalAllocImpl {
    /// Allocates an object from the local slab allocator or contiguous physical frames according to
    /// its `layout`.
    ///
    /// # Safety
    ///
    /// The caller must uphold the [`GlobalAlloc::alloc`] contract for the requested layout.
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if uses_slab(layout) {
            alloc_small_object(layout)
        } else {
            alloc_backing_frames(large_object_frame_count(layout), layout.align())
                .map_or(ptr::null_mut(), VirtAddr::as_mut_ptr)
        }
    }

    /// Deallocates an object, using its owner slab allocator or the physical page allocator,
    /// according to its `layout`.
    ///
    /// # Safety
    ///
    /// The caller must uphold the [`GlobalAlloc::dealloc`] contract for the pointer and layout.
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if uses_slab(layout) {
            // SAFETY: The GlobalAlloc caller must provide a live pointer and matching layout.
            unsafe { dealloc_small_object(ptr, layout) }
        } else {
            dealloc_backing_frames(
                VirtAddr::from_mut_ptr_of(ptr),
                large_object_frame_count(layout),
            );
        }
    }
}

/// Rust Global allocator registration.
#[global_allocator]
static GLOBAL_ALLOCATOR: GlobalAllocImpl = GlobalAllocImpl;
