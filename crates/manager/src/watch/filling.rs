//! What runs full: the RAM, a GPU's memory or a file system that loses room
//! at a steady pace, as with a leak or with one checkpoint after another.
//!
//! It is looked at once a minute. A straight line through the last hour says
//! when nothing is left, where the hour is one.

use std::collections::{BTreeMap, VecDeque};

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::identity::Series;
use dgxtop_core::metric::Metric;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::snapshot::Snapshot;

const LOOK_NS: u64 = 60 * NANOS_PER_SECOND;
const LOOKS: usize = 60;
const LEAST_LOOKS: usize = 30;
/// How much of what happened the line has to explain.
const LEAST_FIT: f64 = 0.9;
/// The end of the hour goes on at least so much as fast as the whole of it:
/// what is loaded at the start and then stays is no leak.
const LEAST_PACE: f64 = 0.7;
/// It is told after so many looks that agree.
const SURE: u8 = 2;
/// ... and no more after so many in a row that do not.
const UNSURE: u8 = 3;

/// What has room for something.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Room {
    Ram,
    GpuMemory,
    FileSystem,
}

impl Room {
    const ALL: [Self; 3] = [Self::Ram, Self::GpuMemory, Self::FileSystem];

    /// What tells how much is left.
    const fn left(self) -> Metric {
        match self {
            Self::Ram => Metric::MemoryAvailable,
            Self::GpuMemory => Metric::GpuMemoryFbFree,
            Self::FileSystem => Metric::FsAvailable,
        }
    }

    /// With more time left it is no hurry. A leak of memory goes on for as
    /// long as its program; a download mostly ends before the disk is full.
    const fn soon_minutes(self) -> f64 {
        match self {
            Self::Ram | Self::GpuMemory => 12.0 * 60.0,
            Self::FileSystem => 3.0 * 60.0,
        }
    }
}

/// A room that runs full.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Filling {
    pub(crate) room: Room,
    /// What is left of it.
    pub(crate) series: Series,
    /// Since when it is told of, on the boot clock.
    pub(crate) since_ns: u64,
    /// Until nothing is left at this pace.
    pub(crate) minutes_left: f64,
}

#[derive(Debug, Default)]
pub(super) struct Rooms {
    looked_ns: Option<u64>,
    by_series: BTreeMap<Series, Track>,
}

#[derive(Debug, Default)]
struct Track {
    /// The latest last.
    left: VecDeque<f64>,
    /// How sure it is, up to [`SURE`] while it is not told of and down from
    /// [`UNSURE`] while it is.
    sureness: u8,
    told: Option<Filling>,
}

impl Rooms {
    pub(super) fn observe(&mut self, snapshot: &Snapshot, now_ns: u64) {
        let is_early = |looked: u64| now_ns.saturating_sub(looked) < LOOK_NS;
        if self.looked_ns.is_some_and(is_early) {
            return;
        }
        self.looked_ns = Some(now_ns);
        let mut seen = Vec::new();
        for room in Room::ALL {
            for entry in snapshot.values.of(room.left()) {
                let Some(left) = entry.level(now_ns) else {
                    continue;
                };
                let track = self.by_series.entry(entry.series.clone()).or_default();
                track.look(left, (room, &entry.series), now_ns);
                seen.push(entry.series.clone());
            }
        }
        self.by_series.retain(|series, _| seen.contains(series));
    }

    pub(super) fn filling(&self) -> Vec<Filling> {
        let tracks = self.by_series.values();
        tracks.filter_map(|track| track.told.clone()).collect()
    }
}

impl Track {
    fn look(&mut self, left: f64, (room, series): (Room, &Series), now_ns: u64) {
        if self.left.len() == LOOKS {
            self.left.pop_front();
        }
        self.left.push_back(left);
        let minutes_left = minutes_left(self.left.make_contiguous())
            .filter(|minutes| *minutes <= room.soon_minutes());
        match (&mut self.told, minutes_left) {
            (Some(told), Some(minutes)) => {
                told.minutes_left = minutes;
                self.sureness = UNSURE;
            }
            (Some(_), None) => {
                self.sureness = self.sureness.saturating_sub(1);
                if self.sureness == 0 {
                    self.told = None;
                }
            }
            (None, Some(minutes)) => {
                self.sureness += 1;
                if self.sureness >= SURE {
                    self.sureness = UNSURE;
                    self.told = Some(Filling {
                        room,
                        series: series.clone(),
                        since_ns: now_ns,
                        minutes_left: minutes,
                    });
                }
            }
            (None, None) => self.sureness = 0,
        }
    }
}

