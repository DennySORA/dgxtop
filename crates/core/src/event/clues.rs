//! Which part may be to blame when the machine stopped, or the kernel or a
//! driver did not get on (D-177, D-181): what was seen before and after it,
//! and for which part each of that speaks.
//!
//! It is a reading of traces and no proof. Each clue says what it rests on,
//! so a person or a program can judge it again.

use serde::{Deserialize, Serialize};

use super::evidence::Evidence;
use super::figures::{BUSY_WORDS, Record, Survived, is_row_busy_together};
use super::timeline::INCIDENT_MS;
use super::trace::Trace;
use super::{Event, EventKind, FullMemory, Logged, span_words, times_words};
use crate::metric::Metric;
use crate::num::ToF64Lossy;

const DAY_MS: i64 = 86_400_000;
/// Errors of the hardware longer ago say little about now.
const RECENT_MS: i64 = 60 * DAY_MS;
/// The part of the record that led to the stop.
pub(super) const END_MS: i64 = 30_000;
/// A jump that a power supply notices.
pub(super) const LARGE_JUMP_W: f64 = 80.0;
/// Below this the machine did next to nothing.
const LOW_LOAD_W: f64 = 120.0;
/// So close to the most it ever stood, it was at its limit.
const NEAR_THE_MOST: f64 = 0.9;
/// Hours that must have been watched before "never so much" means anything.
const LONG_ENOUGH_S: f64 = 3_600.0;
/// ATX allows 5 %; a rail that sinks this far under a load is weak.
const SAG: f64 = 0.03;
const ALLOWED: f64 = 0.05;
pub(super) const HOT_CPU_C: f64 = 98.0;
pub(super) const HOT_GPU_C: f64 = 90.0;
/// So many programs that crash in the days before are no coincidence.
const MANY_PROGRAMS: usize = 4;
/// Who comes second is named from this part of the first one's sum on, and
/// where no more than so many share that place.
const FAR_BEHIND: i32 = 3;
const MOST_SECOND: usize = 2;
/// What a drive's counter says after a stop.
const POWER_WENT: &str = "the drives count a power loss without warning: the power did go away";
const POWER_STAYED: &str =
    "the drives count no power loss: it froze or was reset while the power stayed";
const POWER_CUT_BY_HAND: &str =
    "the drives count a power loss without warning, as a forced restart makes one";
/// The kernel's modules that work with drives.
const DRIVE_MODULES: [&str; 8] = [
    "nvme",
    "nvme_core",
    "ahci",
    "libata",
    "sd_mod",
    "scsi_mod",
    "usb_storage",
    "uas",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Part {
    PowerSupply,
    WallPower,
    Mainboard,
    Cpu,
    Memory,
    Gpu,
    Drive,
    Cooling,
    Software,
}

impl Part {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::PowerSupply => "power supply",
            Self::WallPower => "wall power",
            Self::Mainboard => "mainboard",
            Self::Cpu => "CPU",
            Self::Memory => "memory",
            Self::Gpu => "GPU",
            Self::Drive => "drive",
            Self::Cooling => "cooling",
            Self::Software => "software",
        }
    }
}

/// Something that was seen, and how much it speaks for or against parts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Clue {
    pub seen: String,
    /// More than 0 speaks for the part, less against it.
    pub weighs: Vec<(Part, i8)>,
}

impl Clue {
    fn new(seen: impl Into<String>, weighs: &[(Part, i8)]) -> Self {
        Self {
            seen: seen.into(),
            weighs: weighs.to_vec(),
        }
    }
}

/// What is known around a sudden stop.
#[derive(Debug, Clone, Copy)]
pub struct Traces<'a> {
    pub at_ms: i64,
    /// The last minutes, where dgxtop watched.
    pub record: Option<&'a Record>,
    pub survived: Survived,
    /// How many more unsafe power losses the drives count than before it;
    /// `None` where they cannot be asked.
    pub power_losses: Option<u64>,
    /// What the kernel wrote in its last minutes that tells of trouble.
    pub last_trouble: Option<EventKind>,
    /// The standstill or crash that it ended.
    pub incident: Option<&'a Logged>,
    /// Everything known from before.
    pub events: &'a [Logged],
}

