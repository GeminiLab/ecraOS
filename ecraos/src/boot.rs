//! Kernel bootstrap and processor startup orchestration.
//!
//! Coordinates BSP initialization, the relocated continuation, and AP startup before entering
//! the application hooks. Subsystems retain ownership of their initialization implementations.

use exreloc::relocate_me;
use log::info;

use crate::{
    device, kprintln, logging, mem, mp, percpu, run_app_main_ap, run_app_main_bsp, task, timer,
    trap,
};

// Symbols for kernel self-relocation.
unsafe extern "C" {
    /// Marks the start of the kernel image.
    fn _skernel();
    /// Marks the start of the dynamic RELA table.
    fn _srela_dyn();
    /// Marks the end of the dynamic RELA entries, before alignment padding.
    fn _erela_dyn();
}

/// The ASCII ecraOS wordmark.
///
/// Uses seven-row lowercase letters and ten-row uppercase letters on a shared baseline, centered
/// in the 78-column interior of the banner table.
///
/// ASCII art by GPT-6.1-Sol, refined by the ecraOS author.
const LOGO: &str = r"|                                                                              |
|                                                .ooooooo.        .oooooo.     |
|                                              .ooooooooooo.    .oooooooo.     |
|                                             .ooo.     .ooo.   ooo.           |
|      .ooooo     ooooo.  .oo oo.   .oooooo  .ooo        oooo   oooo           |
|     ooo..ooo   ooo..o.  .ooooo   ooo..ooo  ooo.        oooo   .oooooo.       |
|    ooo. .oo.  ooo       ooo.    ooo   ooo  ooo.        ooo.     .oooooo      |
|    ooooooo.  .oo.       ooo    .oo.  .oo.  oooo       .ooo         .ooo      |
|    ooo       .oo.       ooo    .oo.  ooo.  .ooo.     .ooo.   ..    .ooo      |
|    oooo..oo   ooo..oo  .oo.    .ooo.oooo    .ooooooooooo.   .ooooooooo       |
|     .ooooo.    ooooo.  .oo      oooo..oo      oooooooo.      .oooooo.        |
|                                                                              |";

/// The attribution line printed at startup.
///
/// Identifies the ArceOS project from which ecraOS is derived.
const DISCLAIMER: &str = "ecraOS is a derivative of the ArceOS project.";

/// The ArceOS organization URL.
///
/// Links to the upstream organization credited in the startup banner.
const ARCEOS_REPO_LINK: &str = "https://github.com/arceos-org/";

/// The ecraOS repository URL.
///
/// Links to the project's source code from the startup banner.
const ECRAOS_REPO_LINK: &str = "https://github.com/GeminiLab/ecraOS/";

/// The horizontal separator for startup messages.
///
/// Spans 80 columns.
const HLINE: &str =
    "--------------------------------------------------------------------------------";

/// The horizontal border of the startup banner table.
///
/// Spans 80 columns, including the corner characters around the 78-column cell interior.
const BANNER_BORDER: &str =
    "+------------------------------------------------------------------------------+";

/// Prints the startup banner.
///
/// Writes an 80-column table through the early console before logging is initialized. The first
/// cell contains the centered wordmark and attribution. The second lists project links, and the
/// third contains the target and host triples.
fn print_hello_banner() {
    kprintln!();
    kprintln!("{BANNER_BORDER}");
    kprintln!("{LOGO}");
    kprintln!("| {:76} |", "");
    kprintln!("| {DISCLAIMER:^76.76} |");
    kprintln!("{BANNER_BORDER}");
    kprintln!("| ArceOS org   : {:61.61} |", ARCEOS_REPO_LINK);
    kprintln!("| ecraOS repo  : {:61.61} |", ECRAOS_REPO_LINK);
    kprintln!("{BANNER_BORDER}");
    kprintln!("| Target triple: {:61.61} |", target_triple::TARGET);
    kprintln!("| Host triple  : {:61.61} |", target_triple::HOST);
    kprintln!("{BANNER_BORDER}");
    kprintln!();
}

/// Kernel entry called by specified boot modules through
/// [`call_kernel_entry`](ecraldr_base::call_kernel_entry).
///
/// For execution environment requirements when calling this function, see
/// [`call_kernel_entry`](ecraldr_base::call_kernel_entry) also.
///
/// # Safety
///
/// This function is the kernel entry and should only be called by the
/// bootloader. The bootloader should guarantee that the argument is valid.
///
/// This function should never be called directly.
#[ecraldr_base::kernel_entry]
pub(crate) unsafe fn kernel_entry(hart_id: usize, arg: *const ecraldr_base::BootArg) -> ! {
    // SAFETY: The linker script provides valid symbols. Interrupts and preemption are disabled.
    unsafe { relocate_me!(_skernel, _srela_dyn, _erela_dyn) };

    // Clear the BSS.
    //
    // SAFETY: Initial relocation is complete, interrupts are disabled, and only the BSP is
    // executing kernel code. BSS-backed state and the per-CPU early slot are still unused, and
    // the loader provides writable storage for the kernel BSS.
    unsafe { mem::sections::clear_bss() };

    // Initialize the per-CPU data area using the early slot. We must initialize percpu as early as
    // possible, as it may be used while initializing interrupts and timers.
    //
    // SAFETY: BSS is cleared, interrupts are disabled, and only the BSP can access the early slot.
    unsafe { percpu::init_bsp_early() };

    // Initialize the CPU ID for the BSP.
    mp::init_cpu_id_bsp(hart_id.into());

    // SAFETY: The bootloader guarantees that the argument is valid.
    let arg_ref = unsafe { arg.as_ref_unchecked() };

    // Install the common exception handler.
    trap::init_early();

    // Perform early platform initialization.
    exarch::init::init_early(arg_ref.plat_arg);

    // Print the hello banner.
    print_hello_banner();
    kprintln!(
        "Kernel entry on BSP(hart_id: {:#x}), arg: {:#x?}\n",
        hart_id,
        arg_ref
    );

    // Enable the VMM, and jump to the upper address space.
    //
    // SAFETY: Early BSP initialization is complete and interrupts remain disabled. The loader
    // provides the valid boot argument, and the kernel entry and argument lie in mapped regions.
    unsafe { mem::init_and_enable_vmm(kernel_entry_with_vmm as *const _, hart_id, arg) }
}

