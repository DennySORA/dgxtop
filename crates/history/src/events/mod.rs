//! The recorder of what goes wrong (D-177).
//!
//! It writes down what the machine does before anybody knows that it will
//! stop, and reads what the system says about its own trouble. After a stop
//! it puts both together.

mod classify;
mod journal;
mod kernel_report;
mod limits;
mod power;
mod stops;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::event::clues::{Scene, is_off, of_an_error};
use dgxtop_core::event::evidence::Evidence;
use dgxtop_core::event::figures::{Moment, Record};
use dgxtop_core::event::log::EventLog;
use dgxtop_core::event::system::{EventStore, Progress, SystemLog};
use dgxtop_core::event::timeline::{DAY_MS, INCIDENT_MS, Window};
use dgxtop_core::event::trace::NVIDIA;
use dgxtop_core::event::{Event, EventKind, EventsView, Logged};
use dgxtop_core::gpu_state::{HARDWARE_THERMAL_SLOWDOWN, POWER_BRAKE, THERMAL_SLOWDOWN};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;

use self::journal::Open;

/// The short diagnostic summary and its in-memory working set. The full
/// timeline around every incident stays on disk, shared by overlapping events.
const BEFORE_MS: i64 = 5 * 60_000;
const CACHE_MS: i64 = 15 * 60_000;
/// What was this long ago did not stop the machine.
const STOOD_MS: i64 = 60_000;
/// From one look into the journal to the next.
const JOURNAL_MS: i64 = 9_000;
const DRIVES_MS: i64 = 3_600_000;
const PROGRESS_MS: i64 = 60_000;
/// How the journal is understood. Counting it up has every journal read
/// again from its beginning, so that what happened before is told as well.
const RULES: u32 = 1;
/// What goes on is looked at anew each time only at first.
const LOOKED_AT_EACH_TIME: u32 = 16;

/// See the module documentation. It works on a thread of its own, one
/// moment after the other.
pub struct Recorder {
    /// Of this boot, as the journal writes it.
    boot: String,
    system: Box<dyn SystemLog>,
    /// `None` where nothing is kept on the disk.
    store: Option<Box<dyn EventStore>>,
    log: EventLog,
    progress: Progress,
    /// The events of before while the journal is read again.
    earlier: Vec<Logged>,
    /// What is still to be examined, and the boot it was in.
    unexamined: BTreeMap<i64, String>,
    moments: VecDeque<Moment>,
    power: power::Recovered,
    /// Tail of `moments` awaiting a successful write.
    unsaved: usize,
    /// Only a committed journal read may expire unprotected samples.
    expire_before_ms: i64,
    /// What the GPUs are called, by their place on the bus.
    gpus: BTreeMap<String, String>,
    /// The kernel's last lines, of which some belong to an event.
    lately: VecDeque<(i64, String)>,
    /// The report that the kernel is still writing.
    open: Option<Open>,
    /// Nearby GPU handoffs and commands from the local journal.
    limit_hints: Vec<limits::Hint>,
    trouble: Option<String>,
    write_error: Option<String>,
    is_ready: bool,
    looked_ms: i64,
    asked_drives_ms: i64,
    pruned_ms: i64,
    saved_ms: Option<i64>,
    has_news: bool,
}

impl std::fmt::Debug for Recorder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.debug_struct("Recorder").finish_non_exhaustive()
    }
}

/// `4b1c…` without the dashes the kernel writes.
fn plain(boot: &str) -> String {
    boot.replace('-', "")
}

impl Recorder {
    /// Reads what is kept in `store`.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when the file cannot be read.
    pub fn open(
        boot: &str,
        system: Box<dyn SystemLog>,
        mut store: Option<Box<dyn EventStore>>,
    ) -> Result<Self, InfraError> {
        let stored = store.as_mut().map(|store| store.load()).transpose()?;
        let stored = stored.unwrap_or_default();
        Ok(Self {
            boot: plain(boot),
            system,
            store,
            log: EventLog::new(stored.events),
            progress: stored.progress,
            earlier: Vec::new(),
            unexamined: BTreeMap::new(),
            moments: stored.moments.into(),
            power: power::Recovered::default(),
            unsaved: 0,
            expire_before_ms: i64::MIN,
            gpus: BTreeMap::new(),
            lately: VecDeque::new(),
            open: None,
            limit_hints: Vec::new(),
            trouble: None,
            write_error: None,
            is_ready: false,
            looked_ms: 0,
            asked_drives_ms: 0,
            pruned_ms: 0,
            saved_ms: None,
            has_news: true,
        })
    }

