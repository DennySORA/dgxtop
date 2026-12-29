//! The black box (D-177): what the machine did in the last minutes, written
//! down before anybody knows that it will stop.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::metric::Metric;

/// Which value of the time since the moment before is kept: a mean hides
/// what a power supply has to stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    Last,
    Lowest,
    Highest,
}

/// One series of the black box.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Column {
    /// The part of the machine: `CPU`, `GPU 0`, `+12 V`.
    pub part: String,
    pub metric: Metric,
    pub kept: Kept,
}

impl Column {
    /// `GPU 0 GPU power peak highest W`, for a table's head.
    #[must_use]
    pub fn title(&self) -> String {
        let kept = match self.kept {
            Kept::Last => "",
            Kept::Lowest => " lowest",
            Kept::Highest => " highest",
        };
        let unit = self.metric.unit().symbol();
        let title = format!("{}: {}{kept} {unit}", self.part, self.metric.id());
        title.trim_end().to_owned()
    }
}

/// The one package most machines have.
const ONLY_PACKAGE: &str = "CPU package 0";

/// What the part of a column is called where people read it: `CPU` for `CPU
/// package 0`, `CPU 0p` for its `cluster:0p`, `GPU 0 fan 1`, and `GPU 0` for
/// `GPU 0 · RTX 5080`, whose color says the rest.
#[must_use]
pub fn short_part(part: &str) -> String {
    let part = part.split_once(BETWEEN).map_or(part, |(number, _)| number);
    let of_the_package = part.strip_prefix(ONLY_PACKAGE);
    let (start, rest) = of_the_package.map_or(("", part), |rest| ("CPU", rest));
    let rest = rest.replace(" cluster:", " ").replace(" fan:", " fan ");
    format!("{start}{rest}")
}

/// Between the three that make a name in [`Moment::everything`].
const BETWEEN: &str = " · ";

/// What a value is called in [`Moment::everything`].
#[must_use]
pub fn full_name(part: &str, metric_id: &str, scope: &str) -> String {
    [part, metric_id, scope].join(BETWEEN)
}

/// The part, the metric and the scope of such a name; `None` where this
/// version does not know the metric.
#[must_use]
pub fn parts_of_name(name: &str) -> Option<(&str, Metric, &str)> {
    let (rest, scope) = name.rsplit_once(BETWEEN)?;
    let (part, metric_id) = rest.rsplit_once(BETWEEN)?;
    Some((part, Metric::from_id(metric_id)?, scope))
}

/// What was measured up to one moment.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Moment {
    pub at_ms: i64,
    /// The boot it was in.
    pub boot: String,
    pub figures: Vec<(Column, f64)>,
    /// Every other value that was read, by name, in some of the moments.
    pub everything: BTreeMap<String, f64>,
    /// The programs that worked most then, and those that held most of a
    /// GPU's memory: `blender 42 · CPU 209 % · RAM 4.2 GiB · GPU 0 20 % 3.7
    /// GiB`.
    pub programs: Vec<String>,
    /// What the GPUs are called, by their places on the bus.
    #[serde(skip)]
    pub gpus: BTreeMap<String, String>,
    /// NVIDIA's driver has kept dgxtop's own question since then: it hangs
    /// in the kernel (D-181).
    #[serde(skip)]
    pub silent_since_ms: Option<i64>,
}

impl Moment {
    /// The values of `metric`, with their parts.
    pub fn of(&self, metric: Metric) -> impl Iterator<Item = (&str, f64)> {
        let figures = self.figures.iter();
        figures
            .filter(move |(column, _)| column.metric == metric)
            .map(|(column, value)| (column.part.as_str(), *value))
    }

    /// The highest of `metric` of all parts.
    #[must_use]
    pub fn highest(&self, metric: Metric) -> Option<f64> {
        self.of(metric).map(|(_, value)| value).reduce(f64::max)
    }
}

/// The moments before an event, as one table.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub columns: Vec<Column>,
    /// The time of each row, and a value or nothing for each column.
    pub rows: Vec<(i64, Vec<Option<f32>>)>,
    /// Of the last moment that has it.
    pub everything: BTreeMap<String, f64>,
    pub programs: Vec<String>,
}

impl Record {
    /// The table of `moments`, the earliest first; `None` without any.
    #[must_use]
    pub fn of(moments: &[Moment]) -> Option<Self> {
        let figures = moments.iter().flat_map(|moment| &moment.figures);
        let mut columns: Vec<Column> = figures.map(|(column, _)| column.clone()).collect();
        columns.sort_unstable();
        columns.dedup();
        let rows = moments.iter().map(|moment| {
            let mut row = vec![None; columns.len()];
            for (column, value) in &moment.figures {
                if let Ok(place) = columns.binary_search(column)
                    && let Some(cell) = row.get_mut(place)
                {
                    *cell = Some(crate::num::to_f32_lossy(*value));
                }
            }
            (moment.at_ms, row)
        });
        let rows: Vec<_> = rows.collect();
        let full = moments.iter().rev();
        let full = full.clone().find(|moment| !moment.everything.is_empty());
        (!rows.is_empty()).then(|| Self {
            columns,
            rows,
            everything: full.map_or_default(|it| it.everything.clone()),
            programs: full.map_or_default(|it| it.programs.clone()),
        })
    }

    /// The values of `metric` of each part, with their times.
    pub fn series(&self, metric: Metric) -> impl Iterator<Item = (&Column, Vec<(i64, f64)>)> {
        let columns = self.columns.iter().enumerate();
        let of_metric = columns.filter(move |(_, column)| column.metric == metric);
        of_metric.map(|(place, column)| {
            let values = self.rows.iter().filter_map(|(at_ms, row)| {
                let value = row.get(place).copied().flatten()?;
                Some((*at_ms, f64::from(value)))
            });
            (column, values.collect())
        })
    }
}

