//! Kernel virtually contiguous memory allocator (vmalloc).
//!
//! The module functions use the kernel's global [`VMAllocator`], which manages the
//! [vmalloc area](crate::mem::vmm#vmalloc-area).
//! For a separate address space, construct [`VMAllocator`] with a physical frame allocator
//! [`P`](expalloc_trait::PageAllocator) and a [`Mapper`] for that address space. The mapper
//! starts a [`MappingBatch`] for each mapping change and completes the required invalidations.
//! Allocating an unmapped reservation, registering a manually constructed reservation and
//! querying addresses need no batch.
//!
//! # Reservations and backing
//!
//! A reservation consists of a usable virtual address range and optional guard pages
//! on each side. Its [`VMAllocToken`] caches both the usable range and the full range including
//! guards. Tokens carry no ownership. [Address lookup](token_for_addr) can recover a token from
//! any address in the reservation.
//!
//! Mapping and deallocation first look up the reservation ID in the receiving allocator.
//! If the ID is absent, they return [`VMAllocError::NotAllocated`], even after address reuse.
//! If the ID exists but the issuing allocator or either cached range differs from the record,
//! they return [`VMAllocError::InvalidToken`]. Virtual range bounds and physical addresses must
//! be aligned to the active base page size.
//!
//! Use [`alloc`](fn@alloc) to allocate virtual space and [`map_owned`] to back it with newly
//! allocated frames, or [`alloc_and_map_owned`] to do both. Map caller-owned frames with
//! [`map_phys_pages`] or [`map_phys_range`]. [`unmap`] removes backing without deallocating the
//! reservation. [`dealloc`] unmaps all remaining pages and deallocates the entire reservation,
//! including guards. Both operations deallocate only frames owned by the allocator.
//!
//! # Mapping changes and failures
//!
//! The caller must stop and wait for all accesses to the affected pages before changing a
//! mapping. For the kernel mapper, once the calling CPU is ready to receive IPIs, mapping
//! changes require local interrupts to be enabled. During CPU startup, if other CPUs can
//! receive IPIs but local interrupts are disabled, only new private mappings are allowed.
//! The kernel rejects the entire batch if it contains an unmap.
//!
//! [`VMAllocError::MappingRejected`] means the mapper made no changes. The allocator restores
//! the previous page records and returns any newly allocated frames.
//!
//! [`VMAllocError::MappingIncomplete`] means a change may have taken effect, even if only an
//! earlier action in a mixed batch succeeded. The allocator quarantines the entire reservation
//! and retains its backing. Further updates return [`VMAllocError::Quarantined`]. Do not use the
//! reservation again or deallocate caller-owned frames that might still be mapped.
//!
//! Unmapping a page in a registered reservation can split a huge page that extends beyond the
//! reservation. Invalidation must complete even if the reservation itself is quarantined. The
//! kernel panics if it cannot complete that invalidation.
//!
//! # Lock order
//!
//! 1. Begin a batch through [`Mapper::begin`]. The kernel mapper acquires a
//!    [`MappingTransaction`](crate::mem::vmm::MappingTransaction) here. Skip this step for
//!    operations that only access reservation records.
//! 2. Take the allocator's `update_lock` once for the entire update, including any rollback.
//!    This disables preemption but leaves interrupts as they were. With interrupts disabled,
//!    contention returns [`VMAllocError::UpdateBusy`] instead of waiting for an updater that
//!    may need this CPU to handle an IPI.
//! 3. Lock `reservations` only to read or change records. Both modes disable local interrupts.
//!    Unlock it before allocating or deallocating frames, editing page tables or waiting for TLB
//!    invalidation. Reacquire it to publish the result. Never start another update while holding
//!    either lock.
//!
//! Address queries take only `reservations` for reading. While a mapping change is pending, the
//! reservation remains visible, but [`virt_to_phys`] skips the affected pages.
//!
//! A single lock could replace both if it supported downgrading a writer to a unique upgradable
//! reader during external work, then upgrading it back to a writer. Other writers must stay out
//! throughout. Waiting writers must still service IPIs, and interrupt handlers must be able to
//! read the records while the interrupted updater holds the upgradable read guard.

// TODO: Fix the RISC-V deadlock when heap allocation fails with `reservations` write-locked.
// The global allocator logs the failure, and the SBI console translates its stack buffer to a
// physical address. On a vmalloc stack, translation tries to read `reservations` again.

use alloc::boxed::Box;

use ecraldr_base::PhysAddrRange;
use expt::pte::MappingFlags;
use lazyinit::LazyInit;
use log::info;
use memory_addr::{PhysAddr, VirtAddr, VirtAddrRange};

mod allocator;
mod error;
#[cfg(feature = "foundation-test")]
mod foundation;
mod kernel;
mod mapper;
mod reservation;
#[cfg(test)]
mod tests;
mod token;
mod update;
mod validation;

pub use allocator::VMAllocator;
pub use error::VMAllocError;
#[cfg(feature = "foundation-test")]
pub(crate) use foundation::{replace_for_foundation, reservation_state};
use kernel::{KernelAllocator, KernelMapper};
pub use mapper::{Mapper, MappingBatch, MappingBatchError};
#[cfg(test)]
pub(crate) use tests::test_tokens;
pub use token::VMAllocToken;

/// Internal name used by the TLB smoke test.
#[cfg(feature = "foundation-test")]
pub(crate) use self::map_owned as map_alloc;
/// Internal names used by existing kernel stack and per-CPU allocation sites.
pub(crate) use self::{alloc_and_map_owned as alloc_range_and_map_alloc, dealloc as dealloc_range};

