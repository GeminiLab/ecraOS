#![doc = include_str!("../README.md")]
#![no_std]
#![feature(allocator_api)]
#![feature(btree_cursors)]
#![feature(btreemap_alloc)]

extern crate alloc;

use alloc::{
    alloc::{Allocator, Global},
    collections::{btree_map::BTreeMap, btree_set::BTreeSet},
};
use core::{fmt, ops::Bound};

use memory_addr::{AddrRange, AddrRangeBounds, MemoryAddr};
use semantic_types::semantic_type;

pub mod error;
mod wrappers;

#[cfg(test)]
mod tests;

pub use error::TryInsertError;
use wrappers::{AddrRangeBySize, AddrRangeByStart};

/// An opaque identifier for one insertion into a [`RangeSet`].
///
/// Use it only with the set that issued it.
#[semantic_type(no_from_repr, ord, hash)]
pub struct RangeId(
    /// The insertion sequence number within the issuing set.
    u64,
);

/// An occupied range stored in a range set.
///
/// This entry keeps the occupied address range together with the payload associated with that
/// range.
struct RangeInSet<M: MemoryAddr, P> {
    /// The identifier issued when this range was inserted.
    ///
    /// This ID is unique within the set and won't be reused even the range is removed.
    id: RangeId,
    /// The occupied address range.
    ///
    /// Its start address is also the key of this entry in the occupied-range map.
    range: AddrRange<M>,
    /// The payload associated with the range.
    ///
    /// It is returned to the caller when the range is removed.
    payload: P,
}

/// A set of non-overlapping occupied memory ranges within a limit with associated payloads.
///
/// The set assigns a non-zero [`RangeId`] to each insertion. The ID is unique within the set and
/// is never reused, even if the range is removed. Inserted ranges are accessed by its ID, while
/// it's still possible to find a range by an address within it.
///
/// The set also tracks the remaining free ranges within the limit. Free ranges can be found by
/// address or by size. Free ranges do not have associated payloads, and are split or merged
/// automatically as occupied ranges are inserted or removed.
///
/// Neither occupied nor free ranges can be empty.
///
/// `M` is the address type and `P` is the payload type. `A` is the allocator of the internal
/// B-tree nodes. [`RangeSet::new`] uses the global allocator, and [`RangeSet::new_in`] accepts
/// any cloneable allocator.
pub struct RangeSet<M: MemoryAddr, P = (), A: Allocator = Global>
where
    A: Clone,
{
    /// The address range that contains every occupied and free range.
    ///
    /// The limit is fixed when the set is created.
    limit: AddrRange<M>,
    /// The occupied ranges keyed by start address.
    ///
    /// Each entry stores the complete range and its payload.
    ranges_by_start: BTreeMap<M, RangeInSet<M, P>, A>,
    /// The start address of each occupied range, keyed by its `RangeId`.
    starts_by_id: BTreeMap<RangeId, M, A>,
    /// The most recently issued sequence number, or zero before the first insertion.
    last_id: u64,
    /// The free ranges ordered by size, then start address.
    ///
    /// This index serves best-fit lookup and contains the same ranges as `free_ranges_by_addr`.
    free_ranges_by_size: BTreeSet<AddrRangeBySize<M>, A>,
    /// The free ranges ordered by start address.
    ///
    /// This index serves address lookup and contains the same ranges as `free_ranges_by_size`.
    free_ranges_by_addr: BTreeSet<AddrRangeByStart<M>, A>,
}

/// An internal inconsistency panic helper.
///
/// Reports a mismatch between the set's indexes.
macro_rules! unreachable_inconsistency {
    () => {
        unreachable!("internal error: inconsistent range set indexes")
    };
}

/// Creates range sets that use the global allocator.
///
/// Sets that use another allocator are created with [`RangeSet::new_in`].
impl<M: MemoryAddr, P> RangeSet<M, P> {
    /// Creates a range set with the given address limit.
    ///
    /// The new set starts with no occupied ranges and with the whole limit available as a free
    /// range. An empty limit has no free range.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let set = RangeSet::<VirtAddr>::new(va_range!(0..100));
    /// assert_eq!(set.limit(), va_range!(0..100));
    /// assert_eq!(set.find_free_range(100), Some(va_range!(0..100)));
    /// ```
    pub fn new(limit: AddrRange<M>) -> Self {
        Self::new_in(limit, Global)
    }
}

