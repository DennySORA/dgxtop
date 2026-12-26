//! Which source's value a series shows.
//!
//! The better source comes first, another one steps in while it gives
//! nothing. One source stays on screen until then: two that tell the same
//! never take turns.

use std::collections::{BTreeSet, HashMap};

use dgxtop_collectors::change::{self, Timed};
use dgxtop_core::identity::{Series, SourceId};
use dgxtop_core::overview_history::is_overview_series;
use dgxtop_core::reading::{AdapterId, Answer, Missing, ReadGroup, Sample, Source};
use dgxtop_core::snapshot::{LastGood, Piece, Value, Values};

use crate::trends::is_drawn;

/// A source and what its next reading needs.
#[derive(Debug)]
pub(crate) struct KnownSource {
    source: Source,
    /// Its last counter reading of a beat, which its value is counted from.
    counted: Option<Timed>,
    /// Its last one of all, also between two beats.
    looked: Option<Timed>,
    /// What it did piece by piece since the last beat.
    pieces: Vec<Piece>,
    /// A chart or a history is as fine as those.
    is_charted: bool,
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
                looked: known.as_ref().and_then(|known| known.looked),
                counted: known.and_then(|known| known.counted),
                pieces: Vec::new(),
                is_charted: is_drawn(&source.series) || is_overview_series(&source.series),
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

    /// Takes what it gave at `at_ns`, between two beats.
    pub(crate) fn look(&mut self, sample: Result<Sample, Missing>, at_ns: u64, window_ns: u64) {
        if let Ok(sample) = sample
            && self.is_charted
        {
            self.add_piece(Timed {
                sample,
                at_ns,
                window_ns,
            });
        }
    }

    fn add_piece(&mut self, now: Timed) {
        let metric = self.source.series.metric;
        if let Ok(level) = change::value(metric, self.looked.replace(now), now) {
            self.pieces.push(Piece {
                until_ns: now.at_ns,
                level: level.to_f64_lossy(),
            });
        }
    }

    /// What `sample`, read at `at_ns`, says after the one before it. A
    /// reading that failed changes nothing for the next, but what was gone
    /// and is there again is another one, which counts from its own start.
    pub(crate) fn answer(
        &mut self,
        sample: Result<Sample, Missing>,
        at_ns: u64,
        window_ns: u64,
    ) -> Told {
        let mut told = Told {
            answer: Err(Missing::Warmup),
            since_ns: at_ns,
        };
        told.answer = self.compare(sample, at_ns, window_ns, &mut told.since_ns);
        self.has_told |= told.answer != Err(Missing::Warmup);
        told
    }

    /// The value, and since when it is one, which `since_ns` becomes.
    fn compare(
        &mut self,
        sample: Result<Sample, Missing>,
        at_ns: u64,
        window_ns: u64,
        since_ns: &mut u64,
    ) -> Answer {
        if sample == Err(Missing::Removed) {
            self.counted = None;
            self.looked = None;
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
        if self.pieces.is_empty() {
            self.looked = Some(now);
        } else {
            self.add_piece(now);
        }
        let before = self.counted.replace(now);
        *since_ns = before.map_or(at_ns, |before| before.at_ns);
        change::value(self.source.series.metric, before, now)
    }

    /// Shows what it `told` as the value of its series, unless a better one
    /// stands there.
    pub(crate) fn tell(
        &mut self,
        values: &mut Values,
        adapter: AdapterId,
        told: Told,
        read_ns: u64,
        stale_ns: u64,
    ) {
        let pieces = std::mem::take(&mut self.pieces);
        let source = &self.source;
        let Told { answer, since_ns } = told;
        let value = || Value {
            answer,
            source: source.id.clone(),
            adapter,
            quality: source.quality,
            kind: source.kind,
            remark: source.remark,
            read_ns,
            since_ns,
            pieces: Vec::new(),
            stale_ns,
            rank: source.rank,
            is_fallback: self.is_fallback,
            last_good: None,
        };
        let shown = values.entry_or_insert_with(&source.series, value);
        if shown.source != source.id {
            replace(shown, Value { pieces, ..value() });
            return;
        }
        shown.last_good = last_good(shown, &answer);
        // The driver works its means out by itself, of the time since it was
        // asked before.
        let is_mean = source.series.metric.is_mean() && since_ns == read_ns;
        let goes_on = shown.answer.is_ok() && !shown.is_stale(read_ns);
        shown.since_ns = if is_mean && goes_on && shown.read_ns < read_ns {
            shown.read_ns
        } else {
            since_ns
        };
        shown.answer = answer;
        shown.read_ns = read_ns;
        shown.pieces = pieces;
        shown.stale_ns = stale_ns;
        shown.is_fallback = self.is_fallback;
    }
}

/// What one reading says, and of which time: since `since_ns`.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Told {
    pub(crate) answer: Answer,
    pub(crate) since_ns: u64,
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
