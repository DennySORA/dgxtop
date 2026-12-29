//! What was different just before something went wrong (D-181): its last
//! minute against the hours before it. It supports a guess, such as that the
//! memory of the GPU was full, or refutes it.

use std::collections::BTreeMap;

use super::figures::{Column, Kept, Moment, full_name, short_part};
use super::{FullMemory, span_words};
use crate::entity::{SCOPE_GPU, SCOPE_SYSTEM};
use crate::metric::{Metric, Unit};
use crate::num::ToF64Lossy;

/// What counts as just before it.
pub const JUST_BEFORE_MS: i64 = 60_000;
/// From this share on a memory is nearly full.
const FULL: f64 = 0.93;
/// Of the RAM the kernel keeps some to itself.
const FULL_RAM: f64 = 0.95;
/// Fewer moments than this say nothing about what is usual.
const ENOUGH: usize = 60;
/// What was reached in no more of the time is unusual, where it is also this
/// far from the middle.
const RARE: f64 = 0.01;
const FAR: f64 = 0.2;
const MOST_UNUSUAL: usize = 3;
/// Programs named that hold a memory.
const MOST_HOLDERS: usize = 3;
/// Programs named that came to a GPU.
const MOST_NEWCOMERS: usize = 4;
const GIB: f64 = 1_073_741_824.0;
const MIB: f64 = 1_048_576.0;

/// What is compared; the memory has a sentence of its own.
const COMPARED: [Metric; 15] = [
    Metric::CpuUtilizationTotal,
    Metric::CpuTemperaturePackage,
    Metric::SocTemperature,
    Metric::HostPowerTotal,
    Metric::MemorySwapUsed,
    Metric::MemoryPressureFullAvg10,
    Metric::IoPressureFullAvg10,
    Metric::DiskAwait,
    Metric::DiskReadBps,
    Metric::DiskWriteBps,
    Metric::GpuUtilizationCompute,
    Metric::GpuPowerPeak,
    Metric::GpuPowerJump,
    Metric::GpuTemperature,
    Metric::BoardTemperature,
];

/// What was measured before `at_ms`.
#[derive(Debug, Clone, Copy)]
pub struct Evidence<'a> {
    pub at_ms: i64,
    /// The last minutes, with the programs and every value.
    pub minutes: &'a [Moment],
    /// The figures of the hours before.
    pub hours: &'a [Moment],
}

/// The memory of one GPU just before it.
#[derive(Debug, Clone, PartialEq)]
struct Filled {
    gpu: String,
    used: f64,
    /// What there is for programs.
    room: f64,
}

impl Filled {
    fn share(&self) -> f64 {
        self.used / self.room
    }

    fn is_full(&self) -> bool {
        self.share() >= FULL
    }
}

/// What the memory says, and whether that is a sign of trouble.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    pub words: String,
    pub is_sign: bool,
}