/// What is known around a standstill, a crash or an error of a driver.
#[derive(Debug, Clone, Copy)]
pub struct Scene<'a> {
    pub kind: EventKind,
    pub event: &'a Event,
    /// Everything known from before.
    pub events: &'a [Logged],
    pub evidence: Evidence<'a>,
}

/// The parts the clues speak for, the most suspect first.
#[must_use]
pub fn suspects(clues: &[Clue]) -> Vec<(Part, i32)> {
    let mut sums = std::collections::BTreeMap::<Part, i32>::new();
    for (part, weight) in clues.iter().flat_map(|clue| &clue.weighs) {
        *sums.entry(*part).or_default() += i32::from(*weight);
    }
    let mut suspects: Vec<_> = sums.into_iter().filter(|(_, sum)| *sum > 0).collect();
    suspects.sort_by_key(|(part, sum)| (std::cmp::Reverse(*sum), *part));
    suspects
}

/// `power supply, then mainboard or wall power`. Whoever comes second is left
/// out where that says nothing: far behind the first, or one of many.
#[must_use]
pub fn verdict(clues: &[Clue]) -> Option<String> {
    let suspects = suspects(clues);
    let (_, most) = *suspects.first()?;
    let with = |wanted: i32| -> Vec<&str> {
        let parts = suspects.iter().filter(|(_, sum)| *sum == wanted);
        parts.map(|(part, _)| part.words()).collect()
    };
    let first = with(most).join(" or ");
    let mut others = suspects.iter().map(|(_, sum)| *sum);
    let second = others.find(|sum| *sum < most && *sum * FAR_BEHIND >= most);
    let second = second.map(with).filter(|parts| parts.len() <= MOST_SECOND);
    Some(match second {
        Some(second) => format!("{first}, then {}", second.join(" or ")),
        None => first,
    })
}

/// What speaks for one part or another after a sudden stop.
#[must_use]
pub fn of_a_sudden_stop(traces: &Traces<'_>) -> Vec<Clue> {
    let first = traces.incident.map_or_else(
        || of_the_log(traces.last_trouble),
        |incident| of_the_incident(incident, traces.at_ms),
    );
    let mut clues = vec![first];
    let is_cut_by_hand = traces.incident.is_some();
    clues.extend(
        traces
            .power_losses
            .map(|losses| of_the_drives(losses, is_cut_by_hand)),
    );
    if let Some(record) = traces.record {
        clues.extend(of_the_load(record, &traces.survived, traces.at_ms));
        clues.extend(of_the_voltages(record));
        clues.extend(of_the_heat(record));
    } else {
        clues.push(Clue::new(
            "dgxtop did not run, so the load and the voltages before it are not known",
            &[],
        ));
    }
    clues.extend(of_the_past(traces));
    clues
}

fn of_the_log(trouble: Option<EventKind>) -> Clue {
    use Part::{Cooling, Cpu, Drive, Gpu, Mainboard, Memory, PowerSupply, Software, WallPower};
    let Some(kind) = trouble else {
        let weighs = [(PowerSupply, 2), (WallPower, 1), (Mainboard, 1)];
        let seen = "the kernel wrote nothing before it, as when the power goes or a reset comes";
        return Clue::new(seen, &weighs);
    };
    let weighs: &[(Part, i8)] = match kind {
        EventKind::CpuError => &[(Cpu, 5), (PowerSupply, 1)],
        EventKind::MemoryError => &[(Memory, 6)],
        EventKind::GpuFailure => &[(Gpu, 4), (PowerSupply, 2)],
        EventKind::DriveError | EventKind::FileSystemError => &[(Drive, 4)],
        EventKind::PcieError => &[(Mainboard, 2), (Gpu, 2)],
        EventKind::CpuHeat => &[(Cooling, 4)],
        EventKind::OutOfMemory => &[(Software, 4)],
        EventKind::VoltageOff => &[(PowerSupply, 5)],
        _ => &[(Software, 3), (Cpu, 1), (Memory, 1)],
    };
    let seen = format!("in its last minutes the system reported: {}", kind.title());
    Clue::new(seen, weighs)
}

