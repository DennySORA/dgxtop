//! The one history: what is recorded, and what the screen reads of it.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dgxtop_core::action::Signal;
use dgxtop_core::bars::{Bar, Window};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{BootId, ProcessKey, Series};
use dgxtop_core::process_model::{ProcessHistoryModel, RunDetail, RunRequest};
use dgxtop_core::process_probe::{ProbeReport, ProbeTarget};
use dgxtop_core::recorded::{Changes, Gone, Recorded};
use dgxtop_core::snapshot::Snapshot;
use dgxtop_core::view::{DiskHistory, HistoryPart};

use crate::blocks::Blocks;
use crate::clock::{ClockWatch, Now};
use crate::keeper::Keeper;
use crate::process::Runs;
use crate::series::ChartedSeries;

/// Cheap to clone: the Manager's thread, the probe's and the [`Keeper`]'s
/// share it.
#[derive(Clone)]
pub struct History {
    clock: Arc<dyn TimeProvider>,
    book: Arc<Mutex<Book>>,
    /// Wakes the keeper.
    wake: SyncSender<()>,
}

impl fmt::Debug for History {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("History").finish_non_exhaustive()
    }
}

/// The history while it is read; nothing is recorded meanwhile.
pub struct Pages<'a> {
    book: MutexGuard<'a, Book>,
    wake: &'a SyncSender<()>,
}

impl fmt::Debug for Pages<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Pages").finish_non_exhaustive()
    }
}

/// What the history knows.
#[derive(Debug)]
pub(crate) struct Book {
    pub(crate) blocks: Blocks,
    series: ChartedSeries,
    runs: Runs,
    clock: ClockWatch,
    /// Its file is not read yet: the recording starts on top of what it
    /// holds.
    is_opening: bool,
    /// Nothing more comes: the keeper is to write the rest.
    pub(crate) is_closing: bool,
    disk: DiskHistory,
    /// Series the file is to forget.
    gone_series: Vec<u32>,
}

/// Up to where the file has the series and the runs.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Saved {
    /// The highest number of a series in it.
    pub(crate) series: u32,
    pub(crate) runs: u64,
}

impl History {
    /// The clock runs in the boot `boot_id`: runs of an earlier one have
    /// ended. `kept_on_disk`: the keeper reads the file first, and the
    /// recording starts when it has.
    #[must_use]
    pub fn new(
        clock: Arc<dyn TimeProvider>,
        boot_id: BootId,
        kept_on_disk: bool,
    ) -> (Self, Keeper) {
        let book = Book {
            blocks: Blocks::default(),
            series: ChartedSeries::default(),
            runs: Runs::new(boot_id, Now::of(&*clock)),
            clock: ClockWatch::new(),
            is_opening: kept_on_disk,
            is_closing: false,
            disk: if kept_on_disk {
                DiskHistory::On
            } else {
                DiskHistory::Off
            },
            gone_series: Vec::new(),
        };
        let book = Arc::new(Mutex::new(book));
        // One that waits is enough: the keeper looks for all there is to do.
        let (wake, woken) = sync_channel(1);
        let keeper = Keeper::new(Arc::clone(&book), Arc::clone(&clock), woken);
        (Self { clock, book, wake }, keeper)
    }

    fn book(&self) -> MutexGuard<'_, Book> {
        lock(&self.book)
    }

    /// Records what `snapshot` tells and was not recorded before. Whether
    /// its processes were read since the last one: then the followed ones
    /// are to be probed.
    #[must_use]
    pub fn record(&self, snapshot: &Snapshot) -> bool {
        self.book().record(snapshot, Now::of(&*self.clock))
    }

    /// Opens it for reading: all of a page is of one moment.
    #[must_use]
    pub fn open(&self) -> Pages<'_> {
        Pages {
            book: self.book(),
            wake: &self.wake,
        }
    }

    /// The runs and colors; the same `Arc` until something changed.
    #[must_use]
    pub fn runs(&self) -> Arc<ProcessHistoryModel> {
        let mut book = self.book();
        let kept_on_disk = book.disk == DiskHistory::On;
        book.runs.model(kept_on_disk)
    }

    /// Whether it is kept on disk, and why not when that failed.
    #[must_use]
    pub fn disk(&self) -> DiskHistory {
        self.book().disk.clone()
    }

    /// The followed processes, to probe them.
    #[must_use]
    pub fn probe_targets(&self) -> Vec<ProbeTarget> {
        self.book().runs.probe_targets()
    }

    /// Takes what a probe of them read.
    pub fn take_probe(&self, report: &ProbeReport) {
        let now = Now::of(&*self.clock);
        self.book().runs.take_probe(report, now);
    }

    /// dgxtop sent `signal` to `key` (D-71): why it ends, if it soon does.
    pub fn note_signal(&self, key: &ProcessKey, signal: Signal) {
        let now = Now::of(&*self.clock);
        self.book().runs.note_signal(key, signal, now);
    }

    /// The user deleted these runs (D-108): the ended ones leave the list
    /// now and the file with its next write; a run still running stays. What
    /// was recorded of them goes with its time, under a number that says
    /// nothing any more.
    pub fn delete(&self, runs: &[ProcessKey]) {
        self.book().runs.delete(runs);
    }

    /// Nothing more comes: the keeper writes the rest and ends.
    pub fn close(&self) {
        self.book().is_closing = true;
        // Where one waits already, the keeper wakes up for that one.
        self.wake.try_send(()).unwrap_or_default();
    }
}

