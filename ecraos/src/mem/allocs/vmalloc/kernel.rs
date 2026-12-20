//! Page-table transactions and TLB invalidation for the kernel's vmalloc area.

use alloc::vec::Vec;

use expt::{opaque::PageTableAction, pt::cleanup::TlbFlushes};
use log::error;
use memory_addr::VirtAddr;

use crate::{
    mem::vmm::{self, MappingTransaction},
    mp,
};

use super::{Mapper, MappingBatch, MappingBatchError, VMAllocError, VMAllocator};

/// The kernel's [`VMAllocator`], backed by the same buddy allocator as its page tables.
pub type KernelAllocator = VMAllocator<vmm::FormalPageAllocator, KernelMapper>;

/// The mapper for the kernel's shared address space.
pub struct KernelMapper;

/// Transaction acquisition and interrupt requirements for the active page table.
impl Mapper for KernelMapper {
    /// Returns the base page shift of the active translation mode.
    fn page_size_shift(&self) -> usize {
        vmm::page_size_shift()
    }

    /// Acquires the kernel page-table transaction before locking the reservation records.
    fn begin(&self) -> Result<impl MappingBatch + '_, VMAllocError> {
        KernelBatch::begin()
    }
}

/// An exclusive transaction for installing and removing kernel mappings.
pub struct KernelBatch {
    /// Keeps other page-table updates out through publication or quarantine.
    transaction: MappingTransaction,
    /// The smoke test can request full invalidation or rely on page-table cleanup alone.
    #[cfg(feature = "foundation-test")]
    replacement_full_flush: Option<bool>,
}

/// Transaction acquisition and invalidation policy.
impl KernelBatch {
    /// Acquires the transaction before the allocator's update lock.
    fn begin() -> Result<Self, VMAllocError> {
        Ok(Self {
            transaction: MappingTransaction::begin().map_err(|error| {
                error!("cannot start vmalloc mapping transaction: {error:?}");
                VMAllocError::MappingRejected
            })?,
            #[cfg(feature = "foundation-test")]
            replacement_full_flush: None,
        })
    }

    /// Uses the smoke test's invalidation policy for both halves of a replacement.
    #[cfg(feature = "foundation-test")]
    pub fn begin_replacement(full_flush: bool) -> Result<Self, VMAllocError> {
        let mut batch = Self::begin()?;
        batch.replacement_full_flush = Some(full_flush);
        Ok(batch)
    }

    /// Requests a full remote flush for new mappings to invalidate cached page-walk state.
    fn needs_full_flush(&self, mapping: bool) -> bool {
        #[cfg(feature = "foundation-test")]
        if let Some(full) = self.replacement_full_flush {
            return full;
        }
        mapping
    }

    /// Applies one run of maps or unmaps and completes its local invalidation.
    fn apply_local(
        &mut self,
        mapping: bool,
        actions: impl Iterator<Item = PageTableAction<VirtAddr>>,
    ) -> Result<(), ()> {
        if self.needs_full_flush(mapping) {
            self.transaction.append_remote_flushes(TlbFlushes::Full);
        }
        self.transaction.apply_actions(actions).map_err(|error| {
            error!("vmalloc page-table update failed: {error:?}");
        })
    }
}

/// Kernel page-table updates and local and remote TLB invalidation.
impl MappingBatch for KernelBatch {
    /// Completes each unmap on all CPUs before installing a replacement at the same address.
    fn apply(
        &mut self,
        actions: impl Iterator<Item = PageTableAction<VirtAddr>>,
    ) -> Result<(), MappingBatchError> {
        if !self.transaction.targets().is_empty() && !exarch::trap::local_enabled() {
            let maps = boot_maps(actions, mp::is_ipi_ready(mp::current_cpu_id()))?;
            self.apply_local(true, maps.into_iter())
                .map_err(|()| MappingBatchError::Incomplete)?;
            // SAFETY: Only new, private mappings on a CPU still starting up reach this point.
            // Identity-map removal flushes remote CPUs before they can use these mappings.
            unsafe { self.transaction.discard_remote_flushes() };
            return Ok(());
        }
        apply_runs(actions, |mapping, run| {
            self.apply_local(mapping, run)?;
            self.transaction.perform_remote_flushes().map_err(|error| {
                error!(
                    "vmalloc TLB invalidation failed for {:?}: {error:?}",
                    self.transaction.targets()
                );
            })
        })
    }

    /// Completes invalidations that may reach beyond a quarantined reservation.
    fn quarantine(&mut self, registered: bool) {
        let transaction = &mut self.transaction;
        if registered {
            // A huge leaf from before registration may extend beyond the reservation.
            transaction
                .perform_remote_flushes()
                .expect("could not complete invalidation for a quarantined reservation");
        } else {
            // SAFETY: Callers have stopped accessing the affected pages. The mapper installed
            // these as base pages, and the change frees no page-table frames. Quarantine retains
            // the reservation and all owned frames. Callers must retain any external frames too.
            unsafe { transaction.discard_remote_flushes() };
        }
    }
}

