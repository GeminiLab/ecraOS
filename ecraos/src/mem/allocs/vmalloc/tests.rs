//! Host tests for vmalloc reservation and backing metadata.

use alloc::vec;
use std::{sync::mpsc, thread, time::Duration};

use expt::pte::MappingFlags;
use memory_addr::{VirtAddrRange, pa, pa_range, va, va_range};

mod backends;

use super::{
    Mapper, VMAllocError, VMAllocToken, VMAllocator, kernel::KernelMapper, map_phys_pages,
    reservation::PageStatus,
};

/// An isolated allocator with 4 KiB pages for reservation tests.
type TestAllocator = VMAllocator<backends::Pages<12>, backends::Table<12>>;

/// A pending update excludes another writer but allows address queries from another CPU.
#[test]
fn readers_can_query_during_an_update() {
    let (allocator, token) = allocator();
    let first = VirtAddrRange::from_start_size(token.range().start, allocator.page_size());
    thread::scope(|scope| {
        let update = allocator.update().unwrap();
        let prepared = update.prepare_unmap(token, Some(first)).unwrap();
        let (tx, rx) = mpsc::channel();
        let allocator = &allocator;
        scope.spawn(move || {
            let observed = (
                allocator.token_for_addr(first.start),
                allocator.virt_to_phys(first.start),
                allocator.virt_to_phys(first.end),
                matches!(allocator.try_update(), Err(VMAllocError::UpdateBusy)),
            );
            tx.send(observed).unwrap();
        });
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (Some(token), None, Some(pa!(0x2000)), true)
        );
        update.finalize_unmap(&prepared);
    });
    assert!(allocator.try_update().is_ok());
}

/// Independent writers allocate distinct pages through shared references to one allocator.
#[test]
fn shared_allocator_serializes_reservations() {
    let allocator =
        TestAllocator::new(va_range!(0x10000..0x50000), backends::Table::default()).unwrap();
    let mut tokens = thread::scope(|scope| {
        let workers = core::array::from_fn::<_, 4, _>(|_| {
            scope.spawn(|| core::array::from_fn::<_, 16, _>(|_| allocator.alloc(1, 0).unwrap()))
        });
        workers.map(|worker| worker.join().unwrap())
    });
    let tokens = tokens.as_flattened_mut();
    tokens.sort_unstable_by_key(|token| token.range().start);
    for pair in tokens.windows(2) {
        assert_eq!(pair[0].range().end, pair[1].range().start);
    }
    for &token in tokens.iter() {
        assert_eq!(allocator.token_for_addr(token.range().start), Some(token));
    }
}

/// Issues distinct tokens from an isolated allocator for the deferred stack deallocation test.
pub fn test_tokens<const N: usize>() -> [VMAllocToken; N] {
    let allocator = TestAllocator::new(
        VirtAddrRange::from_start_size(va!(0x10000), N * 4096),
        backends::Table::default(),
    )
    .unwrap();
    core::array::from_fn(|_| allocator.alloc(1, 0).unwrap())
}

/// Uses the opaque ID as authority and checks cached ranges against the reservation record.
#[test]
fn reservation_tokens_resolve_by_id_and_reject_stale_caches() {
    let allocator =
        TestAllocator::new(va_range!(0x10000..0x20000), backends::Table::default()).unwrap();
    let token = allocator.alloc(2, 1).unwrap();
    assert_eq!(token.range(), va_range!(0x11000..0x13000));
    assert_eq!(token.full_range(), va_range!(0x10000..0x14000));
    for address in [
        token.full_range().start,
        token.range().start + 1,
        token.range().end,
    ] {
        assert_eq!(allocator.token_for_addr(address), Some(token));
    }
    let update = allocator.update().unwrap();
    assert!(update.read().get(token).is_ok());

    for forged in [
        VMAllocToken::new(
            token.allocator_id(),
            token.id(),
            token.full_range(),
            va_range!(0x12000..0x14000),
        ),
        VMAllocToken::new(
            token.allocator_id(),
            token.id(),
            token.range(),
            token.range(),
        ),
    ] {
        assert!(matches!(
            update.prepare_unmap(forged, None),
            Err(VMAllocError::InvalidToken)
        ));
    }

    let prepared = update.prepare_unmap(token, None).unwrap();
    update.finalize_unmap(&prepared);
    let replacement = update.alloc(2, 1).unwrap();
    assert_eq!(replacement.full_range(), token.full_range());
    assert_ne!(replacement.id(), token.id());
    assert!(matches!(
        update.read().get(token),
        Err(VMAllocError::NotAllocated)
    ));
}

/// Rejects a mapping before VMM initialization without querying the page size.
#[test]
fn map_phys_pages_requires_formal_page_tables() {
    let allocator =
        TestAllocator::new(va_range!(0x10000..0x20000), backends::Table::default()).unwrap();
    let token = allocator.alloc(1, 0).unwrap();
    assert!(matches!(
        map_phys_pages(token, token.range(), &[pa!(0)], MappingFlags::READ),
        Err(VMAllocError::NotInitialized)
    ));
    assert!(matches!(
        KernelMapper.begin(),
        Err(VMAllocError::MappingRejected)
    ));
}

