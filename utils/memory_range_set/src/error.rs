//! Errors returned when inserting occupied ranges.
//!
//! The crate root re-exports [`TryInsertError`] for compatibility.

use memory_addr::{AddrRange, MemoryAddr};
use thiserror::Error;

/// An error returned by range insertion.
///
/// Every variant returns the payload supplied to the failed insertion.
///
/// # Examples
///
/// ```
/// use memory_addr::{VirtAddr, va_range};
/// use memory_range_set::{RangeSet, error::TryInsertError};
///
/// let mut set = RangeSet::new(va_range!(0..100));
/// set.try_insert(va_range!(20..40), "kernel")?;
/// assert_eq!(
///     set.try_insert(va_range!(30..50), "driver"),
///     Err(TryInsertError::Overlap {
///         payload: "driver",
///         existing: va_range!(20..40),
///     })
/// );
/// # Ok::<(), TryInsertError<VirtAddr, &str>>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum TryInsertError<M: MemoryAddr, P> {
    /// A requested range overlaps an occupied range.
    #[error("range overlaps the existing range {existing:?}")]
    Overlap {
        /// The payload supplied for the failed insertion.
        payload: P,
        /// The existing range that overlaps the requested range.
        existing: AddrRange<M>,
    },
    /// A requested range falls outside the set limit.
    #[error("range {range:?} is outside the limit {limit:?}")]
    OutOfLimit {
        /// The payload supplied for the failed insertion.
        payload: P,
        /// The requested range.
        range: AddrRange<M>,
        /// The range set limit.
        limit: AddrRange<M>,
    },
    /// The requested range is empty.
    #[error("range {range:?} is empty")]
    Empty {
        /// The payload supplied for the failed insertion.
        payload: P,
        /// The empty requested range.
        range: AddrRange<M>,
    },
    /// No unused identifier remains in this set.
    #[error("range identifiers exhausted")]
    IdExhausted {
        /// The payload supplied for the failed insertion.
        payload: P,
    },
}
