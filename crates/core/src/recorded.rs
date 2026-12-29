//! What the history keeps, and how it travels to its file and back (D-171).
//!
//! Every series is kept by the second, by the minute and by the quarter of
//! an hour ([`Level`]). A level is cut into blocks of time, each of which
//! holds all series of its time, packed. A block is open while it is filled;
//! when its time is over it is made into the next coarser level and closed.

use crate::bars::Bar;
use crate::entity;
use crate::identity::{ProcessKey, Series};
use crate::metric::Metric;
use crate::process_history::{RunFigures, RunInfo};

/// The metrics the charts of the machine and of its GPUs draw or summarize
/// (D-46, D-48, D-50, D-106, D-135, D-137, D-148, D-187): the only series the
/// history keeps beside the runs'.
pub const CHARTED_METRICS: [Metric; 31] = [
    Metric::CpuUtilizationTotal,
    Metric::MemoryUsed,
    Metric::MemoryPressureSomeAvg10,
    Metric::MemoryPressureFullAvg10,
    Metric::CpuTemperaturePackage,
    Metric::SocTemperature,
    Metric::HostPowerTotal,
    Metric::CpuPowerPackage,
    Metric::GpuUtilizationCompute,
    Metric::GpuUtilizationMemoryBusy,
    Metric::GpuMemoryFbUsed,
    Metric::GpuMemoryProcessAllocated,
    Metric::GpuTemperature,
    Metric::GpuFanSpeed,
    Metric::GpuPowerDraw,
    Metric::DiskTemperature,
    Metric::DiskReadBps,
    Metric::DiskWriteBps,
    Metric::NetRxBps,
    Metric::NetTxBps,
    Metric::MemoryKernel,
    Metric::MemoryDevices,
    Metric::MemoryPrograms,
    Metric::MemoryShared,
    Metric::MemoryFiles,
    Metric::MemoryFree,
    Metric::CpuTemperatureCluster,
    Metric::BoardTemperature,
    Metric::BoardVoltage,
    Metric::FanSpeed,
    Metric::DiskBusy,
];

/// Whether the history keeps `series`: one of [`CHARTED_METRICS`], and of
/// the CPU only the whole, never each core.
#[must_use]
pub fn is_charted(series: &Series) -> bool {
    CHARTED_METRICS.contains(&series.metric)
        && (series.metric != Metric::CpuUtilizationTotal || series.entity.as_str() == entity::CPU)
}

/// How finely a time is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    Second,
    Minute,
    /// Every time zone is some quarters of an hour from UTC, so the bars of
    /// any local clock are made of them.
    Quarter,
}

impl Level {
    /// Finest first.
    pub const ALL: [Self; 3] = [Self::Second, Self::Minute, Self::Quarter];

    /// The seconds one sample covers.
    #[must_use]
    pub const fn step_s(self) -> i64 {
        match self {
            Self::Second => 1,
            Self::Minute => 60,
            Self::Quarter => 900,
        }
    }

    /// The samples of one block: a quarter of an hour, four hours, five
    /// days.
    #[must_use]
    pub const fn samples(self) -> usize {
        match self {
            Self::Second => 900,
            Self::Minute => 240,
            Self::Quarter => 480,
        }
    }

    #[must_use]
    pub const fn block_s(self) -> i64 {
        match self {
            Self::Second => 900,
            Self::Minute => 4 * 3_600,
            Self::Quarter => 5 * 86_400,
        }
    }

    /// The level its blocks are made into.
    #[must_use]
    pub const fn coarser(self) -> Option<Self> {
        match self {
            Self::Second => Some(Self::Minute),
            Self::Minute => Some(Self::Quarter),
            Self::Quarter => None,
        }
    }

    /// The coarsest one that bars of `step_s` seconds can be made of.
    #[must_use]
    pub const fn for_bars(step_s: i64) -> Self {
        if step_s < Self::Minute.step_s() {
            Self::Second
        } else if step_s < Self::Quarter.step_s() {
            Self::Minute
        } else {
            Self::Quarter
        }
    }
}

/// One block: everything a level knows of a stretch of time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlockId {
    pub level: Level,
    /// UTC seconds, a multiple of the level's [`Level::block_s`].
    pub start_s: i64,
}

impl BlockId {
    #[must_use]
    pub const fn holding(level: Level, utc_s: i64) -> Self {
        Self {
            level,
            start_s: utc_s - utc_s.rem_euclid(level.block_s()),
        }
    }