impl Pages<'_> {
    /// When the first of all that is recorded begins, UTC seconds, to some
    /// days.
    #[must_use]
    pub fn first_s(&self) -> Option<i64> {
        self.book.blocks.first_s()
    }

    /// What a series was in each bar of `window`.
    #[must_use]
    pub fn bars(&mut self, series: &Series, window: &Window) -> Vec<Bar> {
        let Book {
            series: of, blocks, ..
        } = &mut *self.book;
        of.bars(series, window, blocks)
    }

    /// What the run `key` held on the GPU labelled `gpu` in each bar of
    /// `window`.
    #[must_use]
    pub fn held_by(&mut self, key: &ProcessKey, gpu: &str, window: &Window) -> Vec<Bar> {
        let Book { runs, blocks, .. } = &mut *self.book;
        runs.held_by(key, gpu, window, blocks)
    }

    /// Each process's part of a chart of what the GPUs labelled `gpus` held
    /// together, whose bars over `window` are `total`.
    #[must_use]
    pub fn memory_parts(
        &mut self,
        gpus: &BTreeSet<String>,
        total: &[Bar],
        window: &Window,
    ) -> Vec<HistoryPart> {
        let Book { runs, blocks, .. } = &mut *self.book;
        runs.memory_parts(gpus, total, window, blocks)
    }

    /// The run `request` names, with its bars on a clock `utc_offset_s`
    /// ahead of UTC; `None` when it is not listed.
    #[must_use]
    pub fn run(&mut self, request: &RunRequest, utc_offset_s: i32) -> Option<RunDetail> {
        let Book { runs, blocks, .. } = &mut *self.book;
        runs.detail(request, blocks, utc_offset_s.into())
    }

    /// Whether some of what was read is missing because only the file has
    /// it: the keeper brings it back.
    #[must_use]
    pub fn is_waiting(&self) -> bool {
        self.book.is_opening || self.book.blocks.is_waiting()
    }
}

impl Drop for Pages<'_> {
    fn drop(&mut self) {
        if self.is_waiting() {
            // One that waits already does for this too.
            self.wake.try_send(()).unwrap_or_default();
        }
    }
}

impl Book {
    fn record(&mut self, snapshot: &Snapshot, now: Now) -> bool {
        if self.clock.was_set_back(now) {
            self.blocks.forget_after(now.utc_s());
        }
        if self.is_opening {
            return self.runs.record(snapshot, now, None);
        }
        self.series.record(snapshot, now, &mut self.blocks);
        self.gone_series.extend(self.series.make_room());
        self.runs.record(snapshot, now, Some(&mut self.blocks))
    }

    /// Starts recording on top of what the file held. What lies ahead of
    /// the clock is left out: it would keep new readings from their time.
    pub(crate) fn open(&mut self, recorded: Recorded, now: Now) {
        let last_number = recorded.last_number;
        self.blocks
            .restore(last_number, recorded.open, recorded.closed);
        self.blocks.forget_after(now.utc_s());
        self.series.restore(recorded.series);
        self.runs.restore(recorded.runs, now);
        self.is_opening = false;
    }

    pub(crate) fn set_disk(&mut self, disk: DiskHistory) {
        self.disk = disk;
        self.runs.outdate_model();
    }

    /// What the file lacks that has `saved`, or nothing yet; and what it has
    /// once that is written.
    pub(crate) fn unsaved(&mut self, saved: Option<Saved>) -> (Changes, Saved) {
        let (blocks, gone_blocks) = self.blocks.unsaved();
        let (runs, revision, gone_runs) = self.runs.unsaved(saved.map(|saved| saved.runs));
        let last_number = self.blocks.last_number();
        let changes = Changes {
            series: self.series.since(saved.map(|saved| saved.series)),
            runs,
            blocks,
            gone: Gone {
                series: std::mem::take(&mut self.gone_series),
                runs: gone_runs,
                blocks: gone_blocks,
            },
            last_number,
        };
        let after = Saved {
            series: last_number,
            runs: revision,
        };
        (changes, after)
    }

    pub(crate) fn saved(&mut self, changes: &Changes) {
        self.blocks.saved(&changes.blocks);
    }

    /// Nothing of `changes` was written.
    pub(crate) fn not_saved(&mut self, changes: Changes) {
        self.blocks.not_saved(&changes.blocks, changes.gone.blocks);
        self.runs.not_saved(changes.gone.runs);
        self.gone_series.extend(changes.gone.series);
    }
}

pub(crate) fn lock(book: &Mutex<Book>) -> MutexGuard<'_, Book> {
    book.lock().unwrap_or_else(PoisonError::into_inner)
}
