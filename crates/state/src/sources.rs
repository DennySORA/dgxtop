//! Which source's value a series shows.
//!
//! The better source comes first, another one steps in while it gives
//! nothing. One source stays on screen until then: two that tell the same
//! never take turns.

use std::collections::{BTreeSet, HashMap};

use dgxtop_collectors::change::{self, Timed};
use dgxtop_core::identity::{Series, SourceId};
use dgxtop_core::reading::{AdapterId, Answer, Missing, ReadGroup, Sample, Source};
use dgxtop_core::snapshot::{LastGood, Value, Values};

/// A source and what its next reading needs.
#[derive(Debug)]
pub(crate) struct KnownSource {
    source: Source,
    /// Its last counter reading.
    counted: Option<Timed>,
    /// It said all it can: a value, or why there is none.
    has_told: bool,
    /// Another source of the series is better.
    is_fallback: bool,
}

/// The sources of a catalog `now`, each with the reading it had `before`.
pub(crate) fn carried_over(before: &mut Vec<KnownSource>, now: Vec<Source>) -> Vec<KnownSource> {
    // One place can tell several series: a CPU's row all shares of its time.
    let key = |source: &Source| (source.id.clone(), source.series.clone());
    let mut before: HashMap<(SourceId, Series), KnownSource> = before
        .drain(..)
        .map(|known| (key(&known.source), known))
        .collect();
    now.into_iter()
        .map(|source| {
            let known = before.remove(&key(&source));
            KnownSource {
                has_told: known.as_ref().is_some_and(|known| known.has_told),
                counted: known.and_then(|known| known.counted),
                source,
                is_fallback: false,
            }
        })
        .collect()
}

/// Finds out which of all sources have a better one.
pub(crate) fn rank<'a>(sources: impl Iterator<Item = &'a mut KnownSource>) {
    let sources: Vec<&mut KnownSource> = sources.collect();
    let mut best: HashMap<Series, u8> = HashMap::with_capacity(sources.len());
    for known in &sources {
        let rank = best
            .entry(known.source.series.clone())
            .or_insert(known.source.rank);
        *rank = (*rank).min(known.source.rank);
    }
    for known in sources {
        let best = best.get(&known.source.series);
        known.is_fallback = best.is_some_and(|best| known.source.rank > *best);
    }
}

impl KnownSource {
    pub(crate) const fn place(&self) -> (&SourceId, &Series) {
        (&self.source.id, &self.source.series)
    }

    /// Whether it has nothing to add to what it told, now that the groups in
    /// `read` were read. One that said nothing then has nothing to say: an
    /// idle CPU has no frequency.
    pub(crate) fn has_told(&self, read: &BTreeSet<ReadGroup>) -> bool {
        self.has_told || (self.counted.is_none() && read.contains(&self.source.group))
    }

    /// What `sample`, read at `at_ns`, says after the one before it. A
    /// reading that failed changes nothing for the next, but what was gone
    /// and is there again is another one, which counts from its own start.
    pub(crate) fn answer(
        &mut self,
        sample: Result<Sample, Missing>,
        at_ns: u64,
        window_ns: u64,
    ) -> Answer {
        let answer = self.compare(sample, at_ns, window_ns);
        self.has_told |= answer != Err(Missing::Warmup);
        answer
    }

    fn compare(&mut self, sample: Result<Sample, Missing>, at_ns: u64, window_ns: u64) -> Answer {
        if sample == Err(Missing::Removed) {
            self.counted = None;
        }
        let sample = sample?;
        if let Sample::Level(level) = sample {
            return Ok(level);
        }
        let now = Timed {
            sample,
            at_ns,
            window_ns,
        };
        change::value(self.source.series.metric, self.counted.replace(now), now)
    }

    /// Shows `answer` as the value of the source's series, unless a better
    /// one stands there.
    pub(crate) fn tell(
        &self,
        values: &mut Values,
        adapter: AdapterId,
        answer: Answer,
        read_ns: u64,
        stale_ns: u64,
    ) {
        let source = &self.source;
        let value = || Value {
            answer,
            source: source.id.clone(),
            adapter,
            quality: source.quality,
            kind: source.kind,
            remark: source.remark,
            read_ns,
            stale_ns,
            rank: source.rank,
            is_fallback: self.is_fallback,
            last_good: None,
        };
        let shown = values.entry_or_insert_with(&source.series, value);
        if shown.source != source.id {
            replace(shown, value());
            return;
        }
        shown.last_good = last_good(shown, &answer);
        shown.answer = answer;
        shown.read_ns = read_ns;
        shown.stale_ns = stale_ns;
        shown.is_fallback = self.is_fallback;
    }
}

/// Shows `value` as the value of `series`, unless a better one stands there.
pub(crate) fn show(values: &mut Values, series: &Series, value: Value) {
    let shown = values.entry_or_insert_with(series, || value.clone());
    if shown.source == value.source && shown.rank == value.rank {
        *shown = Value {
            last_good: last_good(shown, &value.answer),
            ..value
        };
    } else {
        replace(shown, value);
    }
}

/// Puts the value of another source in place of `shown`: a better one, or
/// any that has something while `shown` has nothing.
fn replace(shown: &mut Value, value: Value) {
    let has_nothing = shown.current(value.read_ns).is_none();
    let steps_in = has_nothing && (value.answer.is_ok() || shown.is_stale(value.read_ns));
    let is_better = value.rank < shown.rank && (value.answer.is_ok() || has_nothing);
    if steps_in || is_better {
        *shown = Value {
            last_good: last_good(shown, &value.answer),
            ..value
        };
    }
}

/// What to show beside `answer` while that is a reason.
fn last_good(shown: &Value, answer: &Answer) -> Option<LastGood> {
    if answer.is_ok() {
        return None;
    }
    let had = shown.answer.ok().map(|value| LastGood {
        value,
        read_ns: shown.read_ns,
    });
    had.or(shown.last_good)
}