/// What the drives counted new according to `clues` that were written down
/// before; `None` where they were not asked.
#[must_use]
pub fn power_losses_of(clues: &[Clue]) -> Option<u64> {
    let is_seen = |words: &str| clues.iter().any(|clue| clue.seen == words);
    if is_seen(POWER_WENT) || is_seen(POWER_CUT_BY_HAND) {
        Some(1)
    } else {
        is_seen(POWER_STAYED).then_some(0)
    }
}

/// A machine that stands still is restarted by its button: what led to the
/// standstill led to the stop.
fn of_the_incident(incident: &Logged, at_ms: i64) -> Clue {
    let event = &incident.event;
    let since = span_words((at_ms - event.at_ms) / 1_000);
    let seen = match incident.kind {
        EventKind::KernelCrash => format!("the kernel crashed {since} before: {}", event.summary),
        _ => format!("it stood still for {since} before: {}", event.summary),
    };
    let part = suspects(&event.clues).first().map(|(part, _)| *part);
    Clue::new(seen, &[(part.unwrap_or(Part::Software), 6)])
}

fn of_the_drives(losses: u64, is_cut_by_hand: bool) -> Clue {
    use Part::{Cpu, Mainboard, Memory, PowerSupply, Software, WallPower};
    if losses > 0 && is_cut_by_hand {
        return Clue::new(POWER_CUT_BY_HAND, &[]);
    }
    if losses > 0 {
        return Clue::new(
            POWER_WENT,
            &[(PowerSupply, 3), (WallPower, 2), (Mainboard, 1)],
        );
    }
    Clue::new(
        POWER_STAYED,
        &[
            (Cpu, 2),
            (Memory, 2),
            (Mainboard, 1),
            (Software, 1),
            (PowerSupply, -2),
            (WallPower, -3),
        ],
    )
}

fn of_the_load(record: &Record, survived: &Survived, at_ms: i64) -> Vec<Clue> {
    use Part::{Cpu, Gpu, Mainboard, PowerSupply, WallPower};
    let highest = |metric, from_ms: i64| {
        let series = record.series(metric);
        let values = series.flat_map(|(_, values)| values);
        let values = values.filter(|(at_ms, _)| *at_ms >= from_ms);
        values.map(|(_, value)| value).reduce(f64::max)
    };
    let last_ms = record.rows.last().map_or(at_ms, |(at_ms, _)| *at_ms);
    let end = last_ms - END_MS;
    let mut clues = Vec::new();
    let is_known = survived.watched_s >= LONG_ENOUGH_S;
    if let Some(watts) = highest(Metric::HostPowerTotal, end) {
        let before = survived.total_watts;
        if watts < LOW_LOAD_W {
            let seen = format!("CPU and GPUs drew only {watts:.0} W at the end");
            clues.push(Clue::new(
                seen,
                &[(WallPower, 1), (Mainboard, 1), (PowerSupply, -1)],
            ));
        } else if is_known && watts >= before * NEAR_THE_MOST {
            let seen = format!(
                "CPU and GPUs drew {watts:.0} W at the end, close to or above the most it stood before ({before:.0} W)"
            );
            clues.push(Clue::new(seen, &[(PowerSupply, 3), (Mainboard, 1)]));
        } else {
            let seen = format!("CPU and GPUs drew up to {watts:.0} W at the end");
            let more = is_known.then(|| format!("; it stood {before:.0} W before"));
            clues.push(Clue::new(seen + &more.unwrap_or_default(), &[]));
        }
    }
    let jump = highest(Metric::GpuPowerJump, end).filter(|watts| *watts >= LARGE_JUMP_W);
    if let Some(watts) = jump {
        let seen = format!("a GPU's power jumped by {watts:.0} W within 0.1 s at the end");
        clues.push(Clue::new(seen, &[(PowerSupply, 2), (Gpu, 1)]));
    }
    let rows = record.rows.iter().filter(|(at_ms, _)| *at_ms >= end);
    if rows
        .clone()
        .any(|(_, row)| is_row_busy_together(record, row))
    {
        let hours = survived.busy_together_s / 3_600.0;
        let seen = format!("{BUSY_WORDS} at the end; it stood that for {hours:.1} h before");
        clues.push(Clue::new(
            seen,
            &[(PowerSupply, 1), (Mainboard, 1), (Cpu, 1)],
        ));
    }
    clues
}

