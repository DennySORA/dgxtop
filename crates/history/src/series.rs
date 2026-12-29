//! The series the charts of the machine and of its GPUs are drawn of.

use std::collections::BTreeMap;

use dgxtop_compression::{Grain, Track};
use dgxtop_core::bars::{Bar, Window};
use dgxtop_core::course::{Course, Told};
use dgxtop_core::entity::{attributes, block_layer};
use dgxtop_core::identity::Series;
use dgxtop_core::metric::Metric;
use dgxtop_core::recorded::{CHARTED_METRICS, StoredSeries, is_charted};
use dgxtop_core::snapshot::{Snapshot, Value};

use crate::blocks::Blocks;
use crate::clock::Now;
use crate::pen::Pen;

/// Series kept at most: a machine full of containers makes a new network
/// interface each time one starts.
const MAX_SERIES: usize = 256;

#[derive(Debug, Default)]
pub(crate) struct ChartedSeries(BTreeMap<Series, Line>);

/// A series being recorded.
#[derive(Debug)]
struct Line {
    number: u32,
    course: Course,
    pen: Pen,
    /// When it had a value last; 0 since this start.
    told_s: i64,
}

impl Line {
    fn new(number: u32) -> Self {
        Self {
            number,
            course: Course::default(),
            pen: Pen::default(),
            told_s: 0,
        }
    }

    const fn track(&self) -> Track {
        Track {
            number: self.number,
            part: 0,
        }
    }
}

impl ChartedSeries {
    pub(crate) fn restore(&mut self, stored: Vec<StoredSeries>) {
        let stored = stored.into_iter();
        self.0 = stored
            .map(|stored| (stored.series, Line::new(stored.number)))
            .collect();
    }

    /// Records what `snapshot` tells and was not recorded before.
    pub(crate) fn record(&mut self, snapshot: &Snapshot, now: Now, blocks: &mut Blocks) {
        let told = CHARTED_METRICS
            .into_iter()
            .flat_map(|metric| snapshot.values.of(metric))
            .filter(|entry| is_kept(&entry.series, snapshot));
        for entry in told {
            let is_told = entry.current(now.boot_ns).is_some();
            let line = match self.0.get_mut(&entry.series) {
                Some(line) => line,
                None if is_told => {
                    let line = Line::new(blocks.new_number());
                    self.0.entry(entry.series.clone()).or_insert(line)
                }
                None => continue,
            };
            if is_told {
                line.told_s = now.utc_s();
            }
            let (track, grain) = (line.track(), Grain::of(entry.series.metric.unit()));
            let Line { course, pen, .. } = line;
            course.follow(&told_of(&entry.value), now.boot_ns, |span| {
                let span_ns = (now.utc_of(span.from_ns), now.utc_of(span.until_ns));
                pen.draw(span_ns, span.level, |second, mean| {
                    blocks.write(track, grain, second, mean);
                });
            });
        }
    }

    /// Past [`MAX_SERIES`] those whose data ended first give way: their
    /// numbers.
    pub(crate) fn make_room(&mut self) -> Vec<u32> {
        let over = self.0.len().saturating_sub(MAX_SERIES);
        let mut by_end: Vec<(i64, &Series)> = self
            .0
            .iter()
            .map(|(series, line)| (line.told_s, series))
            .collect();
        by_end.sort_unstable();
        let ended = by_end.into_iter().take(over);
        let ended: Vec<Series> = ended.map(|(_, series)| series.clone()).collect();
        let gone = ended.iter().filter_map(|series| self.0.remove(series));
        gone.map(|line| line.number).collect()
    }

    pub(crate) fn bars(&self, series: &Series, window: &Window, blocks: &mut Blocks) -> Vec<Bar> {
        self.0.get(series).map_or_else(
            || vec![Bar::default(); window.count],
            |line| blocks.bars(line.track(), window),
        )
    }

    /// Those with a number above `number`: later series have higher ones.
    /// Without one all of them.
    pub(crate) fn since(&self, number: Option<u32>) -> Vec<StoredSeries> {
        let newer = self.0.iter().filter(|(_, line)| Some(line.number) > number);
        newer
            .map(|(series, line)| StoredSeries {
                number: line.number,
                series: series.clone(),
            })
            .collect()
    }
}

/// How busy a drive is, is kept of the drive alone: its partitions and the
/// volumes on them have no chart.
fn is_kept(series: &Series, snapshot: &Snapshot) -> bool {
    let is_drive = || {
        let device = snapshot.entity(&series.entity);
        let layer = device.and_then(|device| device.attribute(attributes::BLOCK_LAYER));
        layer == Some(block_layer::DISK)
    };
    is_charted(series) && (series.metric != Metric::DiskBusy || is_drive())
}

/// A mean is taken to be of three intervals at most, not of the hours the
/// machine slept: a value is stale after as long.
fn told_of(value: &Value) -> Told<'_> {
    let told = Told::from(value);
    let period_ns = value.stale_ns.saturating_sub(value.read_ns);
    let earliest_ns = value.read_ns.saturating_sub(period_ns);
    Told {
        since_ns: told.since_ns.max(earliest_ns),
        ..told
    }
}