/// The kernel's global [`VMAllocator`].
static GLOBAL: LazyInit<KernelAllocator> = LazyInit::new();

/// Initializes the kernel's global [`VMAllocator`].
///
/// The BSP calls this after the heap and formal page tables are available. The kernel mapper
/// supplies the base page size of the active translation mode.
///
/// # Panics
///
/// Panics if the limit is empty, reversed or unaligned, the frame and page sizes differ,
/// allocator IDs are exhausted, or the global instance is already initialized.
pub fn init_global(limit: VirtAddrRange) {
    info!("Initializing VMAllocator...");
    let allocator = KernelAllocator::new(limit, KernelMapper).unwrap();
    GLOBAL.init_once(allocator);
}

/// Returns the kernel's [`VMAllocator`] once the BSP has initialized it.
fn global() -> Result<&'static KernelAllocator, VMAllocError> {
    GLOBAL.get().ok_or(VMAllocError::NotInitialized)
}

/// Allocates `count` unmapped usable pages and `guards` guard pages on each side.
///
/// Pass the returned token to [`dealloc`] even if the reservation was never mapped.
pub fn alloc(count: usize, guards: usize) -> Result<VMAllocToken, VMAllocError> {
    global()?.alloc(count, guards)
}

/// Registers a manually constructed reservation backed by a contiguous physical range.
///
/// Boot uses this to register the BSP stack reservation. Returns the reservation's token.
/// See [`VMAllocator::register_external_range`] for the mapping requirements.
pub fn register_external_range(
    full: VirtAddrRange,
    range: VirtAddrRange,
    physical: PhysAddrRange,
    flags: MappingFlags,
) -> Result<VMAllocToken, VMAllocError> {
    global()?.register_external_range(full, range, physical, flags)
}

/// Registers a manually constructed reservation backed by a list of external frames.
///
/// See [`VMAllocator::register_external_pages`] for the mapping and guard page requirements.
/// Returns the token for the registered reservation. The caller retains ownership of the frames.
pub fn register_external_pages(
    full: VirtAddrRange,
    range: VirtAddrRange,
    frames: Box<[PhysAddr]>,
    flags: MappingFlags,
) -> Result<VMAllocToken, VMAllocError> {
    global()?.register_external_pages(full, range, frames, flags)
}

/// Looks up a physical address in the kernel's reservation records, including the frame offset.
///
/// Returns [`None`] before initialization and for addresses outside published mappings, including
/// guards, pending pages and quarantined reservations. The lookup does not pin the mapping.
pub fn virt_to_phys(address: VirtAddr) -> Option<PhysAddr> {
    GLOBAL.get()?.virt_to_phys(address)
}

/// Recovers the token for the reservation containing an address, including a guard page.
///
/// Quarantined reservations remain discoverable. Returns [`None`] before initialization or if no
/// reservation contains the address. The result does not pin the reservation.
pub fn token_for_addr(address: VirtAddr) -> Option<VMAllocToken> {
    GLOBAL.get()?.token_for_addr(address)
}

/// Calls [`VMAllocator::alloc_and_map_owned`] on the kernel's global instance.
pub fn alloc_and_map_owned(
    count: usize,
    guards: usize,
    flags: MappingFlags,
) -> Result<VMAllocToken, VMAllocError> {
    global()?.alloc_and_map_owned(count, guards, flags)
}

/// Calls [`VMAllocator::map_owned`] on the kernel's global instance.
pub fn map_owned(
    token: VMAllocToken,
    range: VirtAddrRange,
    flags: MappingFlags,
) -> Result<(), VMAllocError> {
    global()?.map_owned(token, range, flags)
}

/// Calls [`VMAllocator::map_phys_pages`] on the kernel's global instance.
pub fn map_phys_pages(
    token: VMAllocToken,
    range: VirtAddrRange,
    frames: &[PhysAddr],
    flags: MappingFlags,
) -> Result<(), VMAllocError> {
    global()?.map_phys_pages(token, range, frames, flags)
}

/// Calls [`VMAllocator::map_phys_range`] on the kernel's global instance.
pub fn map_phys_range(
    token: VMAllocToken,
    range: VirtAddrRange,
    physical: PhysAddrRange,
    flags: MappingFlags,
) -> Result<(), VMAllocError> {
    global()?.map_phys_range(token, range, physical, flags)
}

/// Calls [`VMAllocator::alloc_and_map_phys_pages`] on the kernel's global instance.
pub fn alloc_and_map_phys_pages(
    guards: usize,
    frames: &[PhysAddr],
    flags: MappingFlags,
) -> Result<VMAllocToken, VMAllocError> {
    global()?.alloc_and_map_phys_pages(guards, frames, flags)
}

/// Calls [`VMAllocator::alloc_and_map_phys_range`] on the kernel's global instance.
pub fn alloc_and_map_phys_range(
    guards: usize,
    physical: PhysAddrRange,
    flags: MappingFlags,
) -> Result<VMAllocToken, VMAllocError> {
    global()?.alloc_and_map_phys_range(guards, physical, flags)
}

/// Calls [`VMAllocator::unmap`] on the kernel's global instance.
pub fn unmap(token: VMAllocToken, range: VirtAddrRange) -> Result<(), VMAllocError> {
    global()?.unmap(token, range)
}

/// Calls [`VMAllocator::dealloc`] on the kernel's global instance.
pub fn dealloc(token: VMAllocToken) -> Result<(), VMAllocError> {
    global()?.dealloc(token)
}