/// Creates, queries, and updates range sets.
///
/// Every update keeps both occupied-range indexes and both free-range indexes consistent.
impl<M: MemoryAddr, P, A: Allocator + Clone> RangeSet<M, P, A> {
    /// Creates a range set with the given address limit and allocator.
    ///
    /// The internal B-tree nodes are allocated with clones of `alloc`. Apart from the allocator,
    /// the new set is the same as one created by [`RangeSet::new`].
    ///
    /// # Examples
    ///
    /// ```
    /// #![feature(allocator_api)]
    ///
    /// use std::alloc::System;
    ///
    /// use memory_addr::{VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let set = RangeSet::<VirtAddr, (), _>::new_in(va_range!(0..100), System);
    /// assert_eq!(set.find_free_range(100), Some(va_range!(0..100)));
    /// ```
    pub fn new_in(limit: AddrRange<M>, alloc: A) -> Self {
        let mut result = Self {
            limit,
            ranges_by_start: BTreeMap::new_in(alloc.clone()),
            starts_by_id: BTreeMap::new_in(alloc.clone()),
            last_id: 0,
            free_ranges_by_size: BTreeSet::new_in(alloc.clone()),
            free_ranges_by_addr: BTreeSet::new_in(alloc),
        };

        if !limit.is_empty() {
            result.insert_free_range(limit);
        }

        result
    }

    /// Looks up an occupied range and its payload by [`RangeId`].
    ///
    /// Returns [`None`] if the range is not found. Use only IDs issued by this set.
    ///
    /// Use [`Self::find_by_addr`] when targeting a specific address instead of an ID.
    pub fn get(&self, id: RangeId) -> Option<(AddrRange<M>, &P)> {
        let start = self.starts_by_id.get(&id)?;
        let entry = self
            .ranges_by_start
            .get(start)
            .unwrap_or_else(|| unreachable_inconsistency!());
        Some((entry.range, &entry.payload))
    }

    /// Looks up an occupied range by [`RangeId`] and borrows its payload mutably.
    ///
    /// Returns [`None`] if the range is not found. Use only IDs issued by this set.
    /// Changing the payload does not change the range or ID.
    ///
    /// Use [`Self::find_by_addr_mut`] when targeting a specific address instead of an ID.
    pub fn get_mut(&mut self, id: RangeId) -> Option<(AddrRange<M>, &mut P)> {
        let start = self.starts_by_id.get(&id)?;
        let entry = self
            .ranges_by_start
            .get_mut(start)
            .unwrap_or_else(|| unreachable_inconsistency!());
        Some((entry.range, &mut entry.payload))
    }

    /// Finds the current occupied range containing the given address.
    ///
    /// Returns its [`RangeId`], bounds, and payload, or [`None`] for a free or out-of-limit
    /// address.
    ///
    /// Use [`Self::get`] when targeting a specific insertion by ID.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// let id = set.try_insert(va_range!(20..40), "kernel")?;
    /// assert_eq!(set.find_by_addr(va!(30)), Some((id, va_range!(20..40), &"kernel")));
    /// assert_eq!(set.find_by_addr(va!(50)), None);
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, &str>>(())
    /// ```
    pub fn find_by_addr(&self, addr: M) -> Option<(RangeId, AddrRange<M>, &P)> {
        let (_, candidate) = self.ranges_by_start.range(..=addr).next_back()?;
        candidate.range.contains(addr).then_some((
            candidate.id,
            candidate.range,
            &candidate.payload,
        ))
    }