/// What the machine has stood so far without stopping: what it is compared
/// with when it did stop.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Survived {
    pub total_watts: f64,
    pub jump_watts: f64,
    /// How long the CPU and a GPU were busy together.
    pub busy_together_s: f64,
    pub watched_s: f64,
}

/// From this share of its cores on a processor is busy.
pub(super) const BUSY_PERCENT: f64 = 90.0;

impl Survived {
    /// Takes in a moment that is `seconds` long and long enough ago.
    pub fn take(&mut self, moment: &Moment, seconds: f64) {
        let highest = |metric| moment.highest(metric).unwrap_or(0.0);
        self.total_watts = self.total_watts.max(highest(Metric::HostPowerTotal));
        self.jump_watts = self.jump_watts.max(highest(Metric::GpuPowerJump));
        self.watched_s += seconds;
        if is_busy_together(moment) {
            self.busy_together_s += seconds;
        }
    }
}

/// Whether the CPU and a GPU were busy at the same time.
#[must_use]
pub fn is_busy_together(moment: &Moment) -> bool {
    [Metric::CpuUtilizationTotal, Metric::GpuUtilizationCompute]
        .into_iter()
        .all(|metric| {
            let busiest = moment.highest(metric);
            busiest.is_some_and(|percent| percent >= BUSY_PERCENT)
        })
}

/// What [`is_busy_together`] sees, as the beginning of a sentence.
pub(super) const BUSY_WORDS: &str = "CPU and GPU were both busy";

/// The same of a row of `record`.
pub(super) fn is_row_busy_together(record: &Record, row: &[Option<f32>]) -> bool {
    let is_busy = |metric| {
        let mut cells = record.columns.iter().zip(row);
        cells.any(|(column, value)| {
            column.metric == metric
                && value.is_some_and(|percent| f64::from(percent) >= BUSY_PERCENT)
        })
    };
    is_busy(Metric::CpuUtilizationTotal) && is_busy(Metric::GpuUtilizationCompute)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn figure(part: &str, metric: Metric, kept: Kept, value: f64) -> (Column, f64) {
        let part = part.to_owned();
        (Column { part, metric, kept }, value)
    }

    pub(crate) fn moment(at_s: i64, figures: Vec<(Column, f64)>) -> Moment {
        Moment {
            at_ms: at_s * 1_000,
            boot: "boot".to_owned(),
            figures,
            ..Moment::default()
        }
    }

    #[test]
    fn a_part_has_a_short_name() {
        for (part, short) in [
            ("CPU package 0", "CPU"),
            ("CPU package 1", "CPU package 1"),
            ("CPU package 0 cluster:0p", "CPU 0p"),
            ("CPU package 1 cluster:0p", "CPU package 1 0p"),
            ("GPU 0 · RTX 5080", "GPU 0"),
            ("GPU 1 fan:0", "GPU 1 fan 0"),
            ("+12 V", "+12 V"),
            ("", ""),
        ] {
            assert_eq!(short_part(part), short, "{part}");
        }
    }

    #[test]
    fn the_moments_before_an_event_become_one_table() {
        let watts = |watts| figure("GPU 0", Metric::GpuPowerPeak, Kept::Highest, watts);
        let volts = figure("+12 V", Metric::BoardVoltage, Kept::Lowest, 12.0);
        let mut first = moment(1, vec![watts(90.0), volts.clone()]);
        first.everything.insert("uptime".to_owned(), 5.0);
        let record = Record::of(&[first, moment(3, vec![watts(250.0)])]).unwrap();
        assert_eq!(record.columns, [volts.0, watts(0.0).0]);
        assert_eq!(
            record.rows,
            [
                (1_000, vec![Some(12.0), Some(90.0)]),
                (3_000, vec![None, Some(250.0)])
            ]
        );
        assert_eq!(record.everything.len(), 1, "of the last that has it");
        let series: Vec<_> = record.series(Metric::BoardVoltage).collect();
        assert_eq!(series[0].1, [(1_000, 12.0)]);
        assert_eq!(
            series[0].0.title(),
            "+12 V: board.voltage lowest V",
            "readable without this program"
        );
        assert_eq!(Record::of(&[]), None);
    }

    #[test]
    fn a_full_name_can_be_read_again() {
        let metric = Metric::GpuFanSpeed;
        for (part, scope) in [("GPU 0", "fan:0"), ("GPU 1 · RTX 3060", "gpu"), ("", "")] {
            let name = full_name(part, metric.id(), scope);
            assert_eq!(parts_of_name(&name), Some((part, metric, scope)));
        }
        for unknown in ["", "uptime", "GPU 0 · gpu", "GPU 0 · gpu.of.tomorrow · gpu"] {
            assert_eq!(parts_of_name(unknown), None, "{unknown}");
        }
    }

    #[test]
    fn what_was_stood_is_the_highest_of_each() {
        let mut survived = Survived::default();
        let busy = |cpu, gpu| {
            let cpu = figure("CPU", Metric::CpuUtilizationTotal, Kept::Highest, cpu);
            let total = figure("all", Metric::HostPowerTotal, Kept::Highest, 490.0);
            let gpu = figure("GPU 0", Metric::GpuUtilizationCompute, Kept::Highest, gpu);
            moment(1, vec![cpu, total, gpu])
        };
        survived.take(&busy(99.0, 20.0), 10.0);
        survived.take(&busy(99.0, 95.0), 2.0);
        survived.take(&moment(3, vec![]), 2.0);
        let expected = Survived {
            total_watts: 490.0,
            jump_watts: 0.0,
            busy_together_s: 2.0,
            watched_s: 14.0,
        };
        assert_eq!(survived, expected);
    }
}