    #[must_use]
    pub const fn end_s(self) -> i64 {
        self.start_s + self.level.block_s()
    }

    /// The number the file knows it by; its time comes first.
    #[must_use]
    pub const fn code(self) -> i64 {
        self.start_s * 4 + self.level as i64
    }

    #[must_use]
    pub fn from_code(code: i64) -> Option<Self> {
        let level = usize::try_from(code.rem_euclid(4)).ok()?;
        let id = Self {
            level: *Level::ALL.get(level)?,
            start_s: code.div_euclid(4),
        };
        (id == Self::holding(id.level, id.start_s)).then_some(id)
    }
}

/// A block on its way to the file or back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBlock {
    pub id: BlockId,
    /// It is still being filled.
    pub is_open: bool,
    pub packed: Vec<u8>,
}

/// A series the blocks know by its number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSeries {
    pub number: u32,
    pub series: Series,
}

/// A run, and the number the blocks know its figures by.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredRun {
    pub number: u32,
    pub info: RunInfo,
    pub whole: RunFigures,
}

/// What the file holds, but for the closed blocks: those are read when a
/// chart needs them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Recorded {
    pub series: Vec<StoredSeries>,
    pub runs: Vec<StoredRun>,
    pub open: Vec<StoredBlock>,
    /// The closed blocks, and their bytes.
    pub closed: Vec<(BlockId, usize)>,
    /// The highest number a series or a run ever had.
    pub last_number: u32,
    /// What the files of an earlier version hold, the first time.
    pub earlier: Earlier,
}

/// The history as versions up to 2.7 kept it: bars of twelve sizes, the
/// latest 300 of each.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Earlier {
    pub series: Vec<(Series, Vec<EarlierBar>)>,
    pub runs: Vec<(RunInfo, Vec<EarlierBar>)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EarlierBar {
    /// UTC.
    pub start_s: i64,
    pub step_s: i64,
    /// Of a run, the place of its metric.
    pub part: u8,
    pub bar: Bar,
}

/// What changed since the file was written last.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Changes {
    pub series: Vec<StoredSeries>,
    pub runs: Vec<StoredRun>,
    pub blocks: Vec<StoredBlock>,
    pub gone: Gone,
    pub last_number: u32,
}

/// What the file is to forget.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Gone {
    pub series: Vec<u32>,
    pub runs: Vec<ProcessKey>,
    pub blocks: Vec<BlockId>,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A coarser block is made of whole finer ones.
    #[test]
    fn levels_nest() {
        for level in Level::ALL {
            let samples = i64::try_from(level.samples()).unwrap();
            assert_eq!(samples * level.step_s(), level.block_s());
            assert_eq!(86_400 * 5 % level.block_s(), 0);
            if let Some(coarser) = level.coarser() {
                assert_eq!(level.block_s() % coarser.step_s(), 0);
                assert_eq!(coarser.block_s() % level.block_s(), 0);
            }
        }
        assert_eq!(
            [1, 15, 60, 600, 900, 86_400].map(Level::for_bars),
            [
                Level::Second,
                Level::Second,
                Level::Minute,
                Level::Minute,
                Level::Quarter,
                Level::Quarter
            ]
        );
    }

    #[test]
    fn blocks_keep_their_number_and_their_time() {
        for level in Level::ALL {
            for utc_s in [-1, 0, 1_798_250_349] {
                let id = BlockId::holding(level, utc_s);
                assert!((id.start_s..id.end_s()).contains(&utc_s));
                assert_eq!(BlockId::from_code(id.code()), Some(id));
            }
        }
        assert_eq!(BlockId::from_code(3), None, "no such level");
        assert_eq!(BlockId::from_code(4), None, "no block begins there");
    }

    #[test]
    fn the_history_keeps_the_whole_cpu_and_no_core() {
        let kept = |metric, entity: &str| is_charted(&Series::new(metric, entity, "any"));
        assert!(kept(Metric::CpuUtilizationTotal, entity::CPU));
        assert!(!kept(Metric::CpuUtilizationTotal, "cpu.core.3"));
        assert!(kept(Metric::GpuPowerDraw, "gpu:GPU-1"));
        assert!(kept(Metric::MemoryPressureSomeAvg10, entity::MEMORY));
        assert!(!kept(Metric::MemoryPressureSomeAvg60, entity::MEMORY));
        assert!(kept(Metric::CpuTemperatureCluster, "cpu.package.0"));
        assert!(!kept(Metric::MemoryDirty, entity::MEMORY));
    }
}