    /// Takes a moment in, and what the system wrote since the last one.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when something could not be written down; it
    /// is known all the same.
    pub fn take(&mut self, mut moment: Moment) -> Result<(), InfraError> {
        moment.boot = plain(&moment.boot);
        // Told only now and then.
        if !moment.gpus.is_empty() {
            self.name_gpus(std::mem::take(&mut moment.gpus));
        }
        let now_ms = moment.at_ms;
        self.push(moment);
        // Write before asking the system anything. After a long outage the
        // first reading must not erase the very boot we are about to inspect.
        self.unsaved += 1;
        let kept = self.keep();
        if !self.is_ready || now_ms - self.looked_ms >= JOURNAL_MS || now_ms < self.looked_ms {
            self.look(now_ms);
        }
        self.look_at_the_moment();
        self.examine();
        self.moments
            .retain(|moment| moment.at_ms >= now_ms - CACHE_MS);
        self.unsaved = self.unsaved.min(self.moments.len());
        if now_ms - self.pruned_ms >= DAY_MS {
            self.pruned_ms = now_ms;
            self.log.prune(now_ms);
        }
        let saved = self.save(now_ms);
        let result = kept.and(saved);
        let write_error = result.as_ref().err().map(ToString::to_string);
        if write_error != self.write_error {
            self.write_error = write_error;
            self.has_news = true;
        }
        result
    }

    /// A temporary failure is retried within the bounded cache, in order.
    fn keep(&mut self) -> Result<(), InfraError> {
        let Some(store) = &mut self.store else {
            self.unsaved = 0;
            return Ok(());
        };
        let first = self.moments.len() - self.unsaved;
        for moment in self.moments.range(first..) {
            store.keep(moment, self.expire_before_ms)?;
            self.unsaved -= 1;
        }
        Ok(())
    }

    /// The journal calls a GPU by its place on the bus, and is read before
    /// the GPUs are found.
    fn name_gpus(&mut self, gpus: BTreeMap<String, String>) {
        if self.gpus == gpus {
            return;
        }
        let events = self.log.events().iter();
        let unnamed = events.filter_map(|logged| {
            let label = gpus.get(&logged.event.subject)?;
            Some((logged.number, label.clone()))
        });
        let unnamed: Vec<_> = unnamed.collect();
        for (number, label) in unnamed {
            self.log.change(number, |event| event.subject = label);
        }
        self.gpus = gpus;
    }

    /// Notes that dgxtop was closed, as it is before a shutdown too.
    ///
    /// # Errors
    ///
    /// Returns an `InfraError` when that could not be written down.
    pub fn close(mut self) -> Result<(), InfraError> {
        // Closed before the first beat: nothing from a previous boot was
        // observed shutting down.
        if !self.is_ready {
            return Ok(());
        }
        self.progress.closed_ms = self.moments.back().map_or(0, |moment| moment.at_ms);
        self.saved_ms = None;
        let kept = self.keep();
        let saved = self.save(self.progress.closed_ms);
        kept.and(saved)
    }

    /// What there is to show, when it is not what was shown before.
    pub fn news(&mut self) -> Option<Arc<EventsView>> {
        std::mem::take(&mut self.has_news).then(|| {
            Arc::new(EventsView::new(
                self.log.events().iter().rev().cloned().collect(),
                self.write_error.clone().or_else(|| self.trouble.clone()),
                self.is_ready,
            ))
        })
    }

    fn save(&mut self, now_ms: i64) -> Result<(), InfraError> {
        let changes = self.log.take_changes();
        self.has_news |= changes.is_some();
        let Some(store) = &mut self.store else {
            return Ok(());
        };
        // Save incident ranges immediately and the load the machine has
        // withstood at least once a minute.
        if changes.is_none()
            && self
                .saved_ms
                .is_some_and(|at| (0..PROGRESS_MS).contains(&(now_ms - at)))
        {
            return Ok(());
        }
        let changes = changes.unwrap_or_default();
        if !changes.gone.is_empty() {
            self.progress
                .provisional_stops
                .retain(|_, number| !changes.gone.contains(number));
        }
        if let Err(error) = store.save(&changes, &self.progress) {
            self.log.retry(changes);
            self.saved_ms = None;
            return Err(error);
        }
        self.saved_ms = Some(now_ms);
        self.power.committed();
        // Give a previously available journal one day to recover. After
        // that use the black box alone so a broken journal cannot fill the
        // drive. Anchor expiry to the read, even across a long suspend.
        if self
            .progress
            .outage_ms
            .is_none_or(|since| self.looked_ms - since >= DAY_MS)
        {
            self.expire_before_ms = self.looked_ms.saturating_sub(DAY_MS);
        }
        Ok(())
    }

    /// Keeps the moment in memory, and counts one that is long enough ago as
    /// a load the machine has stood.
    fn push(&mut self, moment: Moment) {
        let now_ms = moment.at_ms;
        let boot = moment.boot.clone();
        self.moments.push_back(moment);
        let stood = now_ms - STOOD_MS;
        let mut before: Option<i64> = None;
        for moment in &self.moments {
            let is_new = moment.at_ms <= stood && moment.at_ms > self.progress.stood_ms;
            if let Some(before) = before
                && is_new
                && moment.boot == boot
            {
                let seconds = (moment.at_ms - before).clamp(0, STOOD_MS);
                let seconds = seconds.unsigned_abs().to_f64_lossy() / 1e3;
                self.progress.survived.take(moment, seconds);
                self.progress.stood_ms = moment.at_ms;
            }
            before = (moment.boot == boot).then_some(moment.at_ms);
        }
    }