    /// Finds the range containing the given address mutably.
    ///
    /// Returns its [`RangeId`], bounds, and a mutable reference to its payload, or [`None`] for a
    /// free or out-of-limit address.
    ///
    /// Use [`Self::get_mut`] when targeting a specific insertion by ID.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// let id = set.try_insert(va_range!(20..40), 1)?;
    /// if let Some((_, _, payload)) = set.find_by_addr_mut(va!(30)) {
    ///     *payload = 2;
    /// }
    /// assert_eq!(set.get(id), Some((va_range!(20..40), &2)));
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, i32>>(())
    /// ```
    pub fn find_by_addr_mut(&mut self, addr: M) -> Option<(RangeId, AddrRange<M>, &mut P)> {
        let (_, candidate) = self.ranges_by_start.range_mut(..=addr).next_back()?;
        candidate.range.contains(addr).then_some((
            candidate.id,
            candidate.range,
            &mut candidate.payload,
        ))
    }

    /// Removes the range with the given [`RangeId`].
    ///
    /// Returns the removed range and its payload, or [`None`] if no range with that ID exists.
    /// Use only IDs issued by this set. Removal merges the freed space with adjacent free ranges.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// let id = set.try_insert(va_range!(20..40), "kernel")?;
    /// assert_eq!(
    ///     set.remove(id),
    ///     Some((va_range!(20..40), "kernel"))
    /// );
    /// assert_eq!(set.find_free_range_at(va!(30)), Some(va_range!(0..100)));
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, &str>>(())
    /// ```
    pub fn remove(&mut self, id: RangeId) -> Option<(AddrRange<M>, P)> {
        let start = self.starts_by_id.remove(&id)?;
        let value = self
            .ranges_by_start
            .remove(&start)
            .unwrap_or_else(|| unreachable_inconsistency!());
        let mut merged = value.range;

        if let Some(left) = self.find_free_range_ending_at(merged.start) {
            self.remove_free_range(left);
            merged = AddrRange::new(left.start, merged.end);
        }

        if let Some(right) = self.find_free_range_starting_at(merged.end) {
            self.remove_free_range(right);
            merged = AddrRange::new(merged.start, right.end);
        }

        self.insert_free_range(merged);
        Some((value.range, value.payload))
    }

    /// Removes a free range from both free-range indexes.
    ///
    /// Panics with an internal inconsistency if either index does not contain the range.
    fn remove_free_range(&mut self, range: AddrRange<M>) {
        if !self
            .free_ranges_by_addr
            .remove(&AddrRangeByStart::new(range))
        {
            unreachable_inconsistency!();
        }
        if !self
            .free_ranges_by_size
            .remove(&AddrRangeBySize::new(range))
        {
            unreachable_inconsistency!();
        }
    }

    /// Inserts a free range into both free-range indexes.
    ///
    /// Keeps the address-ordered and size-ordered free-range indexes synchronized.
    fn insert_free_range(&mut self, range: AddrRange<M>) {
        self.free_ranges_by_addr
            .insert(AddrRangeByStart::new(range));
        self.free_ranges_by_size.insert(AddrRangeBySize::new(range));
    }