impl<'a> Evidence<'a> {
    fn just_before(&self) -> impl Iterator<Item = &'a Moment> + Clone {
        let (at_ms, minutes) = (self.at_ms, self.minutes);
        let is_just = move |it: &&Moment| (at_ms - JUST_BEFORE_MS..=at_ms).contains(&it.at_ms);
        minutes.iter().filter(is_just)
    }

    /// The hours up to the last minute.
    fn usual(&self) -> impl Iterator<Item = &'a Moment> + Clone {
        let until_ms = self.at_ms - JUST_BEFORE_MS;
        self.hours.iter().filter(move |it| it.at_ms < until_ms)
    }

    /// `5 h 59 min`: how long the usual was watched.
    fn span(&self) -> String {
        let first = self.usual().map(|moment| moment.at_ms).min();
        span_words((self.at_ms - first.unwrap_or(self.at_ms)) / 1_000)
    }

    /// The value `name` of the last moment that has everything.
    fn full_value(&self, part: &str, metric: Metric, scope: &str) -> Option<f64> {
        let name = full_name(part, metric.id(), scope);
        let mut minutes = self.minutes.iter().rev();
        minutes.find_map(|moment| moment.everything.get(&name).copied())
    }

    fn gpu_memory(&self) -> Vec<Filled> {
        let mut highest = BTreeMap::<&str, f64>::new();
        for (gpu, used) in self
            .just_before()
            .flat_map(|it| it.of(Metric::GpuMemoryFbUsed))
        {
            let most = highest.entry(gpu).or_insert(used);
            *most = most.max(used);
        }
        let filled = highest.into_iter().filter_map(|(gpu, used)| {
            let of = |metric| self.full_value(gpu, metric, SCOPE_GPU);
            let reserved = of(Metric::GpuMemoryFbReserved).unwrap_or(0.0);
            let room = of(Metric::GpuMemoryFbTotal)? - reserved;
            (room > 0.0).then(|| Filled {
                gpu: gpu.to_owned(),
                used,
                room,
            })
        });
        filled.collect()
    }

    /// Whether the memory of a GPU was nearly full; `None` where nobody
    /// measured it.
    #[must_use]
    pub fn is_gpu_memory_full(&self) -> Option<bool> {
        let memory = self.gpu_memory();
        (!memory.is_empty()).then(|| memory.iter().any(Filled::is_full))
    }

    /// How full the memories were, and how usual that is.
    #[must_use]
    pub fn of_the_memory(&self) -> Vec<Said> {
        let gpus = self.gpu_memory();
        let mut said: Vec<Said> = gpus
            .iter()
            .filter(|filled| filled.is_full())
            .map(|filled| self.of_a_full_gpu(filled))
            .collect();
        let ram = self.ram();
        if let Some((free, total)) = ram
            && free <= total * (1.0 - FULL_RAM)
        {
            said.push(Said {
                words: format!("the RAM was nearly full: {} left", gib(free)),
                is_sign: true,
            });
        }
        if said.is_empty() {
            let gpus = gpus
                .iter()
                .map(|it| format!("{} {:.0} %", it.gpu, it.share() * 100.0));
            let ram = ram.map(|(free, _)| format!("RAM {} free", gib(free)));
            let levels: Vec<_> = gpus.chain(ram).collect();
            if !levels.is_empty() {
                said.push(Said {
                    words: format!("no memory was full: {}", levels.join(", ")),
                    is_sign: false,
                });
            }
        }
        said
    }

    /// What was left of the RAM, and all of it.
    fn ram(&self) -> Option<(f64, f64)> {
        let moments = self.just_before();
        let left = moments.flat_map(|it| it.of(Metric::MemoryAvailable));
        let left = left.map(|(_, free)| free).reduce(f64::min)?;
        let total = self.full_value("RAM", Metric::MemoryTotal, SCOPE_SYSTEM)?;
        (total > 0.0).then_some((left, total))
    }

    fn of_a_full_gpu(&self, filled: &Filled) -> Said {
        let Filled { gpu, used, room } = filled;
        let (full, free) = (filled.share() * 100.0, gib((room - used).max(0.0)));
        let mut words = format!("the memory of {gpu} was {full:.0} % full, {free} left");
        let mut is_sign = true;
        let levels = self
            .usual()
            .flat_map(|it| it.of(Metric::GpuMemoryFbUsed))
            .filter(|(part, _)| part == gpu);
        let levels: Vec<f64> = levels.map(|(_, used)| used).collect();
        if levels.len() >= ENOUGH {
            let often = levels.iter().filter(|used| **used >= room * FULL).count();
            let share = often.to_f64_lossy() / levels.len().to_f64_lossy();
            is_sign = share < 0.5;
            words = format!(
                "{words}; it was that full in {} of the {} before",
                percent(share),
                self.span()
            );
        }
        let holders = self.holders(gpu);
        if !holders.is_empty() {
            words = format!("{words} · held by {}", holders.join(", "));
        }
        Said { words, is_sign }
    }

    /// `blender 4242 3.7 GiB`, the largest first.
    fn holders(&self, gpu: &str) -> Vec<String> {
        let last = self.full_moments().next_back();
        let programs = last.map_or_default(|moment| moment.programs.as_slice());
        let mut holders: Vec<(f64, String)> = programs
            .iter()
            .filter_map(|told| {
                let (name, bytes) = held_by(told, gpu)?;
                Some((bytes, format!("{name} {bytes:.1} GiB")))
            })
            .collect();
        holders.sort_by(|left, right| right.0.total_cmp(&left.0));
        let holders = holders.into_iter().take(MOST_HOLDERS);
        holders.map(|(_, words)| words).collect()
    }

    /// Those of the last minutes that name the programs, the earliest first.
    fn full_moments(&self) -> impl DoubleEndedIterator<Item = &'a Moment> + Clone {
        let at_ms = self.at_ms;
        let minutes = self.minutes.iter();
        minutes.filter(move |it| it.at_ms <= at_ms && !it.programs.is_empty())
    }

    /// The programs that came to a GPU in the last minutes, the last of them
    /// first, and how long before it.
    #[must_use]
    pub fn newcomers(&self) -> Option<String> {
        let mut moments = self.full_moments();
        let first = moments.next()?;
        let on_a_gpu = |moment: &'a Moment| {
            let programs = moment.programs.iter();
            programs
                .filter(|it| it.contains("· GPU "))
                .map(|it| name(it))
        };
        let known: Vec<&str> = on_a_gpu(first).collect();
        let mut came: Vec<(&str, i64)> = Vec::new();
        for moment in moments {
            for name in on_a_gpu(moment) {
                if !known.contains(&name) && !came.iter().any(|(it, _)| *it == name) {
                    came.push((name, moment.at_ms));
                }
            }
        }
        let named = came.iter().rev().take(MOST_NEWCOMERS).map(|(name, at_ms)| {
            let before = span_words((self.at_ms - at_ms) / 1_000);
            format!("{name} {before}")
        });
        let named = named.collect::<Vec<_>>().join(", ");
        let more = match came.len().saturating_sub(MOST_NEWCOMERS) {
            0 => String::new(),
            more => format!(", {more} more earlier"),
        };
        (!came.is_empty()).then(|| format!("came to a GPU before it: {named}{more}"))
    }

    /// What was measured in the last minute and hardly ever before.
    #[must_use]
    pub fn unusual(&self) -> Vec<String> {
        let mut usual = BTreeMap::<&Column, Vec<f64>>::new();
        for (column, value) in self.usual().flat_map(|moment| &moment.figures) {
            if COMPARED.contains(&column.metric) && column.kept == Kept::Highest {
                usual.entry(column).or_default().push(*value);
            }
        }
        let mut found = Vec::new();
        for (column, mut before) in usual {
            let then = self.just_before().flat_map(|moment| &moment.figures);
            let then = then.filter(|(known, _)| known == column);
            let Some(then) = then.map(|(_, value)| *value).reduce(f64::max) else {
                continue;
            };
            if before.len() < ENOUGH {
                continue;
            }
            let reached = before.iter().filter(|value| **value >= then).count();
            let share = reached.to_f64_lossy() / before.len().to_f64_lossy();
            let half = before.len() / 2;
            let order = |left: &f64, right: &f64| left.total_cmp(right);
            let (_, middle, _) = before.select_nth_unstable_by(half, order);
            let distance = (then - *middle) / then.abs().max(f64::MIN_POSITIVE);
            if share <= RARE && distance >= FAR {
                let words = format!(
                    "{} was at {}, reached in {} of the {} before",
                    named(column),
                    level(column.metric, then),
                    percent(share),
                    self.span()
                );
                found.push((share, distance, words));
            }
        }
        found.sort_by(|left, right| {
            let rarer = left.0.total_cmp(&right.0);
            rarer.then_with(|| right.1.total_cmp(&left.1))
        });
        let found = found.into_iter().take(MOST_UNUSUAL);
        found.map(|(.., words)| words).collect()
    }
}

