//! `HistoryService`: bounded Overview History reads for the view that shows
//! (D-46, D-48, D-82).
//!
//! * Charts: the overview's series over a longer window, as the
//!   presentation picks them ([`HistoryChartSpec`]): the CPU total, the RAM
//!   in use, each GPU's series and the rates of a disk and an interface.
//!   Bars (D-78, D-82): a bar of the chosen size (`1m` to `24h`, D-80) for
//!   each column of a plot, aligned to the local clock and ending with the
//!   bar being filled now ([`BarGrid`]); a bar is the mean of the time it
//!   holds, a time without data is a gap. Every chart draws the same bars,
//!   so all of them share one time axis.
//! * The history answers them from its own sizes (`OverviewReader`, D-82),
//!   which are its cache: each round asks a chart's whole window and gets
//!   its bars, the window's mean, peak and time held and, for a memory
//!   chart, the tracked processes' parts (D-64, D-99). The service keeps
//!   only the latest answer of each read and shapes the view; a round's
//!   view is built once, when its last answer arrives.
//! * Only the history view reads, and the GPU view (D-118): the last
//!   [`POWER_PEAK_DAYS`] days of power of each GPU that reports no power
//!   limit, whose peak scales its power bar. A view, bar size, chart or
//!   column change bumps the charts' generation, cancels the running reads
//!   and makes their late answers stale. At most `queues.history_requests`
//!   reads run at once, each with deadline
//!   `now + runtime.history_deadline_ms`. Refreshed at the bar size (5 s to
//!   60 s), three times slower while throttled.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;

use dgxtop_core::clock::{NANOS_PER_MILLI, TimeProvider, ms_to_ns};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::errors::ErrorDetail;
use dgxtop_core::history::{MAX_HISTORY_POINTS, SeriesInEveryBoot};
use dgxtop_core::identity::{EntityId, MetricKey};
use dgxtop_core::metric::{CanonicalUnit, descriptor};
use dgxtop_core::overview_history::{
    OverviewAnswer, OverviewBars, OverviewBucket, OverviewRequest,
};
use dgxtop_core::ports::{CancelFlag, Dispatch, DispatchError, HistoryJob};
use dgxtop_core::tiers::{BarSize, Tier};
use dgxtop_core::view::{
    DiskHistory, HistoryChartKind, HistoryChartView, HistoryPart, HistoryPointView, HistoryView,
    SessionState, history_plot_columns,
};
use uuid::Uuid;

/// Refresh bounds: bars refresh at their size, at least every 5 s, at most
/// once a minute.
const MIN_REFRESH_MS: u64 = 5_000;
const MAX_REFRESH_MS: u64 = 60_000;
/// While throttled, refreshes are this many times rarer.
const LIMITED_REFRESH_FACTOR: u64 = 3;
/// Grace after a job deadline before the slot is reclaimed locally.
const RESULT_GRACE_NS: u64 = 100 * NANOS_PER_MILLI;
/// Fewest bars a chart draws; the history view keeps them all (the Viewer
/// merges them into its columns).
pub(crate) const MIN_DISPLAY_POINTS: u32 = 60;
/// Charts a view reads; the presentation picks at most this many: the
/// host's fifteen (D-50, D-106, D-135, D-137, D-148) and six for each of
/// eight GPUs.
pub(crate) const MAX_CHARTS: usize = 63;
/// Bar size of the charts when the screen gives none.
const DEFAULT_BAR: BarSize = BarSize::OneMinute;
/// Days of power the GPU view reads, a bar each (D-118); the history keeps
/// 300 bars of each size whatever the archive's retention (D-82).
const POWER_PEAK_DAYS: u32 = 30;

/// What the charts draw (D-78, D-82): `columns` bars of `bar` on
/// the local clock, the last one being filled now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BarGrid {
    bar: BarSize,
    columns: u32,
}

impl BarGrid {
    fn new(bar: BarSize, columns: u32) -> Self {
        Self {
            bar: match bar.for_overview() {
                BarSize::Auto => DEFAULT_BAR,
                fixed => fixed,
            },
            columns: columns.max(1),
        }
    }

    fn tier(self) -> Tier {
        self.bar.tier().unwrap_or(Tier::OneMinute)
    }

