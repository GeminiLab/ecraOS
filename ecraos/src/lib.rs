//! `ecraOS` kernel binary.
//!
//! This binary is the core and PIE-enabled part of the kernel. For the static
//! loader stage (handling very early boot and initialization), see [`ecraldr_base`]
//! and `ecraldr`.

#![cfg_attr(not(test), no_std)]
#![cfg_attr(not(test), no_main)]
#![feature(const_bool)]
#![feature(const_closures)]
#![feature(const_cmp)]
#![feature(const_convert)]
#![feature(const_result_trait_fn)]
#![feature(const_trait_impl)]
#![feature(const_try)]
#![feature(extern_item_impls)]
#![feature(doc_cfg)]
#![deny(unfulfilled_lint_expectations)]

/// The Rust standard allocator interface.
///
/// Required for `alloc` crate types (`Box`, `Vec`, `String`, etc.) to be
/// available in the kernel.
extern crate alloc;

pub use expanic::{bug, kpanic};

mod boot;
mod device;
#[cfg(any(feature = "foundation-test", doc))]
pub mod foundation_test;
mod kernel_if;
pub mod logging;
pub mod mem;
pub mod mp;
pub mod panic;
mod percpu;
pub mod task;
mod test_guard;
mod timer;
mod trap;

// Temporary re-export, visibility of `trap::ipi` to be reviewed later.
pub use trap::ipi::IpiError;

#[doc(hidden)]
pub mod reexport {
    //! Private re-exports for the kernel.
    //!
    //! Public re-exports should not be placed here.
    pub use exarch;
}

pub mod reloc {
    //! Relocation utilities.
    //!
    //! This module re-exports everything from the [`exreloc`] crate.
    pub use exreloc::*;
}

/// Writes a line to the architecture console, including during early boot.
#[macro_export]
macro_rules! kprintln {
    ($($arg:tt)*) => {
        $crate::reexport::exarch::dbcn_println!($($arg)*)
    };
}

/// Kernel application entry point on the bootstrap CPU. The default returns immediately.
#[eii]
pub fn app_main_bsp() {}

/// Kernel application entry point on each secondary CPU. The default enters the idle loop.
#[eii]
pub fn app_main_ap() {
    task::run_idle()
}

/// Calls the BSP application entry point.
///
/// This trampoline function exists because testing with the current Rust toolchain has only shown
/// reliable symbol generation when the `#[eii]` declaration and its caller are in the same module.
#[inline(never)]
pub(crate) fn run_app_main_bsp() {
    app_main_bsp();
}

/// Calls the AP application entry point.
///
/// This trampoline function exists because testing with the current Rust toolchain has only shown
/// reliable symbol generation when the `#[eii]` declaration and its caller are in the same module.
#[inline(never)]
pub(crate) fn run_app_main_ap() {
    app_main_ap();
}