/// Checks the entire batch before allowing a boot CPU to proceed without sending IPIs.
///
/// Only this path buffers actions: a trailing unmap must reject even the preceding maps.
fn boot_maps(
    actions: impl Iterator<Item = PageTableAction<VirtAddr>>,
    ipi_ready: bool,
) -> Result<Vec<PageTableAction<VirtAddr>>, MappingBatchError> {
    if ipi_ready {
        return Err(MappingBatchError::Rejected);
    }
    let mut maps = Vec::new();
    for action in actions {
        if matches!(action, PageTableAction::Unmap { .. }) {
            return Err(MappingBatchError::Rejected);
        }
        maps.try_reserve(1).map_err(|error| {
            error!("cannot buffer vmalloc boot mappings: {error:?}");
            MappingBatchError::Rejected
        })?;
        maps.push(action);
    }
    Ok(maps)
}

/// Groups consecutive actions of the same kind without reordering or buffering them.
///
/// The callback consumes the run and completes its invalidations before the next run starts.
/// Once it starts, even a failure in a later run can no longer reject the batch unchanged.
fn apply_runs(
    actions: impl Iterator<Item = PageTableAction<VirtAddr>>,
    mut f: impl FnMut(bool, &mut dyn Iterator<Item = PageTableAction<VirtAddr>>) -> Result<(), ()>,
) -> Result<(), MappingBatchError> {
    let mut actions = actions.peekable();
    while let Some(first) = actions.peek() {
        let mapping = matches!(first, PageTableAction::Map { .. });
        let mut run = core::iter::from_fn(|| {
            actions.next_if(|action| matches!(action, PageTableAction::Map { .. }) == mapping)
        });
        f(mapping, &mut run).map_err(|()| MappingBatchError::Incomplete)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Mixed action ordering, failure boundaries and boot-time restrictions.

    use alloc::vec::Vec;
    use expt::{opaque::PageTableAction, pte::MappingFlags};
    use memory_addr::{VirtAddr, pa, va};

    use super::{MappingBatchError, apply_runs, boot_maps};

    /// Installs a base page at the first address of the test reservation.
    fn map(frame: usize) -> PageTableAction<VirtAddr> {
        PageTableAction::Map {
            vaddr: va!(0x1000),
            paddr: pa!(frame),
            size: 4096,
            flags: MappingFlags::READ,
        }
    }

    /// Removes the mapping at the given virtual address.
    fn unmap(vaddr: VirtAddr) -> PageTableAction<VirtAddr> {
        PageTableAction::Unmap { vaddr, size: 4096 }
    }

    /// Replacing a page waits for both consecutive unmaps before installing the new frame.
    #[test]
    fn mixed_batch_preserves_order_and_completion_boundaries() {
        let actions = [
            map(0x3000),
            unmap(va!(0x2000)),
            unmap(va!(0x1000)),
            map(0x4000),
        ];
        let mut runs = Vec::new();
        apply_runs(actions.into_iter(), |mapping, run| {
            let mut addresses = Vec::new();
            for action in run {
                addresses.push(match action {
                    PageTableAction::Map { paddr, .. } => paddr.as_usize(),
                    PageTableAction::Unmap { vaddr, .. } => vaddr.as_usize(),
                });
            }
            runs.push((mapping, addresses));
            Ok(())
        })
        .unwrap();
        assert_eq!(
            runs,
            [
                (true, alloc::vec![0x3000]),
                (false, alloc::vec![0x2000, 0x1000]),
                (true, alloc::vec![0x4000])
            ]
        );
    }

    /// Failure in the second run stops the replacement and requires quarantine.
    #[test]
    fn later_failure_cannot_reject_the_batch() {
        let actions = [map(0x3000), unmap(va!(0x1000)), map(0x4000)];
        let mut runs = Vec::new();
        let result = apply_runs(actions.into_iter(), |mapping, run| {
            assert_eq!(run.count(), 1);
            runs.push(mapping);
            if !mapping {
                return Err(());
            }
            Ok(())
        });
        assert!(matches!(result, Err(MappingBatchError::Incomplete)));
        assert_eq!(runs, [true, false]);
    }

    /// With interrupts disabled, a trailing unmap rules out the boot exception for all actions.
    #[test]
    fn boot_exception_only_allows_private_maps() {
        assert_eq!(
            boot_maps([map(0x3000)].into_iter(), false).unwrap().len(),
            1
        );
        assert!(matches!(
            boot_maps([map(0x3000)].into_iter(), true),
            Err(MappingBatchError::Rejected)
        ));
        let mixed = [map(0x3000), unmap(va!(0x1000))];
        assert!(matches!(
            boot_maps(mixed.into_iter(), false),
            Err(MappingBatchError::Rejected)
        ));
    }
}
