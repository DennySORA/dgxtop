//! A span of a series as one bucket (D-82): the merge of the aligned
//! buckets that cover it, the coarsest that fit for its old part and finer
//! ones toward its end, down to what is still being filled. Never a sliding
//! average: every piece is a fixed bucket of the local clock, so a window's
//! mean, peak and energy are exact merges of what the sizes hold, and stay
//! right after the finer sizes (or the archive's minutes) let old time go.

use dgxtop_core::tiers::Tier;

use crate::bucket::Bucket;
use crate::series::TieredSeries;

/// The coarsest size whose bucket starts at `cursor`, ends by `end` and
/// is still held: the piece a window takes whole there.
pub(crate) fn whole_fit<B: Bucket>(
    series: &TieredSeries<B>,
    cursor: i64,
    end: i64,
) -> Option<Tier> {
    let shift = series.shift_ns();
    Tier::ALL.into_iter().rev().find(|tier| {
        tier.align(cursor, shift) == cursor
            && cursor.saturating_add(tier.step_i64()) <= end
            && series.holds(*tier, cursor)
    })
}

/// Merges `tier`'s bucket at `start` with what its finer sizes still fill
/// of that time (not merged into it yet), each piece once.
pub(crate) fn take_bucket_at<B: Bucket>(
    series: &TieredSeries<B>,
    tier: Tier,
    start: i64,
    merged: &mut B,
) {
    if let Some(kept) = series.kept_at(tier, start) {
        merged.merge(kept);
    }
    if let Some(filling) = series
        .filling_of(tier)
        .filter(|filling| filling.start_utc_ns() == start)
    {
        merged.merge(filling);
    }
    let shift = series.shift_ns();
    for unmerged in series
        .unmerged(tier)
        .filter(|unmerged| tier.align(unmerged.start_utc_ns(), shift) == start)
    {
        merged.merge(unmerged);
    }
}
