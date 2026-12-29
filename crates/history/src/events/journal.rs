//! What the system writes: which event each line begins or goes on with, and
//! how each boot ended.

use dgxtop_core::event::evidence::Evidence;
use dgxtop_core::event::system::{BootSeen, DriveCounters, Incident, LineOf, Progress};
use dgxtop_core::event::system::{SystemLine, SystemLines};
use dgxtop_core::event::{Event, EventClass, EventKind, Logged};
use dgxtop_core::text::sanitize_message;

use super::classify::{Told, classify, is_of_nvidia};
use super::kernel_report::{Reader, module_of};
use super::{DRIVES_MS, LOOKED_AT_EACH_TIME, RULES, Recorder, STOOD_MS};

/// The kernel writes a report in one go: its lines are this close together.
const REPORT_MS: i64 = 2_000;
const REPORT_LINES: usize = 40;
/// What stands still is told of again and again, the last time not longer
/// ago than this.
const INCIDENT_MS: i64 = 10 * 60_000;

/// A report that the kernel is still writing.
#[derive(Debug)]
pub(super) struct Open {
    number: i64,
    /// When its last line came.
    at_ms: i64,
    rest: Rest,
}

/// Which of the next lines belong to it.
#[derive(Debug)]
enum Rest {
    All,
    /// The driver's own.
    OfTheDriver,
    /// Those that say where a standstill or a crash was.
    OfTheTrace(Reader),
}

