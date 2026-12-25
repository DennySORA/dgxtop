//! The GPUs their driver slows down (D-146): what the banner of every view
//! says, so a job that runs slower for heat is not found out days later.
//!
//! A reason comes and goes within seconds. A GPU therefore stays listed for
//! [`HOLD_NS`] after its last such reading, with every reason seen
//! meanwhile, so the banner does not flicker. The figures beside it are the
//! ones read with the last slowdown.

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::entity::SCOPE_GPU;
use dgxtop_core::gpu_state::slowing_reasons;
use dgxtop_core::identity::EntityId;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::snapshot::Snapshot;

/// How long a GPU stays listed after its last slowed reading.
const HOLD_NS: u64 = 10 * NANOS_PER_SECOND;
/// The clock whose share of its maximum is told: the shader cores'.
const SHADER_CLOCK: &str = "sm";

/// A GPU its driver slows down, or did within the hold.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct GpuSlowdown {
    pub(crate) gpu: EntityId,
    /// The reasons that slow work down (`gpu_state::slowing_reasons`),
    /// every one seen during the hold.
    pub(crate) reasons: u64,
    /// The shader clock and its maximum, MHz.
    pub(crate) clock_mhz: Option<(f64, f64)>,
    /// The power limit in force and the highest one the board allows, W, so
    /// a power cap names the limit it runs at.
    pub(crate) power_limit_w: Option<f64>,
    pub(crate) power_limit_maximum_w: Option<f64>,
    pub(crate) temperature_c: Option<f64>,
}

/// The GPUs slowed down now or within the hold, each with the time of its
/// last slowed reading.
#[derive(Debug, Default)]
pub(crate) struct GpuSlowdowns(Vec<(u64, GpuSlowdown)>);

impl GpuSlowdowns {
    /// Looks at what was read last.
    pub(crate) fn observe(&mut self, snapshot: &Snapshot, now_ns: u64) {
        self.0.retain(|(seen_ns, _)| now_ns - seen_ns <= HOLD_NS);
        for entry in snapshot.values.of(Metric::GpuThrottleReasons) {
            let gpu = &entry.series.entity;
            let level = |metric, scope| {
                let entry = snapshot.values.get(metric, gpu.as_str(), scope)?;
                entry.level(now_ns)
            };
            let read = |metric, scope| level(metric, scope).filter(|value| *value > 0.0);
            let bits = entry.current(now_ns).and_then(Scalar::whole);
            let busy = level(Metric::GpuUtilizationCompute, SCOPE_GPU);
            let slowing = slowing_reasons(bits.unwrap_or(0), busy);
            if slowing == 0 {
                continue;
            }
            let held = self.0.iter().position(|(_, held)| held.gpu == *gpu);
            let earlier = held.map_or(0, |place| self.0.remove(place).1.reasons);
            let clock = read(Metric::GpuClockSm, SCOPE_GPU);
            let slowdown = GpuSlowdown {
                gpu: gpu.clone(),
                reasons: earlier | slowing,
                clock_mhz: clock.zip(read(Metric::GpuClockMaximum, SHADER_CLOCK)),
                power_limit_w: read(Metric::GpuPowerLimit, SCOPE_GPU),
                power_limit_maximum_w: read(Metric::GpuPowerLimitMaximum, SCOPE_GPU),
                temperature_c: read(Metric::GpuTemperature, SCOPE_GPU),
            };
            self.0.push((now_ns, slowdown));
        }
    }

    /// The GPUs to tell of, by id.
    pub(crate) fn told(&self) -> Vec<GpuSlowdown> {
        let slowed = self.0.iter().map(|(_, slowdown)| slowdown.clone());
        let mut slowed: Vec<GpuSlowdown> = slowed.collect();
        slowed.sort_by(|one, other| one.gpu.cmp(&other.gpu));
        slowed
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::testing::{counted, measured, put, snapshot};

    use super::*;

    const GPU: &str = "gpu:GPU-aaaa1111";
    const SECOND: u64 = NANOS_PER_SECOND;

    /// Watches one GPU second by second.
    #[derive(Default)]
    struct Watch(GpuSlowdowns);

    impl Watch {
        /// What is told once `(metric, scope, value)` was read at `second`.
        fn told(
            &mut self,
            second: u64,
            reasons: u64,
            read: &[(Metric, &str, f64)],
        ) -> Vec<GpuSlowdown> {
            let now_ns = second * SECOND;
            let mut snapshot = snapshot();
            let bits = counted(reasons, now_ns);
            put(
                &mut snapshot,
                Metric::GpuThrottleReasons,
                GPU,
                SCOPE_GPU,
                bits,
            );
            for (metric, scope, value) in read {
                put(
                    &mut snapshot,
                    *metric,
                    GPU,
                    *scope,
                    measured(*value, now_ns),
                );
            }
            self.0.observe(&snapshot, now_ns);
            self.0.told()
        }
    }

    const fn clocks(mhz: f64) -> [(Metric, &'static str, f64); 2] {
        [
            (Metric::GpuClockSm, SCOPE_GPU, mhz),
            (Metric::GpuClockMaximum, SHADER_CLOCK, 3000.0),
        ]
    }

    #[test]
    fn a_slowed_gpu_is_told_of_with_its_clock() {
        let mut watch = Watch::default();
        // Idle, and clocks someone set: no slowdown.
        assert_eq!(watch.told(1, 0x1 | 0x2, &clocks(2900.0)), []);
        let told = watch.told(3, 0x20 | 0x1, &clocks(1500.0));
        assert_eq!(told.len(), 1);
        assert_eq!(told[0].gpu.as_str(), GPU);
        assert_eq!(told[0].reasons, 0x20, "what slows work down only");
        assert_eq!(told[0].clock_mhz, Some((1500.0, 3000.0)));
        let told = Watch::default().told(1, 0x4, &[]);
        assert_eq!((told[0].reasons, told[0].clock_mhz), (0x4, None));
    }

    /// A limit the driver names on a GPU at rest (D-160) is no slowdown;
    /// once the GPU works the same reason counts.
    #[test]
    fn a_gpu_at_rest_is_not_told_of() {
        let mut watch = Watch::default();
        let busy = |percent| [(Metric::GpuUtilizationCompute, SCOPE_GPU, percent)];
        assert_eq!(watch.told(1, 0x400, &busy(0.0)), []);
        assert_eq!(watch.told(2, 0x400, &busy(96.0)).len(), 1);
    }

    #[test]
    fn a_slowdown_is_held_so_the_banner_does_not_flicker() {
        let mut watch = Watch::default();
        watch.told(1, 0x4, &clocks(2000.0));
        let quiet = watch.told(2, 0, &clocks(2900.0));
        assert_eq!(quiet[0].reasons, 0x4, "held");
        assert_eq!(quiet[0].clock_mhz, Some((2000.0, 3000.0)));
        let both = watch.told(6, 0x20, &clocks(1500.0));
        assert_eq!(both[0].reasons, 0x4 | 0x20);
        assert_eq!(both[0].clock_mhz, Some((1500.0, 3000.0)));
        assert_eq!(watch.told(16, 0, &[]).len(), 1);
        assert_eq!(watch.told(17, 0, &[]), []);
        let anew = watch.told(40, 0x20, &[]);
        assert_eq!(anew[0].reasons, 0x20, "the old reasons are not carried");
    }
}
