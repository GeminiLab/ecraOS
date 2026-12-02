# exreloc

Kernel self-relocation utilities.

## Usage

In the linker script, define three symbols for the image base, the start and end of the `.rela.dyn` table.

```ld
SECTIONS {
    . = 0;
    _skernel = .;

    /* Other sections ... */

    .rela.dyn : ALIGN(4K) {
        _srela_dyn = .;
        *(.rela.dyn)
        _erela_dyn = .;
    }

    /* Other sections ... */
}
```

At the beginning of the kernel, or after relocating the kernel, use the `relocate_me!` macro to patch the image **immediately**, before any function invocation or global variable access:

```rust,no_run
unsafe extern "C" {
    fn _skernel();
    fn _srela_dyn();
    fn _erela_dyn();
}

unsafe {
    exreloc::relocate_me!(_skernel, _srela_dyn, _erela_dyn);
}
```

Also, use the `get_symbol_addr!` macro to get the current runtime address of a symbol in the kernel:

```rust,no_run
unsafe extern "C" {
    fn symbol();
}

unsafe {
    let symbol_addr = exreloc::get_symbol_addr!(symbol);
}
```
