//! Which byte ranges of a stream have arrived.

/// Sorted, non-overlapping, non-adjacent half-open byte ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RangeSet {
    ranges: Vec<(u64, u64)>,
}

impl RangeSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn as_slice(&self) -> &[(u64, u64)] {
        &self.ranges
    }

    pub fn insert(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        // First range that ends at or after `start` (touching ranges merge).
        let i = self.ranges.partition_point(|&(_, e)| e < start);
        let mut new = (start, end);
        let mut j = i;
        while j < self.ranges.len() && self.ranges[j].0 <= new.1 {
            new.0 = new.0.min(self.ranges[j].0);
            new.1 = new.1.max(self.ranges[j].1);
            j += 1;
        }
        self.ranges.splice(i..j, std::iter::once(new));
    }

    /// End of the range containing `pos`, if `pos` has arrived.
    pub fn covered_end(&self, pos: u64) -> Option<u64> {
        let i = self.ranges.partition_point(|&(_, e)| e <= pos);
        self.ranges
            .get(i)
            .filter(|&&(s, _)| s <= pos)
            .map(|&(_, e)| e)
    }

    /// First byte at or after `pos` that hasn't arrived.
    pub fn next_missing(&self, pos: u64) -> u64 {
        self.covered_end(pos).unwrap_or(pos)
    }

    /// Start of the first range beginning after `pos`.
    pub fn next_start_after(&self, pos: u64) -> Option<u64> {
        let i = self.ranges.partition_point(|&(s, _)| s <= pos);
        self.ranges.get(i).map(|&(s, _)| s)
    }

    pub fn covered_bytes(&self) -> u64 {
        self.ranges.iter().map(|&(s, e)| e - s).sum()
    }

    /// Whether `0..total` has fully arrived.
    pub fn is_complete(&self, total: u64) -> bool {
        total == 0
            || self
                .ranges
                .first()
                .is_some_and(|&(s, e)| s == 0 && e >= total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_merges_and_queries() {
        let mut r = RangeSet::new();
        r.insert(10, 20);
        r.insert(30, 40);
        r.insert(20, 25);
        assert_eq!(r.as_slice(), &[(10, 25), (30, 40)]);
        r.insert(5, 35);
        assert_eq!(r.as_slice(), &[(5, 40)]);
        r.insert(50, 60);
        assert_eq!(r.covered_end(5), Some(40));
        assert_eq!(r.covered_end(39), Some(40));
        assert_eq!(r.covered_end(40), None);
        assert_eq!(r.covered_end(4), None);
        assert_eq!(r.next_missing(7), 40);
        assert_eq!(r.next_missing(45), 45);
        assert_eq!(r.next_start_after(41), Some(50));
        assert_eq!(r.next_start_after(55), None);
        assert_eq!(r.covered_bytes(), 45);
        assert!(!r.is_complete(60));
        r.insert(0, 60);
        assert!(r.is_complete(60));
    }
}
