//! Kernel memory management.
//!
//! Provides virtual memory management (VMM), physical memory management (PMM),
//! early page allocation, and the final buddy+slab allocator integration.

use exarch::mem::{MemoryRegionFlags, PhysMemoryRegion, RawMemoryRegions};
use expt::pte::MappingFlags;
use log::info;
use memory_addr::{AddrRangeBounds, PhysAddr, VirtAddr, VirtAddrRange};
use size_disp::SizeDisplay;

use crate::kprintln;

pub mod allocs;
mod early;
pub mod pmm;
pub mod sections;
pub mod vmm;

pub(crate) use early::BSP_STACK_SIZE;

/// Returns the usable BSP startup stack range after VMM initialization.
pub(crate) fn bsp_stack_range() -> VirtAddrRange {
    early::bsp_stack().alloc_range
}

/// Resolves a kernel virtual address through an identity, direct, boot-stack, or vmalloc mapping.
///
/// If no mapping is recognized, returns the same numerical address as a physical address.
pub fn virt_to_phys(addr: VirtAddr) -> PhysAddr {
    try_virt_to_phys(addr).unwrap_or_else(|| PhysAddr::from_usize(addr.as_usize()))
}

/// Computes the direct-map virtual address corresponding to a physical address.
///
/// This performs address translation only and does not verify that a page-table mapping exists.
/// In particular, NO_MAP regions have no direct-map mapping, so the returned address must not be
/// dereferenced for those regions.
pub fn phys_to_virt(addr: PhysAddr) -> VirtAddr {
    vmm::direct_mapping_phys_to_virt(addr).unwrap_or_else(|| VirtAddr::from_usize(addr.as_usize()))
}

fn try_virt_to_phys(addr: VirtAddr) -> Option<PhysAddr> {
    let low_identity = PhysAddr::from_usize(addr.as_usize());
    if phys_addr_is_known(low_identity) {
        return Some(low_identity);
    }

    if let Some(paddr) = vmm::direct_mapping_virt_to_phys(addr)
        && phys_addr_is_known(paddr)
    {
        return Some(paddr);
    }

    if let Some(stack) = early::try_bsp_stack()
        && stack.alloc_range.contains(addr)
    {
        let offset = addr.as_usize() - stack.alloc_range.start.as_usize();
        return Some(stack.pa_range.start + offset);
    }

    allocs::vmalloc::virt_to_phys(addr)
}

/// Checks discovered ownership without retaining a borrow across address-translation callers.
fn phys_addr_is_known(addr: PhysAddr) -> bool {
    pmm::try_lock_read_phys_mem_regions(|regions| {
        regions.iter().any(|region| region.range.contains(addr))
    })
    .unwrap_or(true)
}

