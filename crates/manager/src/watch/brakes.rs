//! The GPUs that heat or a signal of the hardware slows down (D-146,
//! D-176), so a job that runs slower for it is not found out days later.
//!
//! Such a brake comes and goes within seconds, and a short one is nobody's
//! concern: it is told of once it kept coming for [`LASTS_NS`], and until
//! none came for [`HOLD_NS`], so what is told does not flicker. The figures
//! beside it are the ones read with the last sign of it.

use std::collections::BTreeMap;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::entity::SCOPE_GPU;
use dgxtop_core::gpu_state::{HARDWARE_THERMAL_SLOWDOWN, POWER_BRAKE, THERMAL_SLOWDOWN, brakes};
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::snapshot::Snapshot;

const LASTS_NS: u64 = 10 * NANOS_PER_SECOND;
const HOLD_NS: u64 = 10 * NANOS_PER_SECOND;
/// The clock whose share of its maximum is told: the shader cores'.
const SHADER_CLOCK: &str = "sm";

/// A GPU that is slowed down.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Brake {
    pub(crate) gpu: EntityId,
    pub(crate) cause: BrakeCause,
    /// The shader clock and its maximum, MHz.
    pub(crate) clock_mhz: Option<(f64, f64)>,
    pub(crate) temperature_c: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BrakeCause {
    Heat,
    /// It asks the GPU to draw less.
    PowerSupply,
    /// The hardware protects itself and does not say from what.
    Protection,
}

impl BrakeCause {
    /// The one that explains the others in `bits`: heat, wherever there is
    /// any.
    const fn of(bits: u64) -> Self {
        if bits & (THERMAL_SLOWDOWN | HARDWARE_THERMAL_SLOWDOWN) != 0 {
            Self::Heat
        } else if bits & POWER_BRAKE != 0 {
            Self::PowerSupply
        } else {
            Self::Protection
        }
    }
}

#[derive(Debug, Default)]
pub(super) struct Brakes(BTreeMap<EntityId, Braking>);

#[derive(Debug)]
struct Braking {
    began_ns: u64,
    /// When the last sign of it came.
    seen_ns: u64,
    /// Every reason seen since it began.
    reasons: u64,
    last: Brake,
}

impl Brakes {
    pub(super) fn observe(&mut self, snapshot: &Snapshot, now_ns: u64) {
        self.0
            .retain(|_, braking| now_ns.saturating_sub(braking.seen_ns) <= HOLD_NS);
        for entry in snapshot.values.of(Metric::GpuThrottleReasons) {
            let bits = entry.current(now_ns).and_then(Scalar::whole);
            let reasons = brakes(bits.unwrap_or(0));
            if reasons == 0 {
                continue;
            }
            let gpu = &entry.series.entity;
            let earlier = self.0.get(gpu);
            let reasons = reasons | earlier.map_or(0, |braking| braking.reasons);
            let read = |metric, scope| {
                let entry = snapshot.values.get(metric, gpu.as_str(), scope)?;
                entry.level(now_ns).filter(|value| *value > 0.0)
            };
            let clock = read(Metric::GpuClockSm, SCOPE_GPU);
            let braking = Braking {
                began_ns: earlier.map_or(now_ns, |braking| braking.began_ns),
                seen_ns: now_ns,
                reasons,
                last: Brake {
                    gpu: gpu.clone(),
                    cause: BrakeCause::of(reasons),
                    clock_mhz: clock.zip(read(Metric::GpuClockMaximum, SHADER_CLOCK)),
                    temperature_c: read(Metric::GpuTemperature, SCOPE_GPU),
                },
            };
            self.0.insert(gpu.clone(), braking);
        }
    }

    pub(super) fn told(&self) -> Vec<Brake> {
        let lasting = |braking: &&Braking| braking.seen_ns - braking.began_ns >= LASTS_NS;
        let told = self.0.values().filter(lasting);
        told.map(|braking| braking.last.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::{counted, measured, put, snapshot};

    use super::*;

    const GPU: &str = "gpu:GPU-aaaa1111";

    /// Looks at one GPU second by second.
    #[derive(Default)]
    struct Watch {
        brakes: Brakes,
        now_s: u64,
    }

    impl Watch {
        /// What is told at the end of `seconds` with `reasons` at a clock of
        /// `mhz`.
        fn told(&mut self, seconds: u64, reasons: u64, mhz: f64) -> Option<Brake> {
            for _ in 0..seconds {
                self.now_s += 1;
                let now_ns = self.now_s * NANOS_PER_SECOND;
                let mut snapshot = snapshot();
                let bits = counted(reasons, now_ns);
                let metric = Metric::GpuThrottleReasons;
                put(&mut snapshot, metric, GPU, SCOPE_GPU, bits);
                for (metric, scope, value) in [
                    (Metric::GpuClockSm, SCOPE_GPU, mhz),
                    (Metric::GpuClockMaximum, SHADER_CLOCK, 3_000.0),
                    (Metric::GpuTemperature, SCOPE_GPU, 91.0),
                ] {
                    let value = measured(value, now_ns);
                    put(&mut snapshot, metric, GPU, scope, value);
                }
                self.brakes.observe(&snapshot, now_ns);
            }
            self.brakes.told().pop()
        }
    }

    #[test]
    fn heat_that_lasts_is_told_until_it_is_over() {
        let mut watch = Watch::default();
        assert_eq!(watch.told(9, 0x20, 1_500.0), None, "it may pass");
        let told = watch.told(2, 0x20 | 0x4, 1_400.0);
        let expected = Brake {
            gpu: GPU.into(),
            cause: BrakeCause::Heat,
            clock_mhz: Some((1_400.0, 3_000.0)),
            temperature_c: Some(91.0),
        };
        assert_eq!(told.as_ref(), Some(&expected));
        assert_eq!(watch.told(10, 0, 2_900.0), Some(expected), "held");
        assert_eq!(watch.told(1, 0, 2_900.0), None);
    }

    /// A card at work runs at its power cap or its voltage limit all day.
    #[test]
    fn a_usual_limit_is_not_told_of() {
        let mut watch = Watch::default();
        assert_eq!(watch.told(600, 0x4 | 0x200 | 0x400, 2_700.0), None);
        assert!(watch.told(60, 0x8, 600.0).is_some());
    }

    #[test]
    fn heat_explains_what_the_hardware_does_about_it() {
        for (reasons, cause) in [
            (0x8 | 0x40, BrakeCause::Heat),
            (0x8 | 0x80, BrakeCause::PowerSupply),
            (0x8, BrakeCause::Protection),
        ] {
            assert_eq!(BrakeCause::of(reasons), cause);
        }
    }
}
