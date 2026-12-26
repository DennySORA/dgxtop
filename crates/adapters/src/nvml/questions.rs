//! What each GPU is asked: the calls to the driver, and the metrics their
//! values are of.

use dgxtop_core::entity::{
    SCOPE_ERROR_CORRECTABLE, SCOPE_ERROR_FATAL, SCOPE_ERROR_NON_FATAL, SCOPE_GPU,
    SCOPE_LINK_GENERATION, SCOPE_LINK_WIDTH, SCOPE_MAX_OPERATING, SCOPE_SHUTDOWN, SCOPE_SLOWDOWN,
    SCOPE_TARGET, SCOPE_THROTTLE_BOARD_LIMIT, SCOPE_THROTTLE_HARDWARE_THERMAL,
    SCOPE_THROTTLE_POWER, SCOPE_THROTTLE_POWER_BRAKE, SCOPE_THROTTLE_RELIABILITY,
    SCOPE_THROTTLE_SYNC_BOOST, SCOPE_THROTTLE_THERMAL,
};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::{Answer, Missing, ReadGroup};

use super::driver::Call;

/// One call and what it answers.
#[derive(Debug, Clone, Copy)]
pub(super) struct Question {
    pub(super) call: Call,
    pub(super) group: ReadGroup,
    /// Only an administrator changes it, and most drivers take milliseconds
    /// to tell it.
    pub(super) is_fixed: bool,
    /// In the order of the driver's answer.
    pub(super) values: &'static [Value],
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Value {
    /// The last part of its source's id.
    pub(super) channel: &'static str,
    pub(super) metric: Metric,
    pub(super) scope: &'static str,
    unit: Unit,
}

#[derive(Debug, Clone, Copy)]
enum Unit {
    /// The metric's own.
    Same,
    /// So many of them make one of the metric's.
    Parts(f64),
    /// The driver's documentation says "KB" and not whether that is 1,000 or
    /// 1,024 bytes.
    Unknown,
}

impl Value {
    const fn of(channel: &'static str, metric: Metric) -> Self {
        Self {
            channel,
            metric,
            scope: SCOPE_GPU,
            unit: Unit::Same,
        }
    }

    const fn scope(mut self, scope: &'static str) -> Self {
        self.scope = scope;
        self
    }

    const fn unit(mut self, unit: Unit) -> Self {
        self.unit = unit;
        self
    }