fn of_the_voltages(record: &Record) -> Vec<Clue> {
    use Part::{Mainboard, PowerSupply, WallPower};
    let mut clues = Vec::new();
    let mut is_watched = false;
    for (column, values) in record.series(Metric::BoardVoltage) {
        let Some(nominal) = nominal_volts(&column.part) else {
            continue;
        };
        is_watched = true;
        let (low, high) = values.iter().fold((f64::MAX, f64::MIN), |(low, high), it| {
            (low.min(it.1), high.max(it.1))
        });
        let part = &column.part;
        if low < nominal * (1.0 - ALLOWED) || high > nominal * (1.0 + ALLOWED) {
            let seen = format!("{part} was between {low:.2} and {high:.2} V, more than 5 % off");
            clues.push(Clue::new(seen, &[(PowerSupply, 5), (Mainboard, 1)]));
        } else if high - low > nominal * SAG {
            let seen = format!("{part} sank from {high:.2} to {low:.2} V");
            clues.push(Clue::new(seen, &[(PowerSupply, 3), (WallPower, 1)]));
        }
    }
    if is_watched && clues.is_empty() {
        let seen = "the measured voltages held, but a dip between sensor updates can be missed";
        clues.push(Clue::new(seen, &[]));
    }
    // The lowest and the highest of a rail tell the same.
    clues.dedup();
    clues
}

/// The volts a rail such as `+12 V` is meant to have.
#[must_use]
pub fn nominal_volts(rail: &str) -> Option<f64> {
    rail.strip_prefix('+')?.strip_suffix(" V")?.parse().ok()
}

/// Whether a rail left what the ATX standard allows.
#[must_use]
pub fn is_off(rail: &str, volts: f64) -> bool {
    nominal_volts(rail).is_some_and(|nominal| (volts - nominal).abs() > nominal * ALLOWED)
}

fn of_the_heat(record: &Record) -> Option<Clue> {
    use Part::{Cooling, Cpu, Gpu};
    let hottest = |metric| {
        let series = record.series(metric).flat_map(|(_, values)| values);
        series.map(|(_, celsius)| celsius).reduce(f64::max)
    };
    let cpu = hottest(Metric::CpuTemperaturePackage);
    let gpu = hottest(Metric::GpuTemperature);
    if let Some(celsius) = cpu.filter(|celsius| *celsius >= HOT_CPU_C) {
        let seen = format!("the CPU was at {celsius:.0} °C");
        return Some(Clue::new(seen, &[(Cooling, 4), (Cpu, 1)]));
    }
    if let Some(celsius) = gpu.filter(|celsius| *celsius >= HOT_GPU_C) {
        let seen = format!("a GPU was at {celsius:.0} °C");
        return Some(Clue::new(seen, &[(Cooling, 4), (Gpu, 1)]));
    }
    let degrees = [("CPU", cpu), ("GPU", gpu)]
        .into_iter()
        .filter_map(|(part, celsius)| Some(format!("{part} {:.0} °C", celsius?)));
    let degrees: Vec<_> = degrees.collect();
    (!degrees.is_empty()).then(|| {
        let seen = format!("it was not too warm: {}", degrees.join(", "));
        Clue::new(seen, &[(Cooling, -3)])
    })
}