/// Records boot-style backing at physical zero without mapping either guard.
#[test]
fn registered_external_frames_translate_within_usable_pages() {
    let allocator =
        TestAllocator::new(va_range!(0x10000..0x20000), backends::Table::default()).unwrap();
    let full = va_range!(0x10000..0x14000);
    let usable = va_range!(0x11000..0x13000);
    allocator
        .register_external_range(full, usable, pa_range!(0..0x2000), MappingFlags::READ)
        .unwrap();

    assert_eq!(allocator.virt_to_phys(full.start), None);
    assert_eq!(allocator.virt_to_phys(usable.start), Some(pa!(0)));
    assert_eq!(allocator.virt_to_phys(usable.end - 1), Some(pa!(0x1fff)));
    assert_eq!(allocator.virt_to_phys(usable.end), None);
    assert_eq!(allocator.alloc(1, 0).unwrap().range().start, full.end);
    // Registration does not know the size of the original page-table leaves.
    let token = allocator.token_for_addr(usable.start).unwrap();
    assert!(
        allocator
            .update()
            .unwrap()
            .write()
            .get_mut(token)
            .unwrap()
            .quarantine()
    );
    assert_eq!(allocator.virt_to_phys(usable.start), None);
}

/// Creates an isolated guarded reservation with two recorded pages.
///
/// One frame belongs to the allocator and the other to the caller.
fn allocator() -> (TestAllocator, VMAllocToken) {
    let allocator = TestAllocator::new(
        VirtAddrRange::new(va!(0x10000), va!(0x20000)),
        backends::Table::default(),
    )
    .unwrap();
    let token = allocator.alloc(2, 1).unwrap();
    let size = allocator.page_size();
    let update = allocator.update().unwrap();
    let mut records = update.write();
    let reservation = records.get_mut(token).unwrap();
    let first = VirtAddrRange::from_start_size(token.range().start, size);
    let second = VirtAddrRange::from_start_size(first.end, size);
    for (range, frame, status) in [
        (
            first,
            pa!(0x1000),
            PageStatus::Owned {
                flags: MappingFlags::READ,
            },
        ),
        (
            second,
            pa!(0x2000),
            PageStatus::External {
                flags: MappingFlags::READ,
            },
        ),
    ] {
        let indices = reservation.page_index_range(range, size).unwrap();
        reservation.ensure_unmapped(indices).unwrap();
        reservation.prepare_map(indices, &[frame]);
        reservation.complete_map(indices, status);
    }
    drop(records);
    drop(update);
    (allocator, token)
}

/// Retains resources during prepare and deallocates the complete reservation only at finalize.
///
/// Cleared metadata never reports a live mapping while remote completion is pending.
#[test]
fn success_deallocates_only_after_completion() {
    let (allocator, token) = allocator();
    let update = allocator.update().unwrap();
    let range = token.range();
    let prepared = update.prepare_unmap(token, None).unwrap();
    assert_eq!(
        prepared
            .pages
            .iter()
            .map(|page| page.original.is_owned())
            .collect::<alloc::vec::Vec<_>>(),
        vec![true, false]
    );
    assert_eq!(allocator.virt_to_phys(range.start), None);
    assert!(update.prepare_unmap(token, Some(range)).is_err());
    assert_eq!(allocator.token_for_addr(range.start), Some(token));
    update.finalize_unmap(&prepared);
    assert_eq!(update.alloc(2, 1).unwrap().range(), range);
}

/// Quarantines the entire reservation after an uncertain page-table change.
///
/// Neither a new mapping nor a new allocation can reuse the quarantined pages.
#[test]
fn timeout_and_partial_mutation_retain_resources() {
    let (allocator, token) = allocator();
    let update = allocator.update().unwrap();
    let range = token.range();
    let prepared = update.prepare_unmap(token, None).unwrap();
    assert!(!update.write().expect_mut_by_id(prepared.id).quarantine());
    assert_eq!(allocator.virt_to_phys(range.start), None);
    assert!(update.prepare_unmap(token, None).is_err());
    assert!(matches!(
        update
            .read()
            .get(token)
            .unwrap()
            .page_index_range(range, allocator.page_size()),
        Err(VMAllocError::Quarantined)
    ));
    assert_ne!(update.alloc(2, 1).unwrap().range(), range);
    let records = update.read();
    let reservation = records.get(token).unwrap();
    assert_eq!(reservation.recorded_frame(0), pa!(0x1000));
    assert_eq!(reservation.recorded_frame(1), pa!(0x2000));
}

/// Restores ownership only when no PTE mutation was attempted.
///
/// Subrange completion leaves the surrounding guarded reservation allocated.
#[test]
fn no_mutation_restores_and_subrange_keeps_reservation() {
    let (allocator, token) = allocator();
    let update = allocator.update().unwrap();
    let range = token.range();
    let first = VirtAddrRange::from_start_size(range.start, 4096);
    let prepared = update.prepare_unmap(token, Some(first)).unwrap();
    update.restore_unmutated(&prepared);
    assert_eq!(allocator.virt_to_phys(first.start), Some(pa!(0x1000)));
    let prepared = update.prepare_unmap(token, Some(first)).unwrap();
    update.finalize_unmap(&prepared);
    assert_eq!(allocator.virt_to_phys(first.start), None);
    assert_eq!(
        allocator.virt_to_phys(range.start + 4096),
        Some(pa!(0x2000))
    );
    assert_ne!(update.alloc(2, 1).unwrap().range(), range);
}
