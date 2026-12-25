//! What the chip counts by itself: how busy each kind of its units was, and
//! what went over its bus.
//!
//! The driver tells the means over the time since it was asked before. Added
//! up, with their number beside them, they are counters like the kernel's,
//! and are compared like them: the first reading tells nothing, a second one
//! follows soon, and one from before a pause is too old.

use dgxtop_core::metric::{Metric, Unit};
use dgxtop_core::reading::{Missing, Readings, Sample};

/// In the order of the driver's answer, each with the last part of its
/// source's id.
pub(super) const VALUES: [(&str, Metric); 13] = [
    ("activity.graphics", Metric::GpuActivityGraphics),
    ("activity.sm", Metric::GpuActivitySm),
    ("activity.sm_occupancy", Metric::GpuActivitySmOccupancy),
    ("activity.tensor", Metric::GpuActivityTensor),
    ("activity.fp64", Metric::GpuActivityFp64),
    ("activity.fp32", Metric::GpuActivityFp32),
    ("activity.fp16", Metric::GpuActivityFp16),
    ("activity.integer", Metric::GpuActivityInteger),
    ("activity.memory", Metric::GpuActivityMemory),
    ("pcie.tx", Metric::GpuPcieTx),
    ("pcie.rx", Metric::GpuPcieRx),
    ("jpeg.utilization", Metric::GpuJpegUtilization),
    (
        "optical_flow.utilization",
        Metric::GpuOpticalFlowUtilization,
    ),
];

/// A mean in percent or, of the bus, in MiB in a second.
pub(super) type Mean = Result<f64, Missing>;
pub(super) type Means = [Mean; VALUES.len()];

const BYTES_PER_MEBIBYTE: f64 = 1_048_576.0;
/// A sum has whole numbers only: this many parts are 1 %.
const PARTS_PER_PERCENT: f64 = 1e6;
const PARTS_OF_ALL: u64 = 100_000_000;

/// The means so far of one value.
#[derive(Debug, Clone, Copy, Default)]
struct Sum {
    part: u64,
    whole: u64,
}

/// The counters of one GPU.
#[derive(Debug)]
pub(super) struct Activity {
    /// The place of the first value; the others follow.
    place: u32,
    sums: [Sum; VALUES.len()],
}

impl Sum {
    fn add(&mut self, metric: Metric, mean: f64) -> Result<(), Missing> {
        if !mean.is_finite() || mean < 0.0 {
            return Err(Missing::Invalid);
        }
        let (part, whole) = if metric.unit() == Unit::Percent {
            (mean * PARTS_PER_PERCENT, PARTS_OF_ALL)
        } else {
            (mean * BYTES_PER_MEBIBYTE, 1)
        };
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is not negative, and what is too large becomes the largest"
        )]
        let part = part.round() as u64;
        // Past the end it is a counter that began anew.
        self.part = self.part.wrapping_add(part);
        self.whole = self.whole.wrapping_add(whole);
        Ok(())
    }
}

impl Activity {
    pub(super) fn at(place: u32) -> Self {
        Self {
            place,
            sums: [Sum::default(); VALUES.len()],
        }
    }

    /// Adds `means`: none where the driver had nothing to compare with.
    pub(super) fn tell(&mut self, means: Result<Option<Means>, Missing>, readings: &mut Readings) {
        let means = match means {
            Ok(Some(means)) => means.map(|mean| mean.map(Some)),
            Ok(None) => [Ok(None); VALUES.len()],
            Err(why) => [Err(why); VALUES.len()],
        };
        let values = (self.place..).zip(VALUES).zip(&mut self.sums);
        for (((place, (_, metric)), sum), mean) in values.zip(means) {
            let added = mean.and_then(|mean| mean.map_or(Ok(()), |mean| sum.add(metric, mean)));
            let Sum { part, whole } = *sum;
            readings.tell(place, added.map(|()| Sample::Share { part, whole }));
        }
    }
}