/// Initializes early memory management and installs the kernel page-table.
///
/// Continues at `entry_with_vmm` using the direct-map code address and a newly mapped BSP stack.
///
/// # Safety
///
/// Call exactly once on the BSP, with local interrupts disabled and early per-CPU, trap, and
/// platform initialization complete, before starting APs. `arg` must point to a valid
/// [`ecraldr_base::BootArg`].
///
/// `entry_with_vmm` must be the identity-mapped address of an entry function with the
/// [`ecraldr_base::KernelEntryType`] signature. The entry and boot argument must be covered by
/// the physical regions mapped during this call.
pub(crate) unsafe fn init_and_enable_vmm(
    entry_with_vmm: *const ecraldr_base::KernelEntryType,
    hart_id: usize,
    arg: *const ecraldr_base::BootArg,
) -> ! {
    // Print kernel location before initializing the vmm.
    print_kernel_location("Kernel location immediately after boot:");

    // Get physical memory regions from the boot argument.
    // SAFETY: The caller guarantees that the boot argument is valid and accessible.
    let boot_arg = *unsafe { arg.as_ref_unchecked() };
    let mut raw_mem_regions = RawMemoryRegions::new();
    exarch::mem::raw_mem_regions(boot_arg.plat_arg, &mut raw_mem_regions);
    print_mem_regions(
        "Raw memory regions reported by platform:",
        raw_mem_regions.as_slice(),
    );

    // Build the final physical memory region table by splitting raw boot
    // regions around the loader and kernel image.
    pmm::init_early_phys_mem_regions(&raw_mem_regions, boot_arg.loader_range);
    pmm::lock_read_phys_mem_regions(|regions| {
        print_mem_regions("Final physical memory regions:", regions)
    });
    // The final table is now the sole source of truth. boot_regions is never
    // used again.

    // Determine the layout of the virtual address space.
    vmm::init_vmm_mode_and_layout::<early::EarlyPageAllocator>();

    // Initialize the early page allocator using the final region table. It depends on the page
    // size info.
    //
    // SAFETY: Only the BSP is executing kernel code, with local interrupts disabled.
    unsafe { early::init_early_page_allocator() };

    // Create the page table and early mappings. It depends on the early page allocator.
    // SAFETY: The regions are valid.
    pmm::lock_read_phys_mem_regions(|regions| unsafe { vmm::init_vmm_mapping_early(regions) });

    // Allocate the BSP stack area and map it.
    //
    // SAFETY: The BSP still has exclusive access to the early allocator, with interrupts disabled.
    unsafe { early::init_bsp_stack(vmm::vmalloc_base()) };
    let bsp_stack = early::bsp_stack();

    vmm::map_early_range(
        bsp_stack.alloc_range,
        bsp_stack.pa_range.start,
        MappingFlags::READ | MappingFlags::WRITE,
    );

    // Load the early page table.
    vmm::activate_early_page_table();

    // Call the relocation hook.
    exarch::reloc_hook::before_reloc();

    // Use a returnless call to jump to non-identity-mapped PC/SP.
    unsafe {
        let direct_mapping_offset = vmm::direct_mapping_offset();

        let new_stack_top = bsp_stack.alloc_range.end.as_usize();
        let entry_with_vmm = VirtAddr::from_usize(
            (entry_with_vmm as usize)
                .checked_add(direct_mapping_offset)
                .expect("relocated kernel entry address overflow"),
        );
        let arg = VirtAddr::from_usize(
            (arg as usize)
                .checked_add(direct_mapping_offset)
                .expect("relocated boot argument address overflow"),
        );

        call_fn_new_stack_arg2(
            entry_with_vmm.as_ptr_of::<fn(usize, usize) -> !>(),
            hart_id,
            arg.as_ptr_of::<ecraldr_base::BootArg>() as usize,
            new_stack_top,
        )
    }
}

/// Initializes formal allocators after enabling the kernel virtual address space.
///
/// The physical allocator first records early allocations as allocated pages, including the active
/// page-table tree. Its owner then transfers to the formal allocator before later initialization
/// can create virtual mappings, while the identity map remains available for secondary CPU startup.
///
/// # Safety
///
/// The BSP must call this once after switching to the kernel page table, with local interrupts
/// disabled and before starting APs. No other access to the early page allocator may overlap this
/// call.
pub(crate) unsafe fn init_after_enable_vmm() {
    print_kernel_location("Kernel location:");

    info!("Performing later memory initialization after enabling VMM...");

    // Initialize the page allocator.
    // TODO: recycle the loader memory region (as well as the bootstack).
    //
    // SAFETY: The caller guarantees exclusive BSP access to the early allocator before AP startup.
    unsafe { allocs::palloc::init_palloc() };

    // Initialize the small object allocator.
    allocs::malloc::init_malloc_current_cpu();

    // The heap is ready, migrate the physical memory region records to the heap.
    pmm::switch_to_final_storage().expect("failed to switch to final storage");

    // Transfer the active page-table to the formal allocator.
    vmm::use_formal_page_table_allocator();

    // Initialize the VMAllocator, and add the BSP stack/percpu area to it.
    allocs::vmalloc::init_global(vmm::vmalloc_area());

    let early_bsp_stack = early::bsp_stack();
    allocs::vmalloc::register_external_range(
        early_bsp_stack.full_range,
        early_bsp_stack.alloc_range,
        early_bsp_stack.pa_range,
        MappingFlags::READ | MappingFlags::WRITE,
    )
    .expect("failed to add bsp stack to vmalloc");

    info!("Later memory initialization completed");
}