impl Recorder {
    pub(super) fn look(&mut self, now_ms: i64) {
        self.looked_ms = now_ms;
        let is_first = !self.is_ready;
        // The drives are asked first: what they count tells of the stop that
        // the journal shows.
        let losses = (now_ms - self.asked_drives_ms >= DRIVES_MS || is_first)
            .then(|| self.ask_drives(now_ms))
            .flatten();
        let is_outdated = self.progress.rules != RULES;
        let cursor = self.progress.cursor.as_deref();
        let read = self.system.after(cursor.filter(|_| !is_outdated));
        let trouble = match read {
            Ok(SystemLines { lines, cursor }) => {
                let is_mute = lines.is_empty()
                    && (is_outdated
                        || self.progress.cursor.is_none()
                        || self.progress.boot.id != self.boot);
                let first_ms = lines.iter().map(|line| line.at_ms).min();
                let first_ms = first_ms.filter(|_| is_outdated);
                if first_ms.is_some() {
                    self.begin_again();
                }
                if cursor.is_some() {
                    self.progress.cursor = cursor;
                }
                for line in &lines {
                    self.take_line(line, losses);
                }
                if let Some(first_ms) = first_ms {
                    self.put_back_what_was_not_told_again(first_ms);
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
        self.read_limits(now_ms);
        if is_first || trouble != self.trouble {
            (self.trouble, self.is_ready) = (trouble, true);
            self.has_news = true;
            // Commit the cursor and incident ranges together on this beat.
            self.saved_ms = None;
        }
    }

    /// Forgets what came of the journal, but holds it until it was read
    /// again.
    fn begin_again(&mut self) {
        self.earlier = self.log.begin_again();
        let known = std::mem::take(&mut self.progress);
        self.progress = Progress {
            rules: RULES,
            survived: known.survived,
            stood_ms: known.stood_ms,
            drives: known.drives,
            closed_ms: known.closed_ms,
            limits: known.limits,
            journal_limits: known.journal_limits,
            limit_cursor: known.limit_cursor,
            ..Progress::default()
        };
    }

    /// The journal, which begins at `first_ms`, was read again. What is older
    /// or was seen elsewhere stays as it was.
    fn put_back_what_was_not_told_again(&mut self, first_ms: i64) {
        for logged in std::mem::take(&mut self.earlier) {
            let event = &logged.event;
            // Only the journal gives an event its lines.
            let is_told_again = logged.kind != EventKind::PowerLimit
                && event.at_ms >= first_ms
                && (!event.lines.is_empty() || self.is_end_known(&logged));
            if is_told_again {
                self.log.let_go(logged.number);
            } else {
                self.log.put_back(logged);
            }
        }
    }

    /// What was written down of the same trouble when the journal was read
    /// before.
    pub(super) fn known_before(&self, kind: EventKind, at_ms: i64) -> Option<&Event> {
        let same = self.earlier.iter().filter(|logged| logged.kind == kind);
        let mut same = same.map(|logged| &logged.event);
        same.find(|event| (event.at_ms - at_ms).abs() <= STOOD_MS)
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
        let is_late = self.is_of_an_ended_boot(line);
        if line.boot != self.progress.boot.id && !is_late {
            // What the drives count new belongs to the last stop alone.
            let losses = losses.filter(|_| line.boot == self.boot);
            self.end_boot(line, losses);
        }
        match line.of {
            LineOf::JournalStopped if is_late => self.end_as_it_should(&line.boot),
            LineOf::JournalStarted if is_late => {}
            LineOf::JournalStarted => self.progress.boot.is_closed = false,
            LineOf::JournalStopped => self.progress.boot.is_closed = true,
            _ => self.take_trouble(line),
        }
        if !is_late {
            self.progress.boot.last_ms = line.at_ms;
        }
    }

    /// The boot of `id`, which can have ended.
    fn boot_of(&mut self, id: &str) -> Option<&mut BootSeen> {
        if self.progress.boot.id == id {
            return Some(&mut self.progress.boot);
        }
        let mut ended = self.progress.ended.iter_mut().map(|it| &mut it.boot);
        ended.find(|boot| boot.id == id)
    }

    fn take_trouble(&mut self, line: &SystemLine) {
        if line.of == LineOf::Kernel
            && let Some(boot) = self.boot_of(&line.boot)
        {
            boot.versions.take(&line.text);
        }
        let told = classify(line);
        // A report can say in the priority of an error what only belongs to
        // it.
        let is_detail = told
            .as_ref()
            .is_none_or(|told| told.kind == EventKind::KernelMessage);
        let is_read = is_detail && line.of == LineOf::Kernel && self.read_on(line);
        if let Some(told) = told.filter(|_| !is_read) {
            self.add_told(told, line);
        }
        if line.of == LineOf::Kernel {
            self.lately.push_back((line.at_ms, line.text.clone()));
            if self.lately.len() > REPORT_LINES {
                self.lately.pop_front();
            }
        }
    }

    /// Reads on in the open report; whether `line` belongs to it.
    fn read_on(&mut self, line: &SystemLine) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if !(0..=REPORT_MS).contains(&(line.at_ms - open.at_ms)) {
            return false;
        }
        let number = open.number;
        let reader = match &mut open.rest {
            Rest::OfTheDriver if !is_of_nvidia(&line.text) => return false,
            Rest::All | Rest::OfTheDriver => {
                self.log.change(number, |event| event.add_line(&line.text));
                return true;
            }
            Rest::OfTheTrace(reader) => reader,
        };
        self.log.change(number, |event| {
            let trace = event.trace.get_or_insert_default();
            if reader.read(&line.text, trace) {
                event.add_line(&line.text);
            }
        });
        self.retell(number);
        true
    }

    fn add_told(&mut self, told: Told, line: &SystemLine) {
        let Told {
            kind,
            subject,
            summary,
        } = told;
        let at_ms = line.at_ms;
        let subject = self.gpus.get(&subject).cloned().unwrap_or(subject);
        let mut event = Event::new(at_ms, subject, sanitize_message(&summary));
        if matches!(kind.class(), EventClass::Crashes | EventClass::Gpu)
            && let Some(boot) = self.boot_of(&line.boot)
        {
            event.versions = boot.versions.clone();
        }
        if kind.is_serious()
            && let Some(boot) = self.boot_of(&line.boot)
        {
            boot.trouble = Some((at_ms, kind.id().to_owned()));
        }
        match kind {
            EventKind::Lockup | EventKind::KernelCrash => self.add_report(kind, event, line),
            EventKind::DriverError => self.add_driver_error(event, line),
            _ => {
                if kind == EventKind::OutOfMemory {
                    self.add_what_came_before(&mut event);
                }
                event.add_line(&line.text);
                let number = self.log.add(kind, event);
                if kind.is_serious() {
                    self.put_record(number, at_ms, &line.boot);
                }
                self.open = kind.is_serious().then_some(Open {
                    number,
                    at_ms,
                    rest: Rest::All,
                });
            }
        }
    }

    /// Who held the memory stands before the line that names the program it
    /// ended.
    fn add_what_came_before(&self, event: &mut Event) {
        let at_ms = event.at_ms;
        let before = self.lately.iter();
        let before = before.filter(|(at, _)| (0..=REPORT_MS).contains(&(at_ms - at)));
        for (_, before) in before {
            event.add_line(before);
        }
    }

    /// A standstill is told of again and again, of the one that does not get
    /// on and of all who wait for it: together they are one event.
    fn add_report(&mut self, kind: EventKind, event: Event, line: &SystemLine) {
        let at_ms = line.at_ms;
        let known = self.incident(&line.boot, at_ms).filter(|number| {
            let of = self.log.find(*number).map(|logged| logged.kind);
            // A crash after a standstill is another matter; who waits after
            // a crash waits for what it left behind.
            of == Some(kind) || of == Some(EventKind::KernelCrash)
        });
        let number = known.unwrap_or_else(|| self.add_incident(kind, event, &line.boot));
        self.log
            .change(number, |event| event.times += u32::from(known.is_some()));
        self.open_report(number, line);
        self.go_on(number, at_ms, &line.boot);
        self.retell(number);
    }

    /// The lines after `line` say where it was.
    fn open_report(&mut self, number: i64, line: &SystemLine) {
        let open = &mut self.open;
        self.log.change(number, |event| {
            let trace = event.trace.get_or_insert_default();
            let (reader, is_new) = Reader::open(line.text.trim(), trace);
            *open = Some(Open {
                number,
                at_ms: line.at_ms,
                rest: Rest::OfTheTrace(reader),
            });
            if is_new {
                event.add_line(&line.text);
            }
        });
    }

    /// Says anew what is known of a standstill or a crash.
    fn retell(&mut self, number: i64) {
        let Some(kind) = self.log.find(number).map(|logged| logged.kind) else {
            return;
        };
        if kind == EventKind::DriverError {
            return;
        }
        self.log.change(number, |event| {
            let Some(trace) = event.trace.as_ref().filter(|it| !it.function.is_empty()) else {
                return;
            };
            if !trace.module.is_empty() {
                event.subject.clone_from(&trace.module);
            }
            event.summary = if kind == EventKind::KernelCrash {
                let first = event.lines.first().map_or("", |line| line.trim());
                sanitize_message(&format!("{first} · in {}", trace.place()))
            } else {
                trace.words()
            };
        });
    }

    /// The event of the standstill or the crash that `boot` is still in.
    pub(super) fn incident(&mut self, boot: &str, at_ms: i64) -> Option<i64> {
        let incident = self.boot_of(boot)?.incident?;
        (at_ms - incident.last_ms <= INCIDENT_MS).then_some(incident.number)
    }

    pub(super) fn add_incident(&mut self, kind: EventKind, event: Event, boot: &str) -> i64 {
        let at_ms = event.at_ms;
        let number = self.log.add(kind, event);
        self.put_record(number, at_ms, boot);
        number
    }

    /// The incident of `number` still goes on at `at_ms`.
    pub(super) fn go_on(&mut self, number: i64, at_ms: i64, boot: &str) {
        self.log
            .change(number, |event| event.last_ms = event.last_ms.max(at_ms));
        if let Some(seen) = self.boot_of(boot) {
            seen.incident = Some(Incident {
                number,
                last_ms: at_ms,
            });
        }
        self.unexamined.insert(number, boot.to_owned());
    }

    /// The driver says in several lines what went wrong once.
    fn add_driver_error(&mut self, mut event: Event, line: &SystemLine) {
        let at_ms = line.at_ms;
        let burst = self.open.as_mut().filter(|open| {
            matches!(open.rest, Rest::OfTheDriver)
                && (0..=REPORT_MS).contains(&(at_ms - open.at_ms))
        });
        if let Some(open) = burst {
            open.at_ms = at_ms;
            self.log.change(open.number, |event| {
                event.last_ms = event.last_ms.max(at_ms);
                event.add_new_line(&line.text);
            });
            return;
        }
        let has_a_trace = is_of_a_warning(&line.text);
        if !has_a_trace {
            event.add_line(&line.text);
        }
        let number = self.log.add(EventKind::DriverError, event);
        if has_a_trace {
            self.open_report(number, line);
        } else {
            self.open = Some(Open {
                number,
                at_ms,
                rest: Rest::OfTheDriver,
            });
        }
        self.measure_the_memory(number, at_ms, &line.boot);
        let times = self.log.find(number).map_or(0, |logged| logged.event.times);
        if times <= LOOKED_AT_EACH_TIME || times.is_multiple_of(LOOKED_AT_EACH_TIME) {
            self.unexamined.insert(number, line.boot.clone());
        }
    }

    /// Whether the memory of a GPU was nearly full, each time the driver
    /// reports an error: what is so each time is more than chance.
    fn measure_the_memory(&mut self, number: i64, at_ms: i64, boot: &str) {
        let minutes = self.minutes_before(at_ms, boot);
        let evidence = Evidence {
            at_ms,
            minutes: &minutes,
            hours: &[],
        };
        if let Some(is_full) = evidence.is_gpu_memory_full() {
            self.log.change(number, |event| {
                event.gpu_memory_full.get_or_insert_default().count(is_full);
            });
        }
    }
}

/// The kernel found something that must not be, and writes its stack.
fn is_of_a_warning(text: &str) -> bool {
    module_of(text.trim()).is_some()
}

/// Whether an event tells how a boot ended.
pub(super) const fn is_end(logged: &Logged) -> bool {
    matches!(logged.kind, EventKind::SuddenStop | EventKind::Restart)
}
