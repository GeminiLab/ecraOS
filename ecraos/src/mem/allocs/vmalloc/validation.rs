//! Range and frame alignment checks shared by vmalloc operations.

use memory_addr::{AddrRange, MemoryAddr, PhysAddr};

use super::VMAllocError;

/// Validates a nonempty aligned virtual or physical range.
///
/// Reversed spans are rejected before subtraction or iteration.
pub fn validate_range<A: MemoryAddr>(range: AddrRange<A>, size: usize) -> Result<(), VMAllocError> {
    if range.start >= range.end {
        return Err(VMAllocError::EmptyRange);
    }
    if !range.start.is_aligned(size) || !range.end.is_aligned(size) {
        return Err(VMAllocError::RangeNotAligned);
    }
    Ok(())
}

/// Checks that the frame list is nonempty and each address is page-aligned.
pub fn validate_frames(frames: &[PhysAddr], page_size: usize) -> Result<(), VMAllocError> {
    if frames.is_empty() {
        return Err(VMAllocError::EmptyRange);
    }
    if frames.iter().any(|frame| !frame.is_aligned(page_size)) {
        return Err(VMAllocError::RangeNotAligned);
    }
    Ok(())
}