/// What speaks for one part or another around a standstill, a crash or an
/// error of a driver, and what was different just before it.
#[must_use]
pub fn of_an_error(scene: &Scene<'_>) -> Vec<Clue> {
    let Scene {
        kind,
        event,
        events,
        evidence,
    } = *scene;
    let mut clues = Vec::new();
    if kind != EventKind::DriverError {
        clues.extend(event.trace.as_ref().map(of_the_place));
        clues.extend(of_the_driver(event.at_ms, events));
    }
    let each_time = event.gpu_memory_full.and_then(FullMemory::words);
    let memory = each_time.into_iter().chain(evidence.of_the_memory());
    clues.extend(memory.map(|said| {
        let weighs: &[(Part, i8)] = if said.is_sign {
            &[(Part::Software, 1)]
        } else {
            &[]
        };
        Clue::new(said.words, weighs)
    }));
    let told = evidence.newcomers().into_iter().chain(evidence.unusual());
    clues.extend(told.map(|seen| Clue::new(seen, &[])));
    if kind == EventKind::DriverError {
        return clues;
    }
    if let Some(record) = Record::of(evidence.minutes) {
        let voltages = of_the_voltages(&record).into_iter();
        clues.extend(voltages.filter(|clue| !clue.weighs.is_empty()));
        clues.extend(of_the_heat(&record));
    }
    clues.extend(of_the_same_place(event, events));
    let hardware = of_the_hardware_before(event.at_ms, events);
    if hardware.is_empty() {
        let seen = "no part of the hardware reported an error in the 60 days before";
        clues.push(Clue::new(seen, &[(Part::Software, 1)]));
    }
    clues.extend(hardware);
    clues
}

fn of_the_place(trace: &Trace) -> Clue {
    use Part::{Cpu, Drive, Memory, Software};
    let weighs: &[(Part, i8)] = match trace.module.as_str() {
        "" => &[(Software, 2), (Cpu, 1), (Memory, 1)],
        module if DRIVE_MODULES.contains(&module) => &[(Drive, 3), (Software, 2)],
        _ => &[(Software, 4)],
    };
    Clue::new(format!("the kernel names {}", trace.place()), weighs)
}

/// The driver's own errors are the first signs of its standstill.
fn of_the_driver(at_ms: i64, events: &[Logged]) -> Option<Clue> {
    let errors = events.iter().filter(|logged| {
        let event = &logged.event;
        logged.kind == EventKind::DriverError
            && event.at_ms <= at_ms
            && at_ms - event.last_ms <= INCIDENT_MS
    });
    let first_ms = errors.clone().map(|it| it.event.at_ms).min()?;
    let times: u64 = errors.map(|it| u64::from(it.event.times)).sum();
    let since = span_words((at_ms - first_ms) / 1_000);
    let times = times_words(times);
    let seen = format!("the GPU's driver reported errors {times}, the first {since} before");
    Some(Clue::new(seen, &[(Part::Software, 2)]))
}

fn of_the_same_place(event: &Event, events: &[Logged]) -> Option<Clue> {
    let place = |event: &Event| {
        let trace = event.trace.as_ref()?;
        (!trace.function.is_empty()).then(|| (trace.module.clone(), trace.function.clone()))
    };
    let here = place(event)?;
    let earlier = events.iter().filter(|it| {
        it.event.at_ms < event.at_ms
            && matches!(it.kind, EventKind::Lockup | EventKind::KernelCrash)
            && place(&it.event).as_ref() == Some(&here)
    });
    let times: u64 = earlier.map(|_| 1).sum();
    (times > 0).then(|| {
        let seen = format!(
            "it happened at the same place {} before",
            times_words(times)
        );
        Clue::new(seen, &[(Part::Software, 2)])
    })
}

fn recent(at_ms: i64, events: &[Logged]) -> impl Iterator<Item = &Logged> + Clone {
    let is_recent = move |logged: &&Logged| {
        let age_ms = at_ms - logged.event.at_ms;
        (1..=RECENT_MS).contains(&age_ms)
    };
    events.iter().filter(is_recent)
}

fn count<'a>(kind: EventKind, events: impl Iterator<Item = &'a Logged>) -> u64 {
    let of_kind = events.filter(|logged| logged.kind == kind);
    of_kind.map(|logged| u64::from(logged.event.times)).sum()
}

/// The errors that the parts themselves reported in the days before.
fn of_the_hardware_before(at_ms: i64, events: &[Logged]) -> Vec<Clue> {
    use Part::{Cpu, Drive, Gpu, Mainboard, Memory, PowerSupply};
    let past: [(EventKind, &[(Part, i8)]); 6] = [
        (EventKind::CpuError, &[(Cpu, 4)]),
        (EventKind::MemoryError, &[(Memory, 5)]),
        (EventKind::GpuFailure, &[(Gpu, 3), (PowerSupply, 1)]),
        (EventKind::PcieError, &[(Mainboard, 1), (Gpu, 1)]),
        (EventKind::DriveError, &[(Drive, 1)]),
        (EventKind::VoltageOff, &[(PowerSupply, 4)]),
    ];
    let mut clues = Vec::new();
    for (kind, weighs) in past {
        let times = count(kind, recent(at_ms, events));
        if times > 0 {
            let seen = format!("{} in the 60 days before: {times}", kind.title());
            clues.push(Clue::new(seen, weighs));
        }
    }
    clues
}

