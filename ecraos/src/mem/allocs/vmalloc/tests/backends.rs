//! Independent vmalloc backends with observable frame and mapping lifetimes.

use alloc::{vec, vec::Vec};
use core::cell::{Cell, RefCell};
use std::{
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread_local,
};

use expalloc_trait::PageAllocator;
use expt::{opaque::PageTableAction, pte::MappingFlags};
use memory_addr::{PhysAddr, VirtAddr, pa, va_range};

use super::super::{Mapper, MappingBatch, MappingBatchError, VMAllocError, VMAllocator};

/// The physical allocator used by each host test thread.
pub struct Pages<const SHIFT: usize>;

thread_local! {
    /// Free frames. Tests can exhaust the pool midway through an allocation.
    static FREE: RefCell<Vec<PhysAddr>> = const { RefCell::new(Vec::new()) };
    /// The one frame whose deallocation the test allocator must reject.
    static REJECT_DEALLOC: Cell<Option<PhysAddr>> = const { Cell::new(None) };
}

/// A pool of individually allocated frames without a direct map.
impl<const SHIFT: usize> PageAllocator for Pages<SHIFT> {
    /// Returns the configured frame size shift.
    fn page_size_shift() -> usize {
        SHIFT
    }

    /// Removes one frame from the pool.
    fn alloc_frames(count: usize) -> Option<PhysAddr> {
        assert_eq!(count, 1);
        FREE.with_borrow_mut(Vec::pop)
    }

    /// Returns a frame to the same pool.
    fn dealloc_frames(address: PhysAddr, count: usize) {
        assert_eq!(count, 1);
        FREE.with_borrow_mut(|free| free.push(address));
    }

    /// Simulates rejection by a physical allocator after the mapping has been removed.
    fn try_dealloc_frame(address: PhysAddr) -> bool {
        if REJECT_DEALLOC.get() == Some(address) {
            return false;
        }
        Self::dealloc_frame(address);
        true
    }

    /// Rejects any attempt to access the frames via the kernel direct map.
    fn phys_to_virt(_: PhysAddr) -> VirtAddr {
        unreachable!()
    }
}

/// A page table that can report an error after installing the first mapping.
#[derive(Default)]
pub struct Table<const SHIFT: usize> {
    /// Virtual and physical base addresses of live pages.
    entries: Mutex<Vec<(VirtAddr, PhysAddr)>>,
    /// Rejects the next batch before any action reaches the table.
    reject: AtomicBool,
    /// Whether to stop after the first page change.
    fail: bool,
}

/// Starts a batch that borrows this table for the duration of the update.
impl<const SHIFT: usize> Mapper for Table<SHIFT> {
    /// Returns the configured mapping granule shift.
    fn page_size_shift(&self) -> usize {
        SHIFT
    }

    /// Keeps the changes scoped to this table.
    fn begin(&self) -> Result<impl MappingBatch + '_, VMAllocError> {
        Ok(self)
    }
}

/// Applies page changes synchronously, with no cached translations.
impl<const SHIFT: usize> MappingBatch for &Table<SHIFT> {
    /// Checks the granule and records only changes requested by the allocator.
    fn apply(
        &mut self,
        actions: impl Iterator<Item = PageTableAction<VirtAddr>>,
    ) -> Result<(), MappingBatchError> {
        if self.reject.swap(false, Ordering::Relaxed) {
            return Err(MappingBatchError::Rejected);
        }
        let mut entries = self.entries.lock().unwrap();
        for action in actions {
            match action {
                PageTableAction::Map {
                    vaddr, paddr, size, ..
                } => {
                    assert_eq!(size, 1 << SHIFT);
                    entries.push((vaddr, paddr));
                }
                PageTableAction::Unmap { vaddr, size } => {
                    assert_eq!(size, 1 << SHIFT);
                    FREE.with_borrow(|free| assert!(free.is_empty()));
                    entries.retain(|&(address, _)| address != vaddr);
                }
            }
            if self.fail {
                return Err(MappingBatchError::Incomplete);
            }
        }
        Ok(())
    }
}

