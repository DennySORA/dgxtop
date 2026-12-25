//! Step 7: inconsistency check.
//!
//! Only comparable (non-counter), time-aligned candidates are compared: device
//! time when both report it, else read time (weaker evidence, flagged).
//! Different confirmed origins beyond tolerance are a conflict; aliases and
//! unknown origins only add diagnostic notes. Values are never averaged and
//! the lower one is never preferred. With at most four candidates there are
//! at most six pairs.

use std::collections::BTreeSet;

use dgxtop_core::metric::CanonicalUnit;
use dgxtop_core::observation::Observation;
use dgxtop_core::quality::RawKind;

use super::Assessed;
use super::assess::confirmed_origin;
use super::ranking::Ranking;
use crate::shared::reasons;

/// Readings this close in time are of the same moment.
pub(crate) const ALIGNMENT_TOLERANCE_NS: u64 = 250_000_000;
/// Two temperatures of the same thing further apart than this contradict
/// each other, in degrees Celsius.
const TEMPERATURE_TOLERANCE_DEG_C: f64 = 8.0;
/// The same for other gauges, as a share of the larger one.
const RELATIVE_TOLERANCE: f64 = 0.1;

/// Findings of the pairwise comparison.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Consistency {
    /// Candidate indices of independent origins that disagree.
    pub conflicting: BTreeSet<usize>,
    /// Largest spread among compared pairs (canonical unit).
    pub spread: Option<f64>,
    /// Tolerance applied to the pair with the largest spread.
    pub tolerance: Option<f64>,
    pub notes: Vec<&'static str>,
    pub comparisons: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Relation {
    /// Same confirmed origin: diagnostic comparison only.
    Alias,
    /// Different confirmed origins: a disagreement is a conflict.
    Independent,
    /// At least one origin is unknown: uncertainty, never a vote.
    Unconfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alignment {
    DeviceTime,
    ReadTime,
}

pub(crate) fn check(
    assessed: &[Assessed<'_, '_>],
    ranking: &Ranking,
    unit: CanonicalUnit,
) -> Consistency {
    let comparer = Comparer { assessed, unit };
    let mut report = Consistency::default();
    for (position, &left) in ranking.order.iter().enumerate() {
        for &right in &ranking.order[position + 1..] {
            if let Some(relation) = relation(ranking, assessed, left, right) {
                comparer.compare(&mut report, left, right, relation);
            }
        }
    }
    report.notes.sort_unstable();
    report.notes.dedup();
    report
}

struct Comparer<'r, 'c, 'a> {
    assessed: &'r [Assessed<'c, 'a>],
    unit: CanonicalUnit,
}

impl Comparer<'_, '_, '_> {
    fn compare(&self, report: &mut Consistency, left: usize, right: usize, relation: Relation) {
        let (first, second) = (&self.assessed[left], &self.assessed[right]);
        if !comparable(first) || !comparable(second) {
            return;
        }
        let Some(alignment) = alignment(first.candidate.observation, second.candidate.observation)
        else {
            return;
        };
        let (Some(a), Some(b)) = (first.value(), second.value()) else {
            return;
        };
        let (a, b) = (a.to_f64_lossy(), b.to_f64_lossy());
        let spread = (a - b).abs();
        let tolerance = tolerance_for(self.unit, a, b);
        report.comparisons += 1;
        if report.spread.is_none_or(|largest| spread > largest) {
            report.spread = Some(spread);
            report.tolerance = Some(tolerance);
        }
        if spread <= tolerance {
            return;
        }
        match relation {
            Relation::Independent => {
                report.conflicting.insert(left);
                report.conflicting.insert(right);
                if alignment == Alignment::ReadTime {
                    report.notes.push(reasons::ALIGNED_BY_READ_TIME);
                }
            }
            Relation::Alias => report.notes.push(reasons::ALIAS_DISAGREEMENT),
            Relation::Unconfirmed => report.notes.push(reasons::UNCONFIRMED_ORIGIN_DISAGREEMENT),
        }
    }
}

/// Pairs worth comparing. An alias is compared only with the entry of its
/// own origin: comparing it with another origin would count that origin twice.
fn relation(
    ranking: &Ranking,
    assessed: &[Assessed<'_, '_>],
    left: usize,
    right: usize,
) -> Option<Relation> {
    let (left_alias, right_alias) = (ranking.alias_of[left], ranking.alias_of[right]);
    if left_alias.is_some() || right_alias.is_some() {
        let same_origin = left_alias == Some(right)
            || right_alias == Some(left)
            || (left_alias.is_some() && left_alias == right_alias);
        return same_origin.then_some(Relation::Alias);
    }
    let confirmed = confirmed_origin(assessed[left].candidate.observation).is_some()
        && confirmed_origin(assessed[right].candidate.observation).is_some();
    Some(if confirmed {
        Relation::Independent
    } else {
        Relation::Unconfirmed
    })
}

/// Counters are not compared: cumulative totals from different sources start
/// at different points and say nothing about agreement.
fn comparable(entry: &Assessed<'_, '_>) -> bool {
    entry.candidate.raw_kind != RawKind::Counter
}

fn alignment(first: &Observation, second: &Observation) -> Option<Alignment> {
    let (apart, alignment) = match (first.device_sample_boot_ns, second.device_sample_boot_ns) {
        (Some(a), Some(b)) => (a.abs_diff(b), Alignment::DeviceTime),
        _ => (
            first
                .read_finished_boot_ns
                .abs_diff(second.read_finished_boot_ns),
            Alignment::ReadTime,
        ),
    };
    (apart <= ALIGNMENT_TOLERANCE_NS).then_some(alignment)
}

fn tolerance_for(unit: CanonicalUnit, a: f64, b: f64) -> f64 {
    if unit == CanonicalUnit::DegC {
        TEMPERATURE_TOLERANCE_DEG_C
    } else {
        RELATIVE_TOLERANCE * a.abs().max(b.abs())
    }
}