    /// Tries to insert a range into the set.
    ///
    /// Returns a new [`RangeId`] for the inserted range. Rejects an empty range, a range outside
    /// the limit, an overlap, or identifier exhaustion, in that order. On error the set is
    /// unchanged and the error carries the supplied payload.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// let id = set.try_insert(va_range!(20..40), "kernel")?;
    /// assert_eq!(set.get(id), Some((va_range!(20..40), &"kernel")));
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, &str>>(())
    /// ```
    pub fn try_insert(
        &mut self,
        range: AddrRange<M>,
        payload: P,
    ) -> Result<RangeId, TryInsertError<M, P>> {
        if range.is_empty() {
            return Err(TryInsertError::Empty { payload, range });
        }

        if !self.limit.contains_range(range) {
            return Err(TryInsertError::OutOfLimit {
                payload,
                range,
                limit: self.limit,
            });
        }

        let cursor = self
            .ranges_by_start
            .lower_bound(Bound::Excluded(&range.start));

        // Check whether the previous range overlaps with the new range.
        if let Some((_, candidate)) = cursor.peek_prev()
            && candidate.range.end > range.start
        {
            return Err(TryInsertError::Overlap {
                payload,
                existing: candidate.range,
            });
        }

        // Check whether the next range overlaps with the new range.
        if let Some((start, candidate)) = cursor.peek_next()
            && *start < range.end
        {
            return Err(TryInsertError::Overlap {
                payload,
                existing: candidate.range,
            });
        }

        let Some(next_id) = self.last_id.checked_add(1) else {
            return Err(TryInsertError::IdExhausted { payload });
        };
        let id = RangeId(next_id);

        // No overlap found. Replace the containing free range with any leftover pieces.
        let free_range = self.find_free_range_at(range.start).unwrap_or_else(|| {
            unreachable_inconsistency!();
        });
        debug_assert!(free_range.contains_range(range));
        self.remove_free_range(free_range);

        self.ranges_by_start
            .insert(range.start, RangeInSet { id, range, payload });
        self.starts_by_id.insert(id, range.start);
        self.last_id = next_id;

        if free_range.start < range.start {
            let new_free_range = AddrRange::new(free_range.start, range.start);
            self.insert_free_range(new_free_range);
        }

        if free_range.end > range.end {
            let new_free_range = AddrRange::new(range.end, free_range.end);
            self.insert_free_range(new_free_range);
        }

        Ok(id)
    }

    /// Finds a free range of at least the given size.
    ///
    /// Returns the smallest free range whose size is at least `size`, or `None` when no free range
    /// is large enough. Among free ranges of the same size, the one with the lowest start address
    /// is returned.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..40), ())?;
    /// assert_eq!(set.find_free_range(30), Some(va_range!(40..100)));
    /// assert_eq!(set.find_free_range(70), None);
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, ()>>(())
    /// ```
    pub fn find_free_range(&self, size: usize) -> Option<AddrRange<M>> {
        let cursor = self
            .free_ranges_by_size
            .lower_bound(Bound::Included(&AddrRangeBySize::dummy_lower(size)));
        Some(cursor.peek_next()?.0)
    }

    /// Finds the free range containing the given address.
    ///
    /// Returns the free range containing the address, or `None` when the address is occupied or
    /// outside the set limit.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..40), ())?;
    /// assert_eq!(set.find_free_range_at(va!(10)), Some(va_range!(0..20)));
    /// assert_eq!(set.find_free_range_at(va!(30)), None);
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, ()>>(())
    /// ```
    pub fn find_free_range_at(&self, addr: M) -> Option<AddrRange<M>> {
        let cursor = self
            .free_ranges_by_addr
            .lower_bound(Bound::Included(&AddrRangeByStart::dummy_lower(addr)));

        if let Some(candidate) = cursor.peek_next()
            && candidate.start == addr
        {
            return Some(candidate.0);
        }

        let candidate = cursor.peek_prev()?;
        candidate.contains(addr).then_some(candidate.0)
    }

    /// Finds the free range ending at the given address.
    ///
    /// Returns `None` when the previous free range does not end exactly at the address.
    fn find_free_range_ending_at(&self, addr: M) -> Option<AddrRange<M>> {
        let cursor = self
            .free_ranges_by_addr
            .lower_bound(Bound::Included(&AddrRangeByStart::dummy_lower(addr)));
        let candidate = cursor.peek_prev()?;

        (candidate.end == addr).then_some(candidate.0)
    }

    /// Finds the free range starting at the given address.
    ///
    /// Returns `None` when the next free range does not start exactly at the address.
    fn find_free_range_starting_at(&self, addr: M) -> Option<AddrRange<M>> {
        let cursor = self
            .free_ranges_by_addr
            .lower_bound(Bound::Included(&AddrRangeByStart::dummy_lower(addr)));
        let candidate = cursor.peek_next()?;

        (candidate.start == addr).then_some(candidate.0)
    }

    /// Gets the address limit of the range set.
    ///
    /// Returns the fixed address range that bounds all occupied and free ranges tracked by the set.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let set = RangeSet::<VirtAddr>::new(va_range!(0..100));
    /// assert_eq!(set.limit(), va_range!(0..100));
    /// ```
    pub const fn limit(&self) -> AddrRange<M> {
        self.limit
    }