/// A complete reservation lifecycle with owned and external backing and an unmapped hole.
#[test]
fn mixed_backing_deallocates_only_owned_frames_after_unmap() {
    FREE.set(vec![pa!(0x8000)]);
    let allocator =
        VMAllocator::<Pages<13>, Table<13>>::new(va_range!(0x10000..0x20000), Table::default())
            .unwrap();
    let token = allocator.alloc(3, 1).unwrap();
    let flags = MappingFlags::READ;
    allocator
        .map_owned(token, va_range!(0x12000..0x14000), flags)
        .unwrap();
    allocator
        .map_phys_pages(token, va_range!(0x16000..0x18000), &[pa!(0)], flags)
        .unwrap();
    assert_eq!(
        allocator.virt_to_phys(token.range().start + 3),
        Some(pa!(0x8003))
    );
    assert_eq!(allocator.mapper.entries.lock().unwrap().len(), 2);
    allocator.dealloc(token).unwrap();
    assert!(allocator.mapper.entries.lock().unwrap().is_empty());
    FREE.with_borrow(|free| assert_eq!(&**free, &[pa!(0x8000)]));
    assert_eq!(allocator.token_for_addr(token.range().start), None);
}

/// Rejected mappings leave a nonzero subrange available without changing adjacent pages.
#[test]
fn mapping_validates_frame_count_and_occupancy_before_mutation() {
    let limit = va_range!(0x10000..0x1a000);
    let allocator = VMAllocator::<Pages<13>, Table<13>>::new(limit, Table::default()).unwrap();
    let token = allocator.alloc(3, 1).unwrap();
    let range = va_range!(0x14000..0x18000);
    let flags = MappingFlags::READ;
    let frames = [pa!(0x2000), pa!(0x8000), pa!(0xc000)];
    for wrong_count in [&frames[..1], &frames[..3]] {
        assert!(matches!(
            allocator.map_phys_pages(token, range, wrong_count, flags),
            Err(VMAllocError::RangeSizeMismatch)
        ));
    }
    assert!(allocator.mapper.entries.lock().unwrap().is_empty());
    allocator
        .map_phys_pages(token, range, &frames[..2], flags)
        .unwrap();
    assert!(matches!(
        allocator.map_owned(token, token.range(), flags),
        Err(VMAllocError::AlreadyMapped)
    ));
    assert!(matches!(
        allocator.map_phys_pages(token, token.range(), &frames, flags),
        Err(VMAllocError::AlreadyMapped)
    ));
    assert_eq!(allocator.virt_to_phys(token.range().start), None);
    assert_eq!(allocator.virt_to_phys(range.start), Some(frames[0]));
    assert_eq!(
        allocator.virt_to_phys(range.end - 1),
        Some(frames[1] + 8191)
    );
    allocator.dealloc(token).unwrap();
}

/// Unmapping the last live page keeps both guards until deallocation, even with no mappings left.
#[test]
fn unmap_keeps_guards_until_dealloc() {
    let limit = va_range!(0x10000..0x16000);
    let allocator = VMAllocator::<Pages<13>, Table<13>>::new(limit, Table::default()).unwrap();
    let token = allocator
        .alloc_and_map_phys_pages(1, &[pa!(0)], MappingFlags::READ)
        .unwrap();
    allocator.unmap(token, token.range()).unwrap();
    assert!(allocator.mapper.entries.lock().unwrap().is_empty());
    assert_eq!(allocator.token_for_addr(limit.start), Some(token));
    assert_eq!(allocator.token_for_addr(limit.end - 1), Some(token));
    assert!(matches!(
        allocator.alloc(1, 0),
        Err(VMAllocError::NoFreeRange)
    ));
    allocator.dealloc(token).unwrap();
    assert_eq!(allocator.alloc(3, 0).unwrap().range(), limit);
}

/// A short allocation rolls back before mapping. A partial mapping retains both frames.
#[test]
fn rollback_ends_when_the_mapper_starts_changing_pages() {
    let table = Table {
        fail: true,
        ..Table::default()
    };
    let limit = va_range!(0x10000..0x14000);
    let allocator = VMAllocator::<Pages<13>, Table<13>>::new(limit, table).unwrap();
    let allocate = || allocator.alloc_and_map_owned(2, 0, MappingFlags::READ);
    FREE.set(vec![pa!(0x4000)]);
    assert!(matches!(allocate(), Err(VMAllocError::AllocationError)));
    assert_eq!(allocator.token_for_addr(limit.start), None);
    assert!(allocator.mapper.entries.lock().unwrap().is_empty());
    FREE.with_borrow_mut(|free| free.push(pa!(0x6000)));
    assert!(matches!(allocate(), Err(VMAllocError::MappingIncomplete)));
    let token = allocator.token_for_addr(limit.start).unwrap();
    assert_eq!(allocator.virt_to_phys(limit.start), None);
    assert!(matches!(
        allocator.dealloc(token),
        Err(VMAllocError::Quarantined)
    ));
    FREE.with_borrow(|free| assert!(free.is_empty()));
}