    fn span_ns(self) -> u64 {
        self.tier()
            .step_ns()
            .saturating_mul(u64::from(self.columns))
    }

    /// `[start, end)` at `utc_ns`: the bars ending with the one holding it.
    fn window_at(self, utc_ns: i64, shift_ns: i64) -> (i64, i64) {
        self.tier()
            .window_ending_at(utc_ns, shift_ns, i64::from(self.columns))
    }

    fn refresh_ms(self) -> u64 {
        (self.tier().step_ns() / 1_000_000).clamp(MIN_REFRESH_MS, MAX_REFRESH_MS)
    }
}

/// A series of the history view, picked by the presentation (D-46).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HistoryChartSpec {
    pub(crate) kind: HistoryChartKind,
    /// The device charted; empty for the host's CPU and memory.
    pub(crate) subject: String,
    pub(crate) key: MetricKey,
    /// Fixed top of the scale; `None` scales the chart to its peak.
    pub(crate) scale_max: Option<f64>,
    /// The GPUs whose tracked processes' parts the chart stacks (a GPU's
    /// memory, or the unified GPUs under the RAM used, D-64); empty for
    /// other charts.
    pub(crate) parts_of: BTreeSet<EntityId>,
}

/// What the presentation picks for the view that shows: the charts drawn
/// over its window.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct HistoryPicks {
    pub(crate) charts: Vec<HistoryChartSpec>,
}

/// What the presentation picks the series from.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ChartRequest<'a> {
    /// The view that shows: the history view's charts, or the GPU view's
    /// power (D-118).
    pub(crate) view: ViewKind,
    /// The charts it shows now, so a pick can keep a device.
    pub(crate) shown: &'a [HistoryChartSpec],
}

/// One read: the bars of one chart.
#[derive(Debug)]
struct Inflight {
    generation: u64,
    /// The round it was sent in: only the current round's reads end it.
    round: u64,
    /// The chart read.
    chart: usize,
    deadline_ns: u64,
    cancel: CancelFlag,
}

#[derive(Debug)]
struct ChartState {
    spec: HistoryChartSpec,
    /// The history's latest answer for the chart's window (D-99).
    bars: Option<OverviewBars>,
    error: Option<String>,
}

impl ChartState {
    const fn new(spec: HistoryChartSpec) -> Self {
        Self {
            spec,
            bars: None,
            error: None,
        }
    }
}

/// The charts' reads with their queue and schedule.
#[derive(Debug, Default)]
struct Round {
    generation: u64,
    /// Counts the rounds begun.
    serial: u64,
    queue: VecDeque<usize>,
    /// Reads of the current round not answered yet.
    pending: usize,
    /// The wall-clock time every read of the round asks at.
    at_utc_ns: i64,
    refresh_due_ns: u64,
}

impl Round {
    /// Drops the queue for a new generation.
    fn restart(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.queue.clear();
        self.pending = 0;
    }

    /// Queues `count` reads at `at_utc_ns`, the next round `refresh_ms`
    /// after `now_ns`.
    fn begin(&mut self, count: usize, (now_ns, at_utc_ns): (u64, i64), refresh_ms: u64) {
        self.serial = self.serial.wrapping_add(1);
        self.at_utc_ns = at_utc_ns;
        for index in 0..count {
            if !self.queue.contains(&index) {
                self.queue.push_back(index);
            }
        }
        self.pending = self.queue.len();
        self.refresh_due_ns = now_ns.saturating_add(ms_to_ns(refresh_ms));
    }

    /// One read of round `serial` is over; whether it was the current
    /// round's last.
    const fn finish(&mut self, serial: u64) -> bool {
        serial == self.serial && self.finish_one()
    }

    /// One read of the current round is over; whether it was the last.
    const fn finish_one(&mut self) -> bool {
        let was_pending = self.pending > 0;
        self.pending = self.pending.saturating_sub(1);
        was_pending && self.pending == 0
    }
}

/// How a new pick changes a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickChange {
    Unchanged,
    /// Same series with a new scale or name: redraw only.
    Redraw,
    /// Other series: read again.
    Restart,
}

fn pick_change(current: &[HistoryChartSpec], picked: &[HistoryChartSpec]) -> PickChange {
    if picked == current {
        return PickChange::Unchanged;
    }
    let same_series = picked.len() == current.len()
        && picked
            .iter()
            .zip(current)
            .all(|(new, old)| new.key == old.key && new.kind == old.kind);
    if same_series {
        PickChange::Redraw
    } else {
        PickChange::Restart
    }
}