/// In how many minutes nothing is left if it goes on as in `left`, a look a
/// minute; `None` where that says nothing.
fn minutes_left(left: &[f64]) -> Option<f64> {
    if left.len() < LEAST_LOOKS {
        return None;
    }
    let (pace, fit) = line_through(left)?;
    let (pace_now, _) = line_through(left.get(left.len() * 2 / 3..)?)?;
    let is_steady = pace < 0.0 && fit >= LEAST_FIT && pace_now <= LEAST_PACE * pace;
    let minutes = left.last()? / -pace;
    is_steady.then_some(minutes)
}

/// The slope of the straight line nearest to `values`, one step apart, and
/// how much of their differences it explains; `None` where they are all the
/// same.
fn line_through(values: &[f64]) -> Option<(f64, f64)> {
    let count = values.len().to_f64_lossy();
    let mean = values.iter().sum::<f64>() / count;
    let middle = (count - 1.0) / 2.0;
    let (mut across, mut along, mut whole) = (0.0, 0.0, 0.0);
    for (place, value) in values.iter().enumerate() {
        let (step, height) = (place.to_f64_lossy() - middle, value - mean);
        across += step * height;
        along += step * step;
        whole += height * height;
    }
    let is_level = whole <= 0.0 || along <= 0.0;
    let slope = across / along;
    (!is_level).then(|| (slope, slope * across / whole))
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{MEMORY, SCOPE_HOST};
    use dgxtop_core::testing::{measured, put, snapshot};

    use super::*;

    const GIB: f64 = 1_073_741_824.0;

    /// What is told of the RAM after each of the minutes in `left`, in GiB.
    fn told(left: impl IntoIterator<Item = f64>) -> Vec<Option<f64>> {
        let mut rooms = Rooms::default();
        let minutes = (1..).zip(left);
        let told = minutes.map(|(minute, left)| {
            let now_ns = minute * LOOK_NS;
            let mut snapshot = snapshot();
            let value = measured(left * GIB, now_ns);
            put(
                &mut snapshot,
                Metric::MemoryAvailable,
                MEMORY,
                SCOPE_HOST,
                value,
            );
            rooms.observe(&snapshot, now_ns);
            rooms.observe(&snapshot, now_ns + LOOK_NS / 2);
            rooms.filling().first().map(|filling| filling.minutes_left)
        });
        told.collect()
    }

    #[test]
    fn a_leak_is_told_with_the_time_that_is_left() {
        // A GiB a minute of 100, not quite evenly.
        let uneven = |minute: u32| 100.0 - f64::from(minute) + f64::from(minute % 3) / 2.0;
        let told = told((0..60).map(uneven));
        assert_eq!(told[29], None, "one look is not enough");
        assert!((told[30].unwrap() - 70.0).abs() < 2.0, "{told:?}");
        assert!((told[59].unwrap() - 41.0).abs() < 2.0, "{told:?}");
    }

    #[test]
    fn what_was_loaded_and_stays_is_no_leak() {
        let loads = (0..60).map(|minute| f64::from(100 - minute.min(20)));
        assert_eq!(told(loads), [None; 60]);
        assert_eq!(told([64.0; 60]), [None; 60], "nothing happens");
        let falls_and_rises = (0..60).map(|minute| f64::from(50 + (minute % 10)));
        assert_eq!(told(falls_and_rises), [None; 60]);
        let slowly = (0..60).map(|minute| 100.0 - f64::from(minute) / 60.0);
        assert_eq!(told(slowly), [None; 60], "four days are no hurry");
    }

    /// It is told of until three looks in a row say otherwise.
    #[test]
    fn a_leak_that_stopped_is_told_no_more() {
        let stops = (0..60).map(|minute| f64::from(100 - minute.min(40)));
        let told = told(stops);
        assert!(told[40].is_some() && told[59].is_none(), "{told:?}");
        let last = told.iter().rposition(Option::is_some).unwrap();
        assert!((42..52).contains(&last), "{last}");
    }
}