/// The later kernel entry function that runs after the VMM is initialized.
///
/// # Safety
///
/// This function should only be called by the [`kernel_entry`] function, via
/// [`mem::init_and_enable_vmm`], and should never be called directly.
unsafe fn kernel_entry_with_vmm(hart_id: usize, arg: *const ecraldr_base::BootArg) -> ! {
    // SAFETY: The linker script provides valid symbols. Interrupts and preemption are disabled.
    unsafe { relocate_me!(_skernel, _srela_dyn, _erela_dyn) };

    // Re-initialize the per-CPU data area pointer after relocation, to fix the per-CPU data area
    // pointer after relocation.
    // SAFETY: The direct map preserves the initialized slot after relocation. Interrupts remain
    // disabled and no per-CPU references span this register update.
    unsafe { percpu::init_bsp_after_reloc() };

    // Refresh the common exception handler after relocation.
    trap::after_reloc();

    // Call the relocation hook.
    exarch::reloc_hook::after_reloc();

    // Print the hello banner.
    kprintln!(
        "{HLINE}\necraOS now in VMM world...\n{HLINE}\nVMM enabled on hart_id: {:#x}\n",
        hart_id
    );

    // Initialize logging.
    logging::init();
    info!("Logger initialized");

    // Finish memory initialization after enabling VMM.
    //
    // SAFETY: Only the BSP is executing kernel code, interrupts remain disabled, and the early
    // allocator is idle after constructing the page table and stack.
    unsafe { mem::init_after_enable_vmm() };

    // Discover the platform and map controller MMIO before initializing any controller.
    let boot_arg = unsafe { arg.as_ref_unchecked() };
    device::discover_and_map_platform(boot_arg.plat_arg);

    mem::pmm::lock_read_phys_mem_regions(|regions| {
        mem::print_mem_regions("Physical memory regions after platform discovery:", regions);
    });

    // Perform later platform initialization. (As for now it covers mainly the global and BSP local
    // interrupt controller)
    exarch::init::init_later();

    // Initialize the trap and IPI.
    trap::init();
    mem::vmm::tlb::init();
    exarch::ipi::init_percpu();

    // Initialize the scheduler and timer for the BSP.
    task::init_scheduler_current_cpu(mp::current_cpu_boot_stack_range());
    timer::init_bsp();
    mp::mark_current_cpu_ipi_ready();
    exarch::trap::enable_local();

    // Here we go!
    info!("\n\n\nHere we go!\n\n");

    // Start up the secondary CPUs.
    info!("Starting up secondary CPUs...");
    mp::start_secondary_cpus().expect("failed to start secondary CPUs");

    // Remove identity mappings.
    mem::remove_identity_mappings();
    mp::publish_boot_mapping_completion();

    // Run the BSP main function of the application.
    run_app_main_bsp();

    // If the application returns, power off the system.
    exarch::power::poweroff()
}

/// The kernel entry function for the AP.
///
/// # Safety
///
/// This function should never be called directly.
pub unsafe fn kernel_entry_ap(phys_id: usize) -> ! {
    let cpu_id = mp::phys_to_logi_id(phys_id.into());

    // Initialize the per-CPU data area for the AP.
    //
    // SAFETY: This AP starts once, with interrupts disabled and its allocated area unused.
    // The physical-to-logical CPU map selects its own area before any per-CPU access.
    unsafe { percpu::init_ap(cpu_id) };

    // Initialize the CPU ID for the AP.
    mp::init_cpu_id_ap(phys_id.into());

    // Perform early platform initialization for the AP.
    exarch::init::init_early_ap();

    info!(
        "Kernel entry on AP {}(hart_id: {})",
        mp::current_cpu_id(),
        phys_id
    );

    // Initialize memory for the AP.
    mem::init_ap();

    // Perform later platform initialization for the AP.
    exarch::init::init_later_ap();

    // Enable the local source only after the BSP has installed common dispatch and mailboxes.
    exarch::ipi::init_percpu();

    // Initialize the scheduler and timer for the AP.
    task::init_scheduler_current_cpu(mp::current_cpu_boot_stack_range());
    timer::init_ap();
    mp::mark_current_cpu_ipi_ready();
    exarch::trap::enable_local();
    mp::mark_ap_up(cpu_id);

    // Online APs keep servicing IPIs here until boot has finished all mapping changes and joins.
    mp::wait_boot_mapping_completion();

    // Run the AP main function of the application.
    run_app_main_ap();

    // If the application returns, sleep indefinitely.
    task::run_idle()
}
