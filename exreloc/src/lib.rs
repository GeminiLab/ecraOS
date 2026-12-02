#![no_std]
#![doc = include_str!("../README.md")]

/// Gets the current runtime address of a symbol using PC-relative addressing.
///
/// The provided symbol must be visible when linked. The symbol will not be called or dereferenced.
/// This method works before dynamic relocations are applied.
///
/// This macro requires unsafe context.
///
/// # Safety
///
/// The caller must ensure that the symbol is valid and visible when linked. And the offset between
/// the instruction and the symbol must remain unchanged when loading or relocating the image. The
/// load bias of the image must be a multiple of 4 KiB.
#[macro_export]
macro_rules! get_symbol_addr {
    ($symbol:path $(,)?) => {{
        let __exreloc_addr: usize;
        #[cfg(target_arch = "x86_64")]
        ::core::arch::asm!(
            "lea {result}, [rip + {symbol}]",
            result = out(reg) __exreloc_addr,
            symbol = sym $symbol,
            options(nostack, preserves_flags, readonly)
        );

        #[cfg(target_arch = "aarch64")]
        ::core::arch::asm!(
            "adrp {result}, {symbol}",
            "add {result}, {result}, :lo12:{symbol}",
            result = out(reg) __exreloc_addr,
            symbol = sym $symbol,
            options(nostack, preserves_flags, readonly)
        );

        #[cfg(target_arch = "riscv64")]
        ::core::arch::asm!(
            "lla {result}, {symbol}",
            result = out(reg) __exreloc_addr,
            symbol = sym $symbol,
            options(nostack, preserves_flags, readonly)
        );

        #[cfg(target_arch = "loongarch64")]
        ::core::arch::asm!(
            "la.pcrel {result}, {symbol}",
            result = out(reg) __exreloc_addr,
            symbol = sym $symbol,
            options(nostack, preserves_flags, readonly)
        );

        __exreloc_addr
    }};
}

/// Applies ELF64 relative relocations for the current location of the image.
///
/// This macro accepts three symbols:
/// - A symbol marking the zero address of the image during linking.
/// - A symbol marking the start of the `.rela.dyn` section.
/// - A symbol marking the end of the `.rela.dyn` section, before any possible padding.
///
/// This macro requires unsafe context.
///
/// # Safety
///
/// - All three symbols must meet [`get_symbol_addr!`]'s requirements.
/// - The `.rela.dyn` section must be properly aligned, and must contain correct and valid information.
/// - The target addresses of the relative relocations must be mapped and writable.
/// - No concurrent invocation of this macro is allowed.
/// - Interrupts and preemption must be disabled.
#[macro_export]
macro_rules! relocate_me {
    ($image_base:path, $rela_start:path, $rela_end:path $(,)?) => {{
        let __exreloc_bias = $crate::get_symbol_addr!($image_base);
        let mut __exreloc_cursor = $crate::get_symbol_addr!($rela_start);
        let __exreloc_end = $crate::get_symbol_addr!($rela_end);

        {
            let __exreloc_stride = ::core::mem::size_of::<$crate::Elf64Rela>();
            while __exreloc_cursor < __exreloc_end {
                let __exreloc_rela = __exreloc_cursor as *const $crate::Elf64Rela;
                let __exreloc_offset = (*__exreloc_rela).offset;
                let __exreloc_info = (*__exreloc_rela).info;
                let __exreloc_addend = (*__exreloc_rela).addend;

                // ELF64 r_type is the low 32 bits of r_info.
                if __exreloc_info as u32 == $crate::RELATIVE_TYPE {
                    let __exreloc_target = __exreloc_bias.wrapping_add(__exreloc_offset as usize);
                    let __exreloc_value = (__exreloc_bias as i64).wrapping_add(__exreloc_addend);
                    (__exreloc_target as *mut u64).write(__exreloc_value as u64);
                }

                __exreloc_cursor = __exreloc_cursor.wrapping_add(__exreloc_stride);
            }
        }
    }};
}

/// A relocation entry in the ELF64 dynamic relocation table.
#[repr(C)]
pub struct Elf64Rela {
    /// The link-time virtual address of the slot to patch.
    pub offset: u64,
    /// The symbol table index and relocation type.
    pub info: u64,
    /// The signed value to add to the load bias.
    pub addend: i64,
}

/// The current architecture's ELF relative relocation type.
pub const RELATIVE_TYPE: u32 = ::core::cfg_select! {
    target_arch = "x86_64" => 8, // R_X86_64_RELATIVE
    target_arch = "aarch64" => 1027, // R_AARCH64_RELATIVE
    target_arch = "riscv64" => 3, // R_RISCV_RELATIVE
    target_arch = "loongarch64" => 3, // R_LARCH_RELATIVE
    _ => ::core::panic!("Unsupported target architecture"),
};