    // ----- what the machine shows -------------------------------------------

    /// What the figures themselves tell of.
    fn look_at_the_moment(&mut self) {
        let Some(moment) = self.moments.back() else {
            return;
        };
        let (at_ms, silent_since_ms) = (moment.at_ms, moment.silent_since_ms);
        let mut found = Vec::new();
        for (rail, volts) in moment.of(Metric::BoardVoltage) {
            if is_off(rail, volts) {
                let summary = format!("{rail} is at {volts:.2} V");
                found.push((EventKind::VoltageOff, Event::new(at_ms, rail, summary)));
            }
        }
        for (gpu, bits) in moment.of(Metric::GpuThrottleReasons) {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "a set of bits below 2^53"
            )]
            let bits = bits as u64;
            let by = if bits & POWER_BRAKE != 0 {
                "slowed by the power supply"
            } else if bits & (HARDWARE_THERMAL_SLOWDOWN | THERMAL_SLOWDOWN) != 0 {
                "slowed by its heat"
            } else {
                continue;
            };
            found.push((EventKind::GpuHeldBack, Event::new(at_ms, gpu, by)));
        }
        for (kind, event) in found {
            let number = self.log.add(kind, event);
            let boot = self.boot.clone();
            self.put_record(number, at_ms, &boot);
        }
        if let Some(since_ms) = silent_since_ms {
            self.add_silence(since_ms, at_ms);
        }
    }

    /// NVIDIA's driver keeps a question of dgxtop's since `since_ms`. That is
    /// the first sign of its standstill: the kernel waits longer to say so.
    fn add_silence(&mut self, since_ms: i64, now_ms: i64) {
        let boot = self.boot.clone();
        if self.progress.boot.id != boot {
            return;
        }
        let number = self.incident(&boot, now_ms).unwrap_or_else(|| {
            let mut event = Event::new(since_ms, NVIDIA, "");
            NVIDIA.clone_into(&mut event.trace.get_or_insert_default().module);
            event.versions = self.progress.boot.versions.clone();
            self.add_incident(EventKind::Lockup, event, &boot)
        });
        self.go_on(number, now_ms, &boot);
        self.log.change(number, |event| {
            let trace = event.trace.get_or_insert_default();
            if trace.cpu.is_none() {
                let seconds = (now_ms - event.at_ms).max(0).unsigned_abs() / 1_000;
                trace.seconds = trace.seconds.max(seconds);
            }
            event.summary = trace.words();
        });
    }

    /// Gives an event the minutes before it. One that goes on keeps those of
    /// its beginning.
    fn put_record(&mut self, number: i64, at_ms: i64, boot: &str) {
        let known = self.log.find(number);
        if known.is_none_or(|logged| logged.event.record.is_some()) {
            return;
        }
        if let Some(record) = Record::of(&self.minutes_before(at_ms, boot)) {
            self.log.change(number, |event| event.record = Some(record));
        }
    }

    /// The black box of the minutes up to `at_ms` in `boot`.
    fn minutes_before(&mut self, at_ms: i64, boot: &str) -> Vec<Moment> {
        let from_ms = at_ms - BEFORE_MS;
        let window = Window {
            from_ms,
            to_ms: at_ms,
        };
        let is_held = self.moments.front().is_some_and(|it| it.at_ms <= from_ms);
        let store = self.store.as_mut().filter(|_| !is_held);
        let mut found = store
            .and_then(|store| store.moments(window, true).ok())
            .unwrap_or_default();
        if found.is_empty() {
            let held = self.moments.iter();
            let held = held.filter(|it| (from_ms..=at_ms).contains(&it.at_ms));
            found = held.cloned().collect();
        }
        found.retain(|moment| moment.boot == boot);
        found
    }

    /// Looks into what was just told: where it was, what came before it and
    /// what was different just then (D-181).
    fn examine(&mut self) {
        for (number, boot) in std::mem::take(&mut self.unexamined) {
            let Some(at_ms) = self.log.find(number).map(|it| it.event.at_ms) else {
                continue;
            };
            let minutes = self.minutes_before(at_ms, &boot);
            let window = Window {
                from_ms: at_ms - INCIDENT_MS,
                to_ms: at_ms,
            };
            let hours = match &mut self.store {
                Some(store) if !minutes.is_empty() => store.moments(window, false),
                _ => Ok(self.moments.iter().cloned().collect()),
            };
            let hours = hours.unwrap_or_default();
            let Some(logged) = self.log.find(number) else {
                continue;
            };
            let clues = of_an_error(&Scene {
                kind: logged.kind,
                event: &logged.event,
                events: self.log.events(),
                evidence: Evidence {
                    at_ms,
                    minutes: &minutes,
                    hours: &hours,
                },
            });
            if clues != logged.event.clues {
                self.log.change(number, |event| event.clues = clues);
            }
        }
    }
}