/// The charts of the view that shows.
#[derive(Debug)]
struct Shown {
    active: bool,
    /// The view the charts were picked for.
    picked_for: ViewKind,
    grid: BarGrid,
    /// Snapshot revision the series were last picked from.
    charts_revision: Option<u64>,
    charts: Vec<ChartState>,
    round: Round,
    /// Whether the history keeps the sizes on disk and why not, as it last
    /// said.
    disk: Option<(bool, Option<String>)>,
}

impl Shown {
    fn nothing() -> Self {
        Self {
            active: false,
            picked_for: ViewKind::History,
            grid: BarGrid::new(DEFAULT_BAR, MIN_DISPLAY_POINTS),
            charts_revision: None,
            charts: Vec::new(),
            round: Round::default(),
            disk: None,
        }
    }

    /// Drops the charts' answers and queue for a new generation.
    fn restart(&mut self) {
        self.round.restart();
        for chart in &mut self.charts {
            chart.bars = None;
            chart.error = None;
        }
    }

    fn begin_round(&mut self, at: (u64, i64)) {
        let refresh = self.grid.refresh_ms();
        self.round.begin(self.charts.len(), at, refresh);
    }

    fn set_error(&mut self, chart: usize, error: String) {
        if let Some(chart) = self.charts.get_mut(chart) {
            chart.error = Some(error);
        }
    }

    /// Takes over the charts a pick chose.
    fn take_picks(&mut self, change: PickChange, specs: Vec<HistoryChartSpec>, at: (u64, i64)) {
        match change {
            PickChange::Unchanged => {}
            PickChange::Redraw => {
                for (chart, spec) in self.charts.iter_mut().zip(specs) {
                    chart.spec = spec;
                }
            }
            PickChange::Restart => {
                self.restart();
                self.charts = specs.into_iter().map(ChartState::new).collect();
                self.begin_round(at);
            }
        }
    }
}

/// Static settings of the history service.
#[derive(Debug, Clone)]
pub(crate) struct HistorySettings {
    pub(crate) max_inflight: usize,
    pub(crate) deadline_ms: u32,
    pub(crate) max_points: u32,
    /// Local time's offset from UTC, seconds east: the bars' clock.
    pub(crate) utc_offset_s: i32,
    /// The history keeps the sizes on disk (the archive is on), until its
    /// answers say otherwise.
    pub(crate) kept_on_disk: bool,
}

/// Every call that may change the history's view says whether it did.
pub(crate) struct HistoryService {
    port: Box<dyn Dispatch<HistoryJob>>,
    clock: Arc<dyn TimeProvider>,
    settings: HistorySettings,
    raw_interval_ms: u32,
    shown: Shown,
    view: Arc<HistoryView>,
    inflight: BTreeMap<Uuid, Inflight>,
}

impl HistoryService {
    pub(crate) fn new(
        port: Box<dyn Dispatch<HistoryJob>>,
        clock: Arc<dyn TimeProvider>,
        settings: &HistorySettings,
        raw_interval_ms: u32,
    ) -> Self {
        let mut service = Self {
            port,
            clock,
            settings: HistorySettings {
                max_inflight: settings.max_inflight.max(1),
                ..settings.clone()
            },
            raw_interval_ms,
            shown: Shown::nothing(),
            view: Arc::new(empty_view()),
            inflight: BTreeMap::new(),
        };
        service.rebuild();
        service
    }

    /// Raw sampling cadence (decides whether a bar merges samples).
    pub(crate) const fn set_raw_interval(&mut self, raw_interval_ms: u32) {
        self.raw_interval_ms = raw_interval_ms;
    }

    fn shift_ns(&self) -> i64 {
        i64::from(self.settings.utc_offset_s).saturating_mul(1_000_000_000)
    }

    fn now_utc_ns(&self) -> i64 {
        i64::try_from(self.clock.now_utc_ns()).unwrap_or(i64::MAX)
    }

    /// Cancels everything (shutdown).
    pub(crate) fn cancel_all(&mut self) {
        self.cancel_queries();
        self.inflight.clear();
        self.shown.round.queue.clear();
        self.shown.active = false;
    }

