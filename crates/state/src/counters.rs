//! Visible counters of the live state (finer than `StoreHealth`).

/// Monotonic counters exposed through `SharedSnapshot::counters`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(
    clippy::struct_field_names,
    reason = "each field is a monotonic counter, named as counters are reported"
)]
pub struct StoreCounters {
    pub commits_total: u64,
    pub duplicate_batches_total: u64,
    /// Conflicts and every `Rejected*` acknowledgement.
    pub rejected_batches_total: u64,
    pub gaps_total: u64,
    /// `record_gap` calls with `end <= start` (ignored).
    pub invalid_gaps_total: u64,
}

const fn add(counter: &mut u64, amount: u64) {
    *counter = counter.saturating_add(amount);
}

impl StoreCounters {
    pub(crate) const fn count_commit(&mut self) {
        add(&mut self.commits_total, 1);
    }

    pub(crate) const fn count_duplicate(&mut self) {
        add(&mut self.duplicate_batches_total, 1);
    }

    pub(crate) const fn count_rejection(&mut self) {
        add(&mut self.rejected_batches_total, 1);
    }

    pub(crate) const fn count_gap(&mut self) {
        add(&mut self.gaps_total, 1);
    }

    pub(crate) const fn count_invalid_gap(&mut self) {
        add(&mut self.invalid_gaps_total, 1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counters never wrap: a total at its maximum stays there.
    #[test]
    fn counters_saturate() {
        let mut counters = StoreCounters {
            gaps_total: u64::MAX - 1,
            ..StoreCounters::default()
        };
        counters.count_gap();
        counters.count_gap();
        assert_eq!(counters.gaps_total, u64::MAX);
    }
}