fn of_the_past(traces: &Traces<'_>) -> Vec<Clue> {
    use Part::{Cpu, Mainboard, Memory, PowerSupply};
    let recent = recent(traces.at_ms, traces.events);
    let mut clues = of_the_hardware_before(traces.at_ms, traces.events);
    let crashes = recent
        .clone()
        .filter(|it| it.kind == EventKind::ProgramCrash);
    let mut programs: Vec<&str> = crashes.map(|it| it.event.subject.as_str()).collect();
    programs.sort_unstable();
    programs.dedup();
    if programs.len() >= MANY_PROGRAMS {
        let seen = format!(
            "{} different programs crashed in the 30 days before",
            programs.len()
        );
        clues.push(Clue::new(seen, &[(Memory, 1), (Cpu, 1)]));
    }
    let stops = count(EventKind::SuddenStop, recent);
    if stops > 0 {
        let days = RECENT_MS.unsigned_abs().to_f64_lossy() / DAY_MS.unsigned_abs().to_f64_lossy();
        let seen = format!("it stopped like that {stops} times in the {days:.0} days before");
        clues.push(Clue::new(seen, &[(PowerSupply, 1), (Mainboard, 1)]));
    }
    clues
}

#[cfg(test)]
mod tests {
    use super::super::figures::tests::{figure, moment};
    use super::super::figures::{Kept, Moment};
    use super::super::{Event, EventKind};
    use super::*;

    const NOW: i64 = 100_000;

    fn traces<'a>(record: Option<&'a Record>, events: &'a [Logged]) -> Traces<'a> {
        Traces {
            at_ms: NOW,
            record,
            survived: Survived {
                total_watts: 500.0,
                jump_watts: 60.0,
                busy_together_s: 0.0,
                watched_s: 90_000.0,
            },
            power_losses: Some(1),
            last_trouble: None,
            incident: None,
            events,
        }
    }

    fn load(watts: f64, jump: f64, volts: f64) -> Moment {
        let highest = Kept::Highest;
        moment(
            99,
            vec![
                figure("all", Metric::HostPowerTotal, highest, watts),
                figure("GPU 0", Metric::GpuPowerJump, highest, jump),
                figure("GPU 0", Metric::GpuUtilizationCompute, highest, 99.0),
                figure("CPU", Metric::CpuUtilizationTotal, highest, 98.0),
                figure("CPU", Metric::CpuTemperaturePackage, highest, 66.0),
                figure("+12 V", Metric::BoardVoltage, Kept::Lowest, volts),
            ],
        )
    }

    fn first(clues: &[Clue]) -> Part {
        suspects(clues)[0].0
    }

    #[test]
    fn a_power_loss_under_a_changing_load_points_at_the_power_supply() {
        let record = Record::of(&[load(480.0, 110.0, 12.1)]).unwrap();
        let clues = of_a_sudden_stop(&traces(Some(&record), &[]));
        assert_eq!(first(&clues), Part::PowerSupply);
        let seen: Vec<_> = clues.iter().map(|clue| clue.seen.as_str()).collect();
        assert!(
            seen.iter().any(|it| it.contains("jumped by 110 W")),
            "{seen:?}"
        );
        assert!(seen.iter().any(|it| it.contains("480 W")), "{seen:?}");
        assert!(verdict(&clues).unwrap().starts_with("power supply, then"));
    }

    #[test]
    fn a_rail_that_sinks_weighs_more() {
        let weight = |volts| {
            let record = Record::of(&[load(300.0, 0.0, 12.1), load(300.0, 0.0, volts)]);
            let clues = of_a_sudden_stop(&traces(record.as_ref(), &[]));
            suspects(&clues)[0].1
        };
        assert!(weight(11.2) > weight(11.6));
        assert!(weight(11.6) > weight(12.0));
        assert!(is_off("+12 V", 11.3) && !is_off("+12 V", 11.5));
        assert!(
            !is_off("voltage pin 4", 1.0),
            "nobody knows what it is to be"
        );
    }