/// `GPU 0 power peak`: what a value is of, then what it is, without the words
/// for the kind of part that its name tells already.
fn named(column: &Column) -> String {
    let part = short_part(&column.part);
    let label = column.metric.label();
    let what = match label.split_once(' ') {
        Some((kind @ ("CPU" | "GPU"), what)) if part.starts_with(kind) => {
            what.strip_prefix("package ").unwrap_or(what)
        }
        Some(("Disk" | "Board", what)) => what,
        _ if column.metric == Metric::DiskAwait => "wait",
        _ => label,
    };
    format!("{part} {what}")
}

impl FullMemory {
    /// Counts one more time it happened.
    pub const fn count(&mut self, is_full: bool) {
        self.of = self.of.saturating_add(1);
        if is_full {
            self.times = self.times.saturating_add(1);
        }
    }

    /// What several times say together.
    #[must_use]
    pub fn words(self) -> Option<Said> {
        let Self { times, of } = self;
        (of > 1).then(|| Said {
            words: format!(
                "the memory of a GPU was nearly full at {times} of the {of} times it happened"
            ),
            is_sign: times.saturating_mul(2) > of,
        })
    }
}

/// `blender 4242` of `blender 4242 · CPU 209 % · … · GPU 0 20 % 3.7
/// GiB`, as the black box writes it.
fn name(told: &str) -> &str {
    told.split(" · ").next().unwrap_or(told)
}