    /// The driver's value in the unit of the metric.
    pub(super) fn level(&self, raw: u64) -> Answer {
        match self.unit {
            Unit::Same => Ok(Scalar::Whole(raw)),
            Unit::Parts(parts) => Ok(Scalar::Real(raw.to_f64_lossy() / parts)),
            Unit::Unknown => Err(Missing::UnitUnverified),
        }
    }
}

const THOUSANDTHS: Unit = Unit::Parts(1e3);
const MILLIONTHS: Unit = Unit::Parts(1e6);

const fn ask(group: ReadGroup, call: Call, values: &'static [Value]) -> Question {
    Question {
        call,
        group,
        is_fixed: false,
        values,
    }
}

const fn ask_once(call: Call, values: &'static [Value]) -> Question {
    Question {
        is_fixed: true,
        ..ask(ReadGroup::GpuHealth, call, values)
    }
}

/// The speed of one of the GPU's fans, in percent and in turns a minute.
pub(super) const fn of_fan(number: u32) -> [Question; 2] {
    const SPEED: &[Value] = &[Value::of("fan", Metric::GpuFanSpeed)];
    const TURNS: &[Value] = &[Value::of("fan.rpm", Metric::GpuFanRpm)];
    [
        ask(ReadGroup::GpuFans, Call::Fan(number), SPEED),
        ask(ReadGroup::GpuRpm, Call::FanTurns(number), TURNS),
    ]
}

/// Asked of every GPU.
pub(super) const QUESTIONS: &[Question] = &[
    ask(
        ReadGroup::Gpu,
        Call::Utilization,
        &[
            Value::of("utilization.compute", Metric::GpuUtilizationCompute),
            Value::of("utilization.memory_busy", Metric::GpuUtilizationMemoryBusy),
        ],
    ),
    ask(
        ReadGroup::Gpu,
        Call::Temperature,
        &[Value::of("temperature", Metric::GpuTemperature)],
    ),
    ask(
        ReadGroup::Gpu,
        Call::Power,
        &[
            Value::of("power.draw", Metric::GpuPowerDraw).unit(THOUSANDTHS),
            Value::of("power.instant", Metric::GpuPowerInstant).unit(THOUSANDTHS),
        ],
    ),
    ask(
        ReadGroup::Gpu,
        Call::PowerSamples,
        &[
            Value::of("power.peak", Metric::GpuPowerPeak).unit(THOUSANDTHS),
            Value::of("power.jump", Metric::GpuPowerJump).unit(THOUSANDTHS),
        ],
    ),
    ask(
        ReadGroup::Gpu,
        Call::PerformanceState,
        &[Value::of("performance_state", Metric::GpuPerformanceState)],
    ),
    ask(
        ReadGroup::Gpu,
        Call::ThrottleReasons,
        &[Value::of("throttle_reasons", Metric::GpuThrottleReasons)],
    ),
    ask(
        ReadGroup::Gpu,
        Call::Clocks,
        &[
            Value::of("clock.graphics", Metric::GpuClockGraphics),
            Value::of("clock.memory", Metric::GpuClockMemory),
            Value::of("clock.sm", Metric::GpuClockSm),
            Value::of("clock.video", Metric::GpuClockVideo),
        ],
    ),
    ask(
        ReadGroup::Gpu,
        Call::Memory,
        &[
            Value::of("memory.framebuffer.used", Metric::GpuMemoryFbUsed),
            Value::of("memory.framebuffer.free", Metric::GpuMemoryFbFree),
            Value::of("memory.framebuffer.total", Metric::GpuMemoryFbTotal),
            Value::of("memory.framebuffer.reserved", Metric::GpuMemoryFbReserved),
        ],
    ),
    ask(
        ReadGroup::Gpu,
        Call::Encoder,
        &[Value::of(
            "encoder.utilization",
            Metric::GpuEncoderUtilization,
        )],
    ),
    ask(
        ReadGroup::Gpu,
        Call::Decoder,
        &[Value::of(
            "decoder.utilization",
            Metric::GpuDecoderUtilization,
        )],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::PowerLimits,
        &[
            Value::of("power.limit", Metric::GpuPowerLimit).unit(THOUSANDTHS),
            Value::of("power.limit.default", Metric::GpuPowerLimitDefault).unit(THOUSANDTHS),
            Value::of("power.limit.minimum", Metric::GpuPowerLimitMinimum).unit(THOUSANDTHS),
            Value::of("power.limit.maximum", Metric::GpuPowerLimitMaximum).unit(THOUSANDTHS),
            Value::of("power.limit.requested", Metric::GpuPowerLimitRequested).unit(THOUSANDTHS),
        ],
    ),
    ask_once(
        Call::MaximumClocks,
        &[
            Value::of("clock.maximum.graphics", Metric::GpuClockMaximum).scope("graphics"),
            Value::of("clock.maximum.memory", Metric::GpuClockMaximum).scope("memory"),
            Value::of("clock.maximum.sm", Metric::GpuClockMaximum).scope("sm"),
            Value::of("clock.maximum.video", Metric::GpuClockMaximum).scope("video"),
        ],
    ),
    ask_once(
        Call::Thresholds,
        &[
            Value::of(
                "temperature.threshold.slowdown",
                Metric::GpuTemperatureThreshold,
            )
            .scope(SCOPE_SLOWDOWN),
            Value::of(
                "temperature.threshold.shutdown",
                Metric::GpuTemperatureThreshold,
            )
            .scope(SCOPE_SHUTDOWN),
            Value::of(
                "temperature.threshold.max_operating",
                Metric::GpuTemperatureThreshold,
            )
            .scope(SCOPE_MAX_OPERATING),
            Value::of(
                "temperature.threshold.target",
                Metric::GpuTemperatureThreshold,
            )
            .scope(SCOPE_TARGET),
        ],
    ),
    ask_once(Call::Cores, &[Value::of("cores", Metric::GpuCores)]),
    ask_once(
        Call::BusWidth,
        &[Value::of("memory.bus_width", Metric::GpuMemoryBusWidth)],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::PcieLink,
        &[
            Value::of("pcie.link.generation", Metric::GpuPcieLinkGeneration),
            Value::of("pcie.link.width", Metric::GpuPcieLinkWidth),
            Value::of("pcie.link.maximum.generation", Metric::GpuPcieLinkMaximum)
                .scope(SCOPE_LINK_GENERATION),
            Value::of("pcie.link.maximum.width", Metric::GpuPcieLinkMaximum)
                .scope(SCOPE_LINK_WIDTH),
        ],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::Bar1,
        &[
            Value::of("memory.bar1.total", Metric::GpuMemoryBar1Total),
            Value::of("memory.bar1.used", Metric::GpuMemoryBar1Used),
        ],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::EncoderSessions,
        &[
            Value::of("encoder.sessions", Metric::GpuEncoderSessions),
            Value::of("encoder.fps", Metric::GpuEncoderFps),
            Value::of("encoder.latency", Metric::GpuEncoderLatency).unit(THOUSANDTHS),
        ],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::EccErrors,
        &[
            Value::of("ecc.corrected.volatile", Metric::GpuEccCorrected).scope("volatile"),
            Value::of("ecc.corrected.aggregate", Metric::GpuEccCorrected).scope("aggregate"),
            Value::of("ecc.uncorrected.volatile", Metric::GpuEccUncorrected).scope("volatile"),
            Value::of("ecc.uncorrected.aggregate", Metric::GpuEccUncorrected).scope("aggregate"),
        ],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::RetiredPages,
        &[
            Value::of("retired_pages.single", Metric::GpuRetiredPagesSingle),
            Value::of("retired_pages.double", Metric::GpuRetiredPagesDouble),
        ],
    ),
    ask(
        ReadGroup::GpuHealth,
        Call::Nvlinks,
        &[Value::of("nvlink.active", Metric::GpuNvlinkActive)],
    ),
    ask(
        ReadGroup::GpuCounters,
        Call::Counters,
        &[
            Value::of("energy.total", Metric::GpuEnergyTotal).unit(THOUSANDTHS),
            Value::of("throttle.time.power", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_POWER)
                .unit(MILLIONTHS),
            Value::of("throttle.time.thermal", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_THERMAL)
                .unit(MILLIONTHS),
            Value::of("throttle.time.sync_boost", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_SYNC_BOOST)
                .unit(MILLIONTHS),
            Value::of("throttle.time.board_limit", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_BOARD_LIMIT)
                .unit(MILLIONTHS),
            Value::of("throttle.time.reliability", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_RELIABILITY)
                .unit(MILLIONTHS),
            Value::of("throttle.time.hardware_thermal", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_HARDWARE_THERMAL)
                .unit(MILLIONTHS),
            Value::of("throttle.time.power_brake", Metric::GpuThrottleTime)
                .scope(SCOPE_THROTTLE_POWER_BRAKE)
                .unit(MILLIONTHS),
            Value::of("pcie.replays", Metric::GpuPcieReplays),
            Value::of("pcie.recoveries", Metric::GpuPcieRecoveries),
            Value::of("pcie.errors.correctable", Metric::GpuPcieErrors)
                .scope(SCOPE_ERROR_CORRECTABLE),
            Value::of("pcie.errors.non_fatal", Metric::GpuPcieErrors).scope(SCOPE_ERROR_NON_FATAL),
            Value::of("pcie.errors.fatal", Metric::GpuPcieErrors).scope(SCOPE_ERROR_FATAL),
        ],
    ),
    ask(
        ReadGroup::Pcie,
        Call::PcieThroughput,
        &[
            Value::of("pcie.tx", Metric::GpuPcieTx).unit(Unit::Unknown),
            Value::of("pcie.rx", Metric::GpuPcieRx).unit(Unit::Unknown),
            Value::of("pcie.tx.driver", Metric::GpuPcieTxDriver),
            Value::of("pcie.rx.driver", Metric::GpuPcieRxDriver),
        ],
    ),
];