    pub(crate) fn view(&self) -> Arc<HistoryView> {
        Arc::clone(&self.view)
    }

    #[cfg(test)]
    pub(crate) fn inflight_count(&self) -> usize {
        self.inflight.len()
    }

    /// Follows what the screen shows. Opening a view that reads picks its
    /// series afresh; a bar size change redraws the charts.
    pub(crate) fn show(&mut self, state: &SessionState, columns: u16, now_ns: u64) -> bool {
        let wanted = self.wanted(state, columns);
        let opening = !self.shown.active || self.shown.picked_for != state.view;
        let changed = wanted.map_or(self.shown.active, |grid| opening || self.shown.grid != grid);
        if !changed {
            return false;
        }
        self.cancel_queries();
        let at = (now_ns, self.now_utc_ns());
        let shown = &mut self.shown;
        shown.restart();
        shown.active = wanted.is_some();
        if let Some(grid) = wanted {
            shown.grid = grid;
            shown.picked_for = state.view;
            if opening {
                // Pick the series afresh: the busiest disk and interface are
                // those of the moment the view opens.
                shown.charts.clear();
                shown.charts_revision = None;
            }
            shown.begin_round(at);
        }
        self.rebuild();
        true
    }

    /// Whether the view that shows still needs its series picked from
    /// snapshot `revision`.
    pub(crate) fn wants_charts(&self, revision: u64) -> bool {
        self.shown.active && self.shown.charts_revision != Some(revision)
    }