    /// Returns an iterator over the occupied ranges.
    ///
    /// The ranges are yielded in increasing start-address order, each with a reference to its
    /// payload.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(60..80), "stack")?;
    /// set.try_insert(va_range!(20..40), "kernel")?;
    /// let payloads: Vec<&str> = set.iter().map(|(_, payload)| *payload).collect();
    /// assert_eq!(payloads, ["kernel", "stack"]);
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, &str>>(())
    /// ```
    pub fn iter(&self) -> impl Iterator<Item = (AddrRange<M>, &P)> {
        self.ranges_by_start
            .values()
            .map(|entry| (entry.range, &entry.payload))
    }

    /// Returns an iterator over the free ranges by address.
    ///
    /// The ranges are yielded in increasing start-address order.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{AddrRange, VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..90), ())?;
    /// let free: Vec<AddrRange<VirtAddr>> = set.free_ranges_by_addr().collect();
    /// assert_eq!(
    ///     free,
    ///     [va_range!(0..20), va_range!(90..100)]
    /// );
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, ()>>(())
    /// ```
    pub fn free_ranges_by_addr(&self) -> impl Iterator<Item = AddrRange<M>> {
        self.free_ranges_by_addr.iter().map(|range| range.0)
    }

    /// Returns an iterator over the free ranges by size.
    ///
    /// The ranges are yielded in increasing size order, and ranges of the same size are yielded in
    /// increasing start-address order.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{AddrRange, VirtAddr, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..90), ())?;
    /// let free: Vec<AddrRange<VirtAddr>> = set.free_ranges_by_size().collect();
    /// assert_eq!(
    ///     free,
    ///     [va_range!(90..100), va_range!(0..20)]
    /// );
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, ()>>(())
    /// ```
    pub fn free_ranges_by_size(&self) -> impl Iterator<Item = AddrRange<M>> {
        self.free_ranges_by_size.iter().map(|range| range.0)
    }
}

/// A debug view of the occupied ranges in a range set.
///
/// It formats the ranges as a map from each range to its payload.
struct OccupiedRangesDebug<'a, M: MemoryAddr, P, A: Allocator + Clone>(&'a RangeSet<M, P, A>);

/// Formats occupied ranges for debugging.
///
/// The ranges are written in increasing start-address order.
impl<M: MemoryAddr + fmt::Debug, P: fmt::Debug, A: Allocator + Clone> fmt::Debug
    for OccupiedRangesDebug<'_, M, P, A>
{
    /// Writes the occupied ranges as a map.
    ///
    /// Each entry maps a range to its payload.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map().entries(self.0.iter()).finish()
    }
}

/// A debug view of the free ranges in a range set.
///
/// It formats the ranges as a list.
struct FreeRangesDebug<'a, M: MemoryAddr, P, A: Allocator + Clone>(&'a RangeSet<M, P, A>);

/// Formats free ranges for debugging.
///
/// The ranges are written in increasing start-address order.
impl<M: MemoryAddr + fmt::Debug, P, A: Allocator + Clone> fmt::Debug
    for FreeRangesDebug<'_, M, P, A>
{
    /// Writes the free ranges as a list.
    ///
    /// The size-ordered index contains the same ranges and is not written.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.free_ranges_by_addr())
            .finish()
    }
}

/// Formats range sets for debugging.
///
/// The output lists the limit, the occupied ranges with their payloads, and the free ranges by
/// address.
impl<M: MemoryAddr + fmt::Debug, P: fmt::Debug, A: Allocator + Clone> fmt::Debug
    for RangeSet<M, P, A>
{
    /// Writes the limit, occupied ranges, and free ranges.
    ///
    /// The allocator is not written.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RangeSet")
            .field("limit", &self.limit)
            .field("occupied", &OccupiedRangesDebug(self))
            .field("free", &FreeRangesDebug(self))
            .finish()
    }
}
