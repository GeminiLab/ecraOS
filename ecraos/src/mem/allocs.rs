//! Kernel allocator integrations.
//!
//! Groups the physical page allocator, Rust heap allocator, and vmalloc range
//! allocator used by the kernel.

#[cfg(any(doc, not(feature = "host-test")))]
#[cfg_attr(doc, doc(cfg(true)))]
pub mod malloc;
pub mod palloc;
pub mod vmalloc;

#[cfg(all(not(doc), feature = "host-test"))]
pub mod malloc {
    //! Kernel heap initialization hooks for host tests.
    //!
    //! Host tests use the host allocator and do not register the kernel's global allocator.

    /// Leaves the host allocator in place without initializing a per-CPU slab cache.
    pub fn init_malloc_current_cpu() {}
}