    /// Takes over the series `pick` chooses from snapshot `revision` (it
    /// also receives the current charts, so it can keep a device already
    /// shown). Other series restart the reads; a new scale or name only
    /// redraws.
    pub(crate) fn update_charts(
        &mut self,
        revision: u64,
        pick: impl FnOnce(&ChartRequest<'_>) -> HistoryPicks,
        now_ns: u64,
    ) -> bool {
        if !self.wants_charts(revision) {
            return false;
        }
        self.shown.charts_revision = Some(revision);
        let current: Vec<HistoryChartSpec> = self
            .shown
            .charts
            .iter()
            .map(|chart| chart.spec.clone())
            .collect();
        let mut picked = pick(&ChartRequest {
            view: self.shown.picked_for,
            shown: &current,
        });
        picked.charts.truncate(MAX_CHARTS);
        let change = pick_change(&current, &picked.charts);
        if change == PickChange::Unchanged {
            return false;
        }
        if change == PickChange::Restart {
            self.cancel_queries();
        }
        let at = (now_ns, self.now_utc_ns());
        self.shown.take_picks(change, picked.charts, at);
        self.rebuild();
        true
    }

    /// Sends the reads that are due and gives up on the overdue ones.
    pub(crate) fn tick(&mut self, now_ns: u64, limited: bool) -> bool {
        self.schedule_refresh(now_ns, limited);
        let expired = self.expire(now_ns);
        let failed = self.dispatch(now_ns);
        let changed = expired || failed;
        if changed {
            self.rebuild();
        }
        changed
    }

    /// Applies an answer. A stale one changes nothing, and neither does one
    /// whose round is not over yet: the view is built once a round is
    /// answered.
    pub(crate) fn on_result(
        &mut self,
        request_id: Uuid,
        result: Result<OverviewAnswer, ErrorDetail>,
    ) -> bool {
        let Some(inflight) = self.inflight.remove(&request_id) else {
            return false;
        };
        let shown = &mut self.shown;
        if inflight.generation != shown.round.generation {
            return false;
        }
        match result {
            Ok(OverviewAnswer::Bars(bars)) => {
                shown.disk = Some((bars.kept_on_disk, bars.store_issue.clone()));
                if let Some(chart) = shown.charts.get_mut(inflight.chart) {
                    chart.error = None;
                    chart.bars = Some(bars);
                }
            }
            Ok(_) => shown.set_error(inflight.chart, "history answered another read".to_owned()),
            Err(error) => shown.set_error(inflight.chart, error.message),
        }
        let over = shown.round.finish(inflight.round);
        if over {
            self.rebuild();
        }
        over
    }

    pub(crate) fn next_deadline(&self) -> Option<u64> {
        let refresh = self.shown.active.then_some(self.shown.round.refresh_due_ns);
        let deadlines = self
            .inflight
            .values()
            .map(|inflight| inflight.deadline_ns.saturating_add(RESULT_GRACE_NS));
        refresh.into_iter().chain(deadlines).min()
    }

    /// The bars a view wants: the history view a bar of its size for each
    /// column of a plot; the GPU view a day for each of the days of power
    /// it reads (D-118). Other views read no history.
    fn wanted(&self, state: &SessionState, columns: u16) -> Option<BarGrid> {
        match state.view {
            ViewKind::History => {
                let upper = self.settings.max_points.clamp(1, MAX_HISTORY_POINTS);
                let columns = u32::from(history_plot_columns(columns)).clamp(1, upper);
                Some(BarGrid::new(state.overview_bar, columns))
            }
            ViewKind::GpuDetail => Some(BarGrid::new(BarSize::OneDay, POWER_PEAK_DAYS)),
            ViewKind::Overview | ViewKind::Settings => None,
        }
    }

    fn cancel_queries(&self) {
        // Entries stay until their answer or deadline so the running-job
        // bound holds; their answers are dropped by the generation check.
        for inflight in self.inflight.values() {
            inflight.cancel.cancel();
        }
    }

    fn schedule_refresh(&mut self, now_ns: u64, limited: bool) {
        let at = (now_ns, self.now_utc_ns());
        let shown = &mut self.shown;
        if !shown.active || now_ns < shown.round.refresh_due_ns {
            return;
        }
        shown.begin_round(at);
        if limited {
            let slower = ms_to_ns(shown.grid.refresh_ms() * (LIMITED_REFRESH_FACTOR - 1));
            shown.round.refresh_due_ns = shown.round.refresh_due_ns.saturating_add(slower);
        }
    }

    /// A read past its deadline counts as answered with an error; whether
    /// that ended a round.
    fn expire(&mut self, now_ns: u64) -> bool {
        let overdue: Vec<Uuid> = self
            .inflight
            .iter()
            .filter(|(_, inflight)| now_ns >= inflight.deadline_ns.saturating_add(RESULT_GRACE_NS))
            .map(|(id, _)| *id)
            .collect();
        let mut round_over = false;
        for request_id in overdue {
            let Some(inflight) = self.inflight.remove(&request_id) else {
                continue;
            };
            inflight.cancel.cancel();
            if self.shown.round.generation == inflight.generation {
                self.shown
                    .set_error(inflight.chart, "history read timed out".to_owned());
                round_over |= self.shown.round.finish(inflight.round);
            }
        }
        round_over
    }

    /// Sends the next charts' reads, as many as may run at once; whether a
    /// refused one ended a round.
    fn dispatch(&mut self, now_ns: u64) -> bool {
        let mut round_over = false;
        while self.inflight.len() < self.settings.max_inflight {
            let Some(chart) = self.shown.round.queue.pop_front() else {
                break;
            };
            match self.read(chart, now_ns) {
                Ok(()) => {}
                Err(DispatchError::Busy) => {
                    self.shown.round.queue.push_front(chart);
                    break;
                }
                Err(error) => {
                    self.shown
                        .set_error(chart, format!("history unavailable: {error}"));
                    round_over |= self.shown.round.finish_one();
                }
            }
        }
        round_over
    }

    /// Sends the read of `chart`.
    fn read(&mut self, chart: usize, now_ns: u64) -> Result<(), DispatchError> {
        let request_id = Uuid::new_v4();
        let cancel = CancelFlag::new();
        let deadline_ns = now_ns.saturating_add(ms_to_ns(u64::from(self.settings.deadline_ms)));
        self.port.try_dispatch(HistoryJob {
            request_id,
            request: request_of(&self.shown, chart, self.shift_ns()),
            deadline_boot_ns: deadline_ns,
            cancel: cancel.clone(),
        })?;
        self.inflight.insert(
            request_id,
            Inflight {
                generation: self.shown.round.generation,
                round: self.shown.round.serial,
                chart,
                deadline_ns,
                cancel,
            },
        );
        Ok(())
    }

    fn rebuild(&mut self) {
        self.view = Arc::new(self.build_view());
    }

    fn build_view(&self) -> HistoryView {
        let shown = &self.shown;
        let grid = shown.grid;
        let at = if shown.round.at_utc_ns == 0 {
            self.now_utc_ns()
        } else {
            shown.round.at_utc_ns
        };
        let window = grid.window_at(at, self.shift_ns());
        let merges = grid.tier().step_ns() > ms_to_ns(u64::from(self.raw_interval_ms.max(1)));
        HistoryView {
            window_label: grid.bar.token().to_owned(),
            requested_span_ns: grid.span_ns(),
            start_utc_ns: utc_u64(window.0),
            end_utc_ns: utc_u64(window.1),
            utc_offset_s: self.settings.utc_offset_s,
            charts: shown
                .charts
                .iter()
                .map(|chart| chart_view(chart, (grid, window), (shown.active, merges)))
                .collect(),
            disk: match &shown.disk {
                None if self.settings.kept_on_disk => DiskHistory::On,
                None | Some((false, _)) => DiskHistory::Off,
                Some((true, None)) => DiskHistory::On,
                Some((true, Some(issue))) => DiskHistory::Failed(issue.clone()),
            },
            error: None,
        }
    }
}

/// The read of chart `index`: its whole window (the history's sizes are
/// its cache, D-99) at its round's time.
fn request_of(shown: &Shown, index: usize, shift: i64) -> OverviewRequest {
    let chart = &shown.charts[index];
    let at = shown.round.at_utc_ns;
    let window = shown.grid.window_at(at, shift);
    OverviewRequest::Bars {
        series: SeriesInEveryBoot::from(&chart.spec.key),
        tier: shown.grid.tier(),
        from_utc_ns: window.0,
        end_utc_ns: window.1,
        at_utc_ns: at,
        parts_of: chart.spec.parts_of.clone(),
    }
}

fn utc_u64(utc_ns: i64) -> u64 {
    u64::try_from(utc_ns).unwrap_or(0)
}

/// Unit of a series' metric (counts when unknown).
fn unit_of(metric_id: &str) -> CanonicalUnit {
    descriptor(metric_id).map_or(CanonicalUnit::Count, |known| known.unit)
}

/// A chart: a point per bar of the window holding a value, and the
/// window's mean, peak, time held and process parts as the history merged
/// them (D-99).
fn chart_view(
    chart: &ChartState,
    (grid, (start, end)): (BarGrid, (i64, i64)),
    (active, merges): (bool, bool),
) -> HistoryChartView {
    let spec = &chart.spec;
    let step = grid.tier().step_i64();
    let answer = chart.bars.as_ref();
    let points: Vec<HistoryPointView> = answer
        .into_iter()
        .flat_map(|answer| &answer.bars)
        .filter(|bar| bar.start_utc_ns >= start && bar.start_utc_ns < end)
        .map(|bar| HistoryPointView {
            start_utc_ns: utc_u64(bar.start_utc_ns),
            end_utc_ns: utc_u64(bar.start_utc_ns.saturating_add(step)),
            mean: bar.mean(),
            min: bar.low(),
            max: bar.peak(),
        })
        .collect();
    let whole = answer.map(|answer| &answer.whole);
    HistoryChartView {
        kind: spec.kind,
        subject: spec.subject.clone(),
        series: spec.key.clone(),
        unit: unit_of(spec.key.metric_id.as_str()),
        scale_max: spec.scale_max,
        points,
        mean: whole.and_then(OverviewBucket::mean),
        peak: whole.and_then(OverviewBucket::peak),
        covered_ns: whole.map(|whole| whole.covered_ns),
        display_downsampled: merges,
        pending: active && answer.is_none() && chart.error.is_none(),
        error: chart.error.clone(),
        parts: answer.map_or_default(|answer| {
            answer
                .parts
                .iter()
                .map(|part| HistoryPart {
                    slot: part.slot,
                    means: part.means.clone(),
                })
                .collect()
        }),
    }
}

fn empty_view() -> HistoryView {
    let grid = BarGrid::new(DEFAULT_BAR, MIN_DISPLAY_POINTS);
    HistoryView {
        window_label: grid.bar.token().to_owned(),
        requested_span_ns: grid.span_ns(),
        start_utc_ns: 0,
        end_utc_ns: 0,
        utc_offset_s: 0,
        charts: Vec::new(),
        disk: DiskHistory::Off,
        error: None,
    }
}

#[cfg(test)]
mod tests;