    #[test]
    fn without_a_power_loss_the_errors_of_the_past_decide() {
        let error = Logged {
            number: 1,
            kind: EventKind::CpuError,
            event: Event::new(50_000, "CPU 12", "machine check"),
        };
        let events = [error];
        let mut traces = traces(None, &events);
        traces.power_losses = Some(0);
        assert_eq!(first(&of_a_sudden_stop(&traces)), Part::Cpu);
        traces.last_trouble = Some(EventKind::MemoryError);
        assert_eq!(first(&of_a_sudden_stop(&traces)), Part::Memory);
    }

    fn logged(number: i64, kind: EventKind, event: Event) -> Logged {
        Logged {
            number,
            kind,
            event,
        }
    }

    fn standstill(at_ms: i64) -> Event {
        let mut trace = Trace::default();
        trace.step("btreeUnlink", "nvidia");
        Event {
            trace: Some(trace),
            ..Event::new(at_ms, "nvidia", "blender is stuck in NVIDIA's driver")
        }
    }

    #[test]
    fn a_standstill_in_a_driver_points_at_the_software_and_says_what_came_before() {
        let mut errors = Event::new(NOW - 60_000, "nvidia", "NVRM: it failed");
        errors.times = 9;
        let events = [
            logged(1, EventKind::Lockup, standstill(10)),
            logged(2, EventKind::DriverError, errors),
        ];
        let event = standstill(NOW);
        let minutes = [load(300.0, 0.0, 12.1)];
        let clues = of_an_error(&Scene {
            kind: EventKind::Lockup,
            event: &event,
            events: &events,
            evidence: Evidence {
                at_ms: NOW,
                minutes: &minutes,
                hours: &[],
            },
        });
        assert_eq!(verdict(&clues).unwrap(), "software");
        let seen: Vec<_> = clues.iter().map(|clue| clue.seen.as_str()).collect();
        for part in [
            "NVIDIA's driver (btreeUnlink)",
            "errors 9 times, the first 60 s before",
            "it was not too warm",
            "at the same place once before",
            "no part of the hardware reported an error",
        ] {
            assert!(seen.iter().any(|it| it.contains(part)), "{part}: {seen:?}");
        }
    }

    #[test]
    fn a_restart_that_ended_a_standstill_does_not_accuse_the_power_supply() {
        let mut event = standstill(NOW - 11 * 60_000);
        event.clues = vec![Clue::new("", &[(Part::Software, 4)])];
        let incident = logged(1, EventKind::Lockup, event);
        let mut traces = traces(None, &[]);
        traces.incident = Some(&incident);
        let clues = of_a_sudden_stop(&traces);
        assert_eq!(verdict(&clues).unwrap(), "software");
        assert!(
            clues[0]
                .seen
                .starts_with("it stood still for 11 min before")
        );
        assert_eq!(power_losses_of(&clues), Some(1), "read again later");
        assert_eq!(power_losses_of(&clues[..1]), None);
    }

    #[test]
    fn who_comes_second_is_named_only_where_that_says_something() {
        let said = |others: &[(Part, i8)]| {
            let weighs = [&[(Part::Software, 6)], others].concat();
            verdict(&[Clue::new("", &weighs)]).unwrap()
        };
        let two = [(Part::Gpu, 4), (Part::Mainboard, 4), (Part::Drive, 2)];
        assert_eq!(said(&two), "software, then mainboard or GPU");
        assert_eq!(said(&[(Part::Drive, 1)]), "software");
        let many = [(Part::Cpu, 2), (Part::Memory, 2), (Part::Drive, 2)];
        assert_eq!(said(&many), "software");
    }

    #[test]
    fn nothing_known_is_said_and_no_part_is_named_without_a_clue() {
        assert_eq!(verdict(&[]), None);
        let mut traces = traces(None, &[]);
        traces.power_losses = None;
        let clues = of_a_sudden_stop(&traces);
        assert!(clues[1].seen.contains("did not run"));
    }
}