/// Equal local IDs and addresses in different tables must not make tokens interchangeable.
#[test]
fn separate_address_spaces_reject_each_others_tokens() {
    let limit = va_range!(0x10000..0x14000);
    let create = || VMAllocator::<Pages<13>, Table<13>>::new(limit, Table::default()).unwrap();
    let a = create();
    let b = create();
    let first = a.alloc(1, 0).unwrap();
    let second = b.alloc(1, 0).unwrap();
    assert_eq!(first.id(), second.id());
    assert_eq!(first.full_range(), second.full_range());
    assert!(matches!(b.dealloc(first), Err(VMAllocError::InvalidToken)));
    assert_eq!(b.token_for_addr(limit.start), Some(second));
}

/// The two backends must agree on how many bytes each page covers.
#[test]
fn mismatched_page_sizes_are_rejected() {
    let limit = va_range!(0x10000..0x14000);
    assert!(matches!(
        VMAllocator::<Pages<12>, Table<13>>::new(limit, Table::default()),
        Err(VMAllocError::InvalidPageSize)
    ));
}

/// Rejecting the first frame still returns the other frames and removes the reservation.
#[test]
fn rejected_frame_does_not_stop_deallocation() {
    let limit = va_range!(0x10000..0x16000);
    let allocator = VMAllocator::<Pages<13>, Table<13>>::new(limit, Table::default()).unwrap();
    FREE.set(vec![pa!(0x8000), pa!(0x6000), pa!(0x4000)]);
    let token = allocator
        .alloc_and_map_owned(3, 0, MappingFlags::READ)
        .unwrap();
    REJECT_DEALLOC.set(Some(pa!(0x4000)));
    assert!(matches!(
        allocator.dealloc(token),
        Err(VMAllocError::DeallocationError)
    ));
    assert!(allocator.mapper.entries.lock().unwrap().is_empty());
    assert_eq!(allocator.token_for_addr(limit.start), None);
    let mut returned = FREE.take();
    returned.sort_unstable();
    assert_eq!(returned, [pa!(0x6000), pa!(0x8000)]);
}

/// A rejected batch returns unused frames and restores old mappings without quarantine.
#[test]
fn rejected_batches_can_be_retried() {
    let limit = va_range!(0x10000..0x14000);
    let allocator = VMAllocator::<Pages<13>, Table<13>>::new(limit, Table::default()).unwrap();
    let flags = MappingFlags::READ;
    FREE.set(vec![pa!(0x2000)]);
    allocator.mapper.reject.store(true, Ordering::Relaxed);
    assert!(matches!(
        allocator.alloc_and_map_owned(1, 0, flags),
        Err(VMAllocError::MappingRejected)
    ));
    assert_eq!(allocator.token_for_addr(limit.start), None);
    FREE.with_borrow(|free| assert_eq!(&**free, &[pa!(0x2000)]));
    let token = allocator.alloc_and_map_owned(1, 0, flags).unwrap();
    allocator.mapper.reject.store(true, Ordering::Relaxed);
    assert!(matches!(
        allocator.dealloc(token),
        Err(VMAllocError::MappingRejected)
    ));
    assert_eq!(allocator.virt_to_phys(limit.start), Some(pa!(0x2000)));
    FREE.with_borrow(|free| assert!(free.is_empty()));
    allocator.dealloc(token).unwrap();
    FREE.with_borrow(|free| assert_eq!(&**free, &[pa!(0x2000)]));
    let token = allocator.alloc(1, 0).unwrap();
    allocator.mapper.reject.store(true, Ordering::Relaxed);
    assert!(matches!(
        allocator.map_phys_pages(token, token.range(), &[pa!(0)], flags),
        Err(VMAllocError::MappingRejected)
    ));
    allocator
        .map_phys_pages(token, token.range(), &[pa!(0)], flags)
        .unwrap();
    assert_eq!(FREE.take(), [pa!(0x2000)]);
    allocator.dealloc(token).unwrap();
    FREE.with_borrow(|free| assert!(free.is_empty()));
}