pub(crate) fn init_ap() {
    allocs::malloc::init_malloc_current_cpu();
}

/// Removes the temporary identity mappings created during early boot.
///
/// Runs after secondary CPUs finish early startup. Page-table operations use the formal allocator
/// captured by the owner during post-relocation memory initialization.
pub(crate) fn remove_identity_mappings() {
    vmm::remove_identity_mapping();
}

/// Converts [`MemoryRegionFlags`] to [`MappingFlags`] for page table entries.
fn region_flags_to_mapping(flags: MemoryRegionFlags) -> MappingFlags {
    let mut mapping = MappingFlags::empty();
    if flags.contains(MemoryRegionFlags::READ) {
        mapping |= MappingFlags::READ;
    }
    if flags.contains(MemoryRegionFlags::WRITE) {
        mapping |= MappingFlags::WRITE;
    }
    if flags.contains(MemoryRegionFlags::EXECUTE) {
        mapping |= MappingFlags::EXECUTE;
    }
    if flags.contains(MemoryRegionFlags::DEVICE) {
        mapping |= MappingFlags::DEVICE;
    }
    if flags.contains(MemoryRegionFlags::UNCACHED) {
        mapping |= MappingFlags::UNCACHED;
    }
    mapping
}

unsafe fn call_fn_new_stack_arg2(
    fn_ptr: *const fn(usize, usize) -> !,
    arg1: usize,
    arg2: usize,
    stack_top: usize,
) -> ! {
    unsafe {
        #[cfg(target_arch = "x86_64")]
        core::arch::asm!(
            "mov rsp, {stack_top}",
            "call rax",
            stack_top = in(reg) stack_top,
            in("rdi") arg1,
            in("rsi") arg2,
            in("rax") fn_ptr,
            options(preserves_flags, noreturn),
        );

        #[cfg(target_arch = "riscv64")]
        core::arch::asm!(
            "mv sp, {stack_top}",
            "jr a2",
            stack_top = in(reg) stack_top,
            in("a0") arg1,
            in("a1") arg2,
            in("a2") fn_ptr,
            options(preserves_flags, noreturn),
        );

        #[cfg(target_arch = "aarch64")]
        core::arch::asm!(
            "mov sp, {stack_top}",
            "br x2",
            stack_top = in(reg) stack_top,
            in("x0") arg1,
            in("x1") arg2,
            in("x2") fn_ptr,
            options(noreturn),
        );
    }
}

/// Prints physical memory ranges, sizes, flags, and descriptions.
pub(crate) fn print_mem_regions(heading: &str, mem_regions: &[PhysMemoryRegion]) {
    kprintln!("{}", heading);
    for region in mem_regions {
        kprintln!(
            "  {:<#018x} - {:<#018x}, {}, {} ({})",
            region.range.start.as_usize(),
            region.range.end.as_usize(),
            region.range.size().size_display_wide(),
            region.flags,
            region.desc,
        );
    }

    kprintln!();
}

pub(crate) fn print_kernel_location(heading: &str) {
    kprintln!("{}", heading);
    kprintln!("  Kernel range: {:#x}", sections::kernel_range());
    for section in sections::all_sections() {
        kprintln!(
            "    {:<10}: {:#x}(aligned {:#x}), {} (aligned {})",
            section.name,
            section.range,
            section.aligned_range,
            section.range.size().size_display_wide(),
            section.aligned_range.size().size_display_wide(),
        );
    }

    kprintln!();
}
