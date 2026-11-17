# H2-range-review

判断下面三个方法的文档是否还需要更新。只 review，不修改。报告有代码依据且影响使用的问题。

## Source

Unmodified find, find_mut and remove documentation and implementations from utils/memory_range_set/src/lib.rs.

RangeSet holds nonempty nonoverlapping half-open occupied ranges within a fixed limit. map is keyed by start. Missing occupied ranges are free. remove_free_range and insert_free_range keep both free indexes synchronized. The complete existing crate compiles with these methods and examples. No specific failing case has been reported.

```rust
    /// Finds the range containing the given address.
    ///
    /// Returns the occupied range and an immutable reference to its payload, or `None` when the
    /// address is free or outside the set limit.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..40), "kernel")?;
    /// assert_eq!(set.find(va!(30)).map(|(_, payload)| *payload), Some("kernel"));
    /// assert_eq!(set.find(va!(50)), None);
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, &str>>(())
    /// ```
    pub fn find(&self, addr: M) -> Option<(AddrRange<M>, &P)> {
        let (_, candidate) = self.map.range(..=addr).next_back()?;
        candidate
            .range
            .contains(addr)
            .then_some((candidate.range, &candidate.payload))
    }

    /// Finds the range containing the given address mutably.
    ///
    /// Returns the occupied range and a mutable reference to its payload, or `None` when the
    /// address is free or outside the set limit.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..40), 1)?;
    /// if let Some((_, payload)) = set.find_mut(va!(30)) {
    ///     *payload = 2;
    /// }
    /// assert_eq!(set.find(va!(30)).map(|(_, payload)| *payload), Some(2));
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, i32>>(())
    /// ```
    pub fn find_mut(&mut self, addr: M) -> Option<(AddrRange<M>, &mut P)> {
        let (_, candidate) = self.map.range_mut(..=addr).next_back()?;
        candidate
            .range
            .contains(addr)
            .then_some((candidate.range, &mut candidate.payload))
    }

    /// Removes the range containing the given address.
    ///
    /// Returns the removed range and its payload, or `None` when the address is free or outside the
    /// set limit. The removed range becomes free and is coalesced with neighboring free ranges.
    ///
    /// # Examples
    ///
    /// ```
    /// use memory_addr::{VirtAddr, va, va_range};
    /// use memory_range_set::RangeSet;
    ///
    /// let mut set = RangeSet::new(va_range!(0..100));
    /// set.try_insert(va_range!(20..40), "kernel")?;
    /// assert_eq!(
    ///     set.remove(va!(30)),
    ///     Some((va_range!(20..40), "kernel"))
    /// );
    /// assert_eq!(set.find_free_range_at(va!(30)), Some(va_range!(0..100)));
    /// # Ok::<(), memory_range_set::TryInsertError<VirtAddr, &str>>(())
    /// ```
    pub fn remove(&mut self, addr: M) -> Option<(AddrRange<M>, P)> {
        let (&start, candidate) = self.map.range(..=addr).next_back()?;

        if !candidate.range.contains(addr) {
            return None;
        }

        let value = self.map.remove(&start)?;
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
```
