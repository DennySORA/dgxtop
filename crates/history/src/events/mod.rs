//! The recorder of what goes wrong (D-177).
//!
//! It writes down what the machine does before anybody knows that it will
//! stop, and reads what the system says about its own trouble. After a stop
//! it puts both together.

mod classify;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use dgxtop_core::errors::InfraError;
use dgxtop_core::event::clues::{Traces, is_off, of_a_sudden_stop};
use dgxtop_core::event::figures::{Moment, Record};
use dgxtop_core::event::log::EventLog;
use dgxtop_core::event::system::{
    BootSeen, DriveCounters, EventStore, LineOf, Progress, SystemLine, SystemLines, SystemLog,
};
use dgxtop_core::event::timeline::DAY_MS;
use dgxtop_core::event::{Event, EventKind, EventsView};
use dgxtop_core::gpu_state::{HARDWARE_THERMAL_SLOWDOWN, POWER_BRAKE, THERMAL_SLOWDOWN};
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;

use self::classify::{Told, classify};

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
/// Trouble this long before the end of a boot belongs to it.
const LAST_TROUBLE_MS: i64 = 5 * 60_000;
/// The kernel writes a report in one go: its lines are this close together.
const REPORT_MS: i64 = 2_000;
const REPORT_LINES: usize = 40;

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
    moments: VecDeque<Moment>,
    /// Tail of `moments` awaiting a successful write.
    unsaved: usize,
    /// Only a committed journal read may expire unprotected samples.
    expire_before_ms: i64,
    /// What the GPUs are called, by their place on the bus.
    gpus: BTreeMap<String, String>,
    /// The kernel's last lines, of which some belong to an event.
    lately: VecDeque<(i64, String)>,
    /// The event whose report the kernel is still writing.
    open: Option<(i64, i64)>,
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
            moments: stored.moments.into(),
            unsaved: 0,
            expire_before_ms: i64::MIN,
            gpus: BTreeMap::new(),
            lately: VecDeque::new(),
            open: None,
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
            Arc::new(EventsView {
                events: self.log.events().iter().rev().cloned().collect(),
                trouble: self.write_error.clone().or_else(|| self.trouble.clone()),
                is_ready: self.is_ready,
            })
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
        let at_ms = moment.at_ms;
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
            self.add_live(kind, event);
        }
    }

    /// Adds an event of now with the minutes before it. One that goes on
    /// keeps those of its beginning.
    fn add_live(&mut self, kind: EventKind, event: Event) {
        let at_ms = event.at_ms;
        let number = self.log.add(kind, event);
        if self
            .log
            .events()
            .iter()
            .rev()
            .any(|it| it.number == number && it.event.record.is_some())
        {
            return;
        }
        let record = self.record_before(at_ms, None);
        self.log.change(number, |event| event.record = record);
    }

    /// The black box up to `at_ms`, of `boot` alone where one is named.
    fn record_before(&self, at_ms: i64, boot: Option<&str>) -> Option<Record> {
        let moments = self.moments.iter().filter(|moment| {
            (at_ms - BEFORE_MS..=at_ms).contains(&moment.at_ms)
                && boot.is_none_or(|boot| moment.boot == boot)
        });
        Record::of(&moments.cloned().collect::<Vec<_>>())
    }

    // ----- what the system writes -------------------------------------------

    fn look(&mut self, now_ms: i64) {
        self.looked_ms = now_ms;
        let is_first = !self.is_ready;
        // The drives are asked first: what they count tells of the stop that
        // the journal shows.
        let losses = (now_ms - self.asked_drives_ms >= DRIVES_MS || is_first)
            .then(|| self.ask_drives(now_ms))
            .flatten();
        let read = self.system.after(self.progress.cursor.as_deref());
        let trouble = match read {
            Ok(SystemLines { lines, cursor }) => {
                let is_mute = lines.is_empty()
                    && (self.progress.cursor.is_none() || self.progress.boot.id != self.boot);
                if cursor.is_some() {
                    self.progress.cursor = cursor;
                }
                for line in &lines {
                    self.take_line(line, losses);
                }
                is_mute.then(|| {
                    "the system's journal cannot be read: run dgxtop as root or join the group systemd-journal"
                        .to_owned()
                })
            }
            Err(why) => Some(why.to_string()),
        };
        if trouble.is_some() && self.progress.cursor.is_some() {
            self.progress.outage_ms.get_or_insert(now_ms);
        } else {
            self.progress.outage_ms = None;
        }
        // A readable journal can still omit the previous boot entirely,
        // e.g. when its directory was in RAM.
        if is_first || trouble.is_some() {
            self.find_a_stop_without_the_journal(losses);
        }
        if is_first || trouble != self.trouble {
            (self.trouble, self.is_ready) = (trouble, true);
            self.has_news = true;
            // Commit the cursor and incident ranges together on this beat.
            self.saved_ms = None;
        }
    }

    /// Reads the counters of the drives, and returns how many power losses
    /// are new since they were last read.
    fn ask_drives(&mut self, now_ms: i64) -> Option<u64> {
        self.asked_drives_ms = now_ms;
        let drives = self.system.drives();
        let mut losses = None;
        for drive in &drives {
            let known = self.progress.drives.iter();
            let mut known = known.filter(|known| known.serial == drive.serial);
            let Some(known) = known.next() else { continue };
            let new = drive.unsafe_stops.saturating_sub(known.unsafe_stops);
            losses = Some(losses.unwrap_or(0).max(new));
            self.tell_worn_media(now_ms, drive, known.media_errors);
        }
        if !drives.is_empty() {
            self.progress.drives = drives;
        }
        losses
    }

    fn tell_worn_media(&mut self, now_ms: i64, drive: &DriveCounters, before: u64) {
        if drive.media_errors > before {
            let summary = format!(
                "it could not read back what was written: {} times, {before} before",
                drive.media_errors
            );
            let event = Event::new(now_ms, drive.name.as_str(), summary);
            self.log.add(EventKind::DriveError, event);
        }
    }

    fn take_line(&mut self, line: &SystemLine, losses: Option<u64>) {
        if line.boot != self.progress.boot.id {
            // What the drives count new belongs to the last stop alone.
            let losses = losses.filter(|_| line.boot == self.boot);
            self.end_boot(line, losses);
        }
        self.progress.boot.last_ms = line.at_ms;
        match line.of {
            LineOf::JournalStarted => self.progress.boot.is_closed = false,
            LineOf::JournalStopped => self.progress.boot.is_closed = true,
            _ => self.take_trouble(line),
        }
    }

    fn take_trouble(&mut self, line: &SystemLine) {
        let at_ms = line.at_ms;
        let told = classify(line);
        if let Some((number, since_ms)) = self.open
            && told.is_none()
            && line.of == LineOf::Kernel
            && (0..=REPORT_MS).contains(&(at_ms - since_ms))
        {
            self.log.change(number, |event| event.add_line(&line.text));
        }
        if let Some(told) = told {
            self.add_told(told, line);
        }
        if line.of == LineOf::Kernel {
            self.lately.push_back((at_ms, line.text.clone()));
            if self.lately.len() > REPORT_LINES {
                self.lately.pop_front();
            }
        }
    }

    fn add_told(&mut self, told: Told, line: &SystemLine) {
        let Told {
            kind,
            subject,
            summary,
        } = told;
        let at_ms = line.at_ms;
        let subject = self.gpus.get(&subject).cloned().unwrap_or(subject);
        let mut event = Event::new(at_ms, subject, "");
        event.summary = dgxtop_core::text::sanitize_message(&summary);
        if kind == EventKind::OutOfMemory {
            // Who held the memory stands before the line that names the
            // program it ended.
            let before = self.lately.iter();
            let before = before.filter(|(at, _)| (0..=REPORT_MS).contains(&(at_ms - at)));
            for (_, before) in before {
                event.add_line(before);
            }
        }
        event.add_line(&line.text);
        if kind.is_serious() {
            self.progress.boot.trouble = Some((at_ms, kind.id().to_owned()));
        }
        if kind.is_serious() && line.boot == self.boot {
            event.record = self.record_before(at_ms, None);
        }
        let number = self.log.add(kind, event);
        self.open = kind.is_serious().then_some((number, at_ms));
    }

    /// Another boot begins with `next`: the one before it ended.
    fn end_boot(&mut self, next: &SystemLine, losses: Option<u64>) {
        let begun = BootSeen {
            id: next.boot.clone(),
            last_ms: next.at_ms,
            ..BootSeen::default()
        };
        let ended = std::mem::replace(&mut self.progress.boot, begun);
        self.open = None;
        self.lately.clear();
        if ended.id.is_empty() {
            return;
        }
        let last_lines = self.system.end_of(&ended.id);
        let last_ms = last_lines.iter().map(|(at_ms, _)| *at_ms).max();
        let last_ms = last_ms.unwrap_or(ended.last_ms).max(ended.last_ms);
        // A journal that returns after an outage may explain a stop already
        // seen in the black box. Keep the original readings in that case.
        let provisional = self.progress.provisional_stops.remove(&ended.id);
        if ended.is_closed {
            if let Some(number) = provisional {
                self.log.dismiss_stop(number);
            }
            let away = away(last_ms, next.at_ms);
            let mut event = Event::new(last_ms, "machine", format!("shut down, back {away}"));
            event.last_ms = next.at_ms;
            self.log.add(EventKind::Restart, event);
            return;
        }
        if let Some(number) = provisional {
            self.log.change(number, |event| {
                for (_, line) in &last_lines {
                    event.add_line(line);
                }
            });
            return;
        }
        let lines: Vec<String> = last_lines.into_iter().map(|(_, line)| line).collect();
        self.add_stop(&ended, last_ms, next.at_ms, &lines, losses);
    }

    /// Without the journal the black box alone shows that another boot
    /// ended while dgxtop watched it.
    fn find_a_stop_without_the_journal(&mut self, losses: Option<u64>) {
        let boot = &self.boot;
        let mut earlier = self.moments.iter().rev();
        let Some(last) = earlier.find(|moment| moment.boot != *boot) else {
            return;
        };
        let (last_ms, ended) = (last.at_ms, last.boot.clone());
        if last_ms <= self.progress.closed_ms
            || (ended == self.progress.boot.id && self.progress.boot.is_closed)
        {
            return;
        }
        let back = self.moments.iter().find(|moment| moment.boot == *boot);
        let back_ms = back.map_or(last_ms, |moment| moment.at_ms);
        // A final reading may be later than the journal's shutdown line.
        if self.log.events().iter().rev().any(|it| {
            matches!(it.kind, EventKind::SuddenStop | EventKind::Restart)
                && it.event.at_ms <= back_ms
                && it.event.last_ms >= last_ms
        }) {
            return;
        }
        let ended = BootSeen {
            id: ended,
            ..self.progress.boot.clone()
        };
        let number = self.add_stop(&ended, last_ms, back_ms, &[], losses);
        self.progress.provisional_stops.insert(ended.id, number);
    }

    fn add_stop(
        &mut self,
        ended: &BootSeen,
        last_ms: i64,
        back_ms: i64,
        lines: &[String],
        losses: Option<u64>,
    ) -> i64 {
        // The black box may have seen more than the journal kept.
        let watched = self.moments.iter().filter(|it| it.boot == ended.id);
        let watched_ms = watched.map(|it| it.at_ms).max();
        let at_ms = watched_ms.unwrap_or(last_ms).max(last_ms);
        let record = self.record_before(at_ms, Some(&ended.id));
        let trouble = ended.trouble.as_ref();
        let trouble = trouble.filter(|(trouble_ms, _)| at_ms - trouble_ms <= LAST_TROUBLE_MS);
        let away = away(at_ms, back_ms);
        let mut event = Event::new(at_ms, "machine", format!("no shutdown, back {away}"));
        event.last_ms = back_ms;
        event.clues = of_a_sudden_stop(&Traces {
            at_ms,
            record: record.as_ref(),
            survived: self.progress.survived,
            power_losses: losses,
            last_trouble: trouble.and_then(|(_, kind)| EventKind::from_id(kind)),
            events: self.log.events(),
        });
        event.record = record;
        for line in lines.iter().chain(&self.system.crash_dump(at_ms)) {
            event.add_line(line);
        }
        self.log.add(EventKind::SuddenStop, event)
    }
}

/// `after 50 s`
fn away(from_ms: i64, to_ms: i64) -> String {
    let seconds = (to_ms - from_ms).max(0) / 1_000;
    match (seconds / 3_600, seconds / 60) {
        (0, 0..=1) => format!("after {seconds} s"),
        (0, minutes) => format!("after {minutes} min"),
        (1..=47, minutes) => format!("after {} h {} min", minutes / 60, minutes % 60),
        (hours, _) => format!("after {} days", hours / 24),
    }
}