/// The program and the GiB it holds on `gpu`.
fn held_by<'told>(told: &'told str, gpu: &str) -> Option<(&'told str, f64)> {
    let mut parts = told.split(" · ").skip(1);
    let held = parts.find_map(|part| {
        let rest = part.strip_prefix(gpu)?.strip_prefix(' ')?;
        let held = rest.strip_suffix(" GiB")?.rsplit(' ').next()?;
        held.parse().ok()
    })?;
    Some((name(told), held))
}

fn gib(bytes: f64) -> String {
    format!("{:.1} GiB", bytes / GIB)
}

/// `0.3 %`
fn percent(share: f64) -> String {
    match share * 100.0 {
        none if none <= 0.0 => "none".to_owned(),
        few if few < 0.1 => "under 0.1 %".to_owned(),
        some if some < 10.0 => format!("{some:.1} %"),
        many => format!("{many:.0} %"),
    }
}

fn level(metric: Metric, value: f64) -> String {
    match metric.unit() {
        Unit::Bytes => gib(value),
        Unit::BytesPerSecond => format!("{:.0} MiB/s", value / MIB),
        unit => format!("{value:.0} {}", unit.symbol()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::figures::tests::{figure, moment};
    use super::*;

    const AT_S: i64 = 10_000;

    /// A GPU of 16 GiB that holds `used` GiB and draws `watts`.
    fn measured(at_s: i64, used: f64, watts: f64) -> Moment {
        let highest = Kept::Highest;
        moment(
            at_s,
            vec![
                figure("GPU 0", Metric::GpuMemoryFbUsed, highest, used * GIB),
                figure("GPU 0", Metric::GpuPowerPeak, highest, watts),
                figure("RAM", Metric::MemoryAvailable, Kept::Lowest, 40.0 * GIB),
            ],
        )
    }

    fn full(mut moment: Moment, programs: &[&str]) -> Moment {
        let mut put = |part: &str, metric: Metric, scope: &str, gib: f64| {
            let name = full_name(part, metric.id(), scope);
            moment.everything.insert(name, gib * GIB);
        };
        put("GPU 0", Metric::GpuMemoryFbTotal, SCOPE_GPU, 16.5);
        put("GPU 0", Metric::GpuMemoryFbReserved, SCOPE_GPU, 0.5);
        put("RAM", Metric::MemoryTotal, SCOPE_SYSTEM, 64.0);
        moment.programs = programs.iter().map(|it| (*it).to_owned()).collect();
        moment
    }

    /// An hour at 10 GiB and 200 W, then `used` and `watts`.
    fn said(used: f64, watts: f64) -> (Vec<Said>, Option<String>, Vec<String>, Option<bool>) {
        let hours: Vec<Moment> = (0..400)
            .map(|place| measured(AT_S - 4_000 + place * 10, 10.0, 200.0))
            .collect();
        let chrome = "chrome 7 · CPU 3 % · GPU 0 1 % 2.1 GiB";
        let blender = "blender 9 · CPU 209 % · RAM 4.2 GiB · GPU 0 20 % 3.7 GiB";
        let minutes = [
            full(measured(AT_S - 200, 10.0, 200.0), &[chrome]),
            full(measured(AT_S - 20, used, watts), &[chrome, blender]),
        ];
        let evidence = Evidence {
            at_ms: AT_S * 1_000,
            minutes: &minutes,
            hours: &hours,
        };
        (
            evidence.of_the_memory(),
            evidence.newcomers(),
            evidence.unusual(),
            evidence.is_gpu_memory_full(),
        )
    }

    #[test]
    fn a_memory_that_was_full_only_then_is_a_sign() {
        let (memory, newcomers, unusual, is_full) = said(15.6, 450.0);
        assert_eq!(is_full, Some(true));
        assert!(memory[0].is_sign);
        assert_eq!(
            memory[0].words,
            "the memory of GPU 0 was 98 % full, 0.4 GiB left; it was that full in none of the \
             1 h 6 min before · held by blender 9 3.7 GiB, chrome 7 2.1 GiB"
        );
        assert_eq!(
            newcomers.unwrap(),
            "came to a GPU before it: blender 9 20 s"
        );
        assert_eq!(unusual.len(), 1);
        assert!(
            unusual[0].starts_with("GPU 0 power peak was at 450 W, reached in none"),
            "{unusual:?}"
        );
    }

    /// `GPU 0 GPU power peak` would say one word twice.
    #[test]
    fn a_part_is_named_once() {
        let of = |part: &str, metric| {
            named(&Column {
                part: part.to_owned(),
                metric,
                kept: Kept::Highest,
            })
        };
        let machine = of("machine", Metric::HostPowerTotal);
        assert_eq!(machine, "machine CPU + GPU power");
        assert_eq!(of("CPU", Metric::CpuUtilizationTotal), "CPU total");
        assert_eq!(of("nvme0n1", Metric::DiskReadBps), "nvme0n1 read");
        let chipset = of("chipset", Metric::BoardTemperature);
        assert_eq!(chipset, "chipset temperature");
        let package = |part| of(part, Metric::CpuTemperaturePackage);
        assert_eq!(package("CPU package 0"), "CPU temperature");
        assert_eq!(package("CPU package 1"), "CPU package 1 temperature");
        assert_eq!(of("nvme0n1", Metric::DiskAwait), "nvme0n1 wait");
    }

    #[test]
    fn a_memory_that_had_room_refutes_the_guess() {
        let (memory, _, unusual, is_full) = said(10.0, 200.0);
        assert_eq!(is_full, Some(false));
        let words = "no memory was full: GPU 0 62 %, RAM 40.0 GiB free".to_owned();
        assert_eq!(
            memory,
            [Said {
                words,
                is_sign: false
            }]
        );
        assert_eq!(unusual, [] as [String; 0]);
    }

    #[test]
    fn nothing_measured_says_nothing() {
        let evidence = Evidence {
            at_ms: 0,
            minutes: &[],
            hours: &[],
        };
        assert_eq!(evidence.is_gpu_memory_full(), None);
        assert_eq!(evidence.of_the_memory(), []);
        assert_eq!(evidence.newcomers(), None);
    }

    #[test]
    fn what_is_so_each_time_is_more_than_chance() {
        let mut full = FullMemory::default();
        full.count(true);
        assert_eq!(full.words(), None, "once is no pattern");
        full.count(true);
        full.count(false);
        let said = full.words().unwrap();
        assert!(said.is_sign && said.words.contains("2 of the 3 times"));
    }
}
