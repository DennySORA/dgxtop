//! The CPU panel: the use of all cores and of each, the frequency of every
//! kind of core, temperatures, power, load and stall pressure.
//!
//! The temperatures of a package, a core, a cluster and the `SoC` are
//! different figures: none stands in for another.

use std::collections::BTreeMap;

use dgxtop_core::entity::{CPU, EntityKind, HOST, attributes, cpu_core, cpu_package, scope_core};
use dgxtop_core::identity::{EntityId, Scope};
use dgxtop_core::metric::{Metric, Scalar, Unit};
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::pressure::PressureResource;
use dgxtop_core::reading::SampleKind;
use dgxtop_core::snapshot::{Entry, Snapshot};
use dgxtop_core::view::{CoreView, CpuView, FrequencyGroup, LabeledCell, MetricCell};

use super::cells::{Cells, nothing, worked_out};
use super::labels::{label_text, scope_text};
use super::pressure::pressure_view;

/// Rows kept of a list of temperatures or powers.
const MAX_ROWS: usize = 64;

pub(crate) fn cpu_view(cells: &Cells<'_>, width: usize) -> CpuView {
    let all = |metric| cells.cell(metric, CPU);
    let host = |metric| cells.cell(metric, HOST);
    let numbers = core_numbers(cells.snapshot);
    let (package_temperatures, hottest_cluster) = temperatures(cells);
    let mut power = rows_of(cells, Metric::CpuPowerPlatform);
    power.append(&mut rows_of(cells, Metric::CpuPowerCluster));
    CpuView {
        model: model(cells.snapshot),
        total: all(Metric::CpuUtilizationTotal),
        user: all(Metric::CpuUtilizationUser),
        system: all(Metric::CpuUtilizationSystem),
        iowait: all(Metric::CpuUtilizationIowait),
        steal: all(Metric::CpuUtilizationSteal),
        cores: numbers.iter().map(|core| core_view(cells, *core)).collect(),
        frequencies: frequency_groups(cells, &numbers),
        package_temperatures,
        hottest_cluster,
        soc_temperatures: rows_of(cells, Metric::SocTemperature),
        package_power: rows_of(cells, Metric::CpuPowerPackage),
        power,
        load: [Metric::CpuLoad1m, Metric::CpuLoad5m, Metric::CpuLoad15m].map(host),
        tasks_running: host(Metric::CpuTasksRunning),
        tasks_total: host(Metric::CpuTasksTotal),
        pressure: pressure_view(cells, PressureResource::Cpu, HOST),
        utilization_trend: cells.trend(Metric::CpuUtilizationTotal, CPU, width),
    }
}

fn model(snapshot: &Snapshot) -> Option<String> {
    let host = snapshot.entity(&HOST.into())?;
    let model = label_text(host.attribute(attributes::CPU_MODEL)?);
    (!model.is_empty()).then_some(model)
}

/// The host's logical CPUs.
pub(crate) fn logical_cpus(snapshot: &Snapshot) -> usize {
    core_numbers(snapshot).len()
}

/// The numbers of the logical CPUs, in order: 2 before 10.
fn core_numbers(snapshot: &Snapshot) -> Vec<u32> {
    let cores = snapshot.entities.values();
    let mut numbers: Vec<u32> = cores
        .filter(|entity| entity.kind == EntityKind::CpuCore)
        .filter_map(|core| core.id.as_str().rsplit_once('.')?.1.parse().ok())
        .collect();
    numbers.sort_unstable();
    numbers
}

fn core_view(cells: &Cells<'_>, number: u32) -> CoreView {
    let core = cpu_core(number);
    CoreView {
        core_id: number.to_string(),
        utilization: cells.cell(Metric::CpuUtilizationTotal, core.as_str()),
        frequency: cells.cell(Metric::CpuFrequencyCurrent, core.as_str()),
        temperature: core_temperature(cells, &core),
    }
}

/// What the sensor of the physical core a logical CPU is on tells.
fn core_temperature(cells: &Cells<'_>, core: &EntityId) -> MetricCell {
    let metric = Metric::CpuTemperatureCore;
    let sensor = cells.snapshot.entity(core).and_then(|core| {
        let number = |key| u32::try_from(core.number(key)?).ok();
        let package = cpu_package(number(attributes::PHYSICAL_PACKAGE)?);
        let scope = scope_core(number(attributes::CORE_ID)?);
        let values = &cells.snapshot.values;
        values.get(metric, package.as_str(), scope.as_str())
    });
    cells.cell_or_nothing(metric, sensor)
}

/// The kinds of core: the logical CPUs that share a maximum frequency, the
/// lowest first (efficiency before performance cores). Those without one
/// come last, while one of them tells its frequency.
fn frequency_groups(cells: &Cells<'_>, numbers: &[u32]) -> Vec<FrequencyGroup> {
    let mut kinds: BTreeMap<(bool, u64), Vec<EntityId>> = BTreeMap::new();
    for number in numbers {
        let core = cpu_core(*number);
        let maximum = kilohertz(&cells.cell(Metric::CpuFrequencyMaximum, core.as_str()));
        let kind = (maximum.is_none(), maximum.unwrap_or_default());
        kinds.entry(kind).or_default().push(core);
    }
    let groups = kinds.into_iter().map(|((has_no_maximum, _), cores)| {
        let of = |metric| -> Vec<MetricCell> {
            let cores = cores.iter();
            cores
                .map(|core| cells.cell(metric, core.as_str()))
                .collect()
        };
        let group = FrequencyGroup {
            maximum: first_of(&of(Metric::CpuFrequencyMaximum)),
            limit: lowest(&of(Metric::CpuFrequencyLimit)),
            current: mean(&of(Metric::CpuFrequencyCurrent)),
            cores: cores.len(),
        };
        (has_no_maximum, group)
    });
    groups
        .filter(|(has_no_maximum, group)| !has_no_maximum || group.current.value.is_some())
        .map(|(_, group)| group)
        .collect()
}

/// A frequency in the unit the kernel tells it in, to compare it exactly.
fn kilohertz(frequency: &MetricCell) -> Option<u64> {
    let khz = (frequency.value_f64()? * 1000.0).round();
    if khz < 0.0 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a clock is no negative number and far below 2^64 kHz"
    )]
    let khz = khz as u64;
    Some(khz)
}

/// The mean of the cells with a value (D-67): an idle core tells none.
fn mean(cells: &[MetricCell]) -> MetricCell {
    let told: Vec<&MetricCell> = cells
        .iter()
        .filter(|cell| cell.value_f64().is_some())
        .collect();
    if told.is_empty() {
        return first_of(cells);
    }
    worked_out(Unit::MHz, &told, || {
        let sum: f64 = told.iter().filter_map(|cell| cell.value_f64()).sum();
        Scalar::real(sum / told.len().to_f64_lossy())
    })
}

/// The lowest limit of the cores, the one that binds their kind (D-136).
fn lowest(limits: &[MetricCell]) -> MetricCell {
    let told = limits.iter().filter(|limit| limit.value_f64().is_some());
    told.min_by_key(|limit| kilohertz(limit))
        .cloned()
        .unwrap_or_else(|| first_of(limits))
}

/// The first cell, which says why there is no value where none has one.
fn first_of(cells: &[MetricCell]) -> MetricCell {
    cells.first().cloned().unwrap_or_else(|| nothing(Unit::MHz))
}

/// The temperatures of the packages, then those of the clusters one of them
/// may come from (GB10, D-68), and the cluster the first package's comes
/// from (D-137).
fn temperatures(cells: &Cells<'_>) -> (Vec<LabeledCell>, Option<String>) {
    let clusters = cells.snapshot.values.of(Metric::CpuTemperatureCluster);
    let packages = ordered(cells.snapshot, Metric::CpuTemperaturePackage);
    let mut rows = Vec::new();
    let mut told_first = None;
    for package in &packages {
        if rows.is_empty() {
            let hottest = hottest_of(cells, package, clusters);
            told_first = hottest.map(|cluster| scope_text(&cluster.series.scope));
        }
        rows.push(labeled(cells, package, &packages));
    }
    rows.append(&mut rows_of(cells, Metric::CpuTemperatureCluster));
    rows.truncate(MAX_ROWS);
    (rows, told_first)
}

/// The cluster whose temperature `package` has, where no sensor tells the
/// package's own.
fn hottest_of<'a>(cells: &Cells<'_>, package: &Entry, clusters: &'a [Entry]) -> Option<&'a Entry> {
    package.level(cells.now_ns)?;
    let its_own = |cluster: &&Entry| cluster.series.entity == package.series.entity;
    let mut hottest: Option<(f64, &Entry)> = None;
    for cluster in clusters.iter().filter(its_own) {
        let Some(celsius) = cluster.level(cells.now_ns) else {
            continue;
        };
        if hottest.is_none_or(|(highest, _)| celsius > highest) {
            hottest = Some((celsius, cluster));
        }
    }
    let (_, cluster) = hottest.filter(|_| package.kind == SampleKind::Derived)?;
    Some(cluster)
}

/// A row for everything `metric` is told of.
pub(super) fn rows_of(cells: &Cells<'_>, metric: Metric) -> Vec<LabeledCell> {
    let entries = ordered(cells.snapshot, metric);
    let rows = entries.iter().take(MAX_ROWS);
    rows.map(|entry| labeled(cells, entry, &entries)).collect()
}

/// What is told of `metric`, by the kind and the number of its scope:
/// `core:2` before `core:10`.
fn ordered(snapshot: &Snapshot, metric: Metric) -> Vec<&Entry> {
    let mut entries: Vec<&Entry> = snapshot.values.of(metric).iter().collect();
    entries.sort_by_cached_key(|entry| {
        let (kind, number) = numbered(&entry.series.scope);
        (kind.to_owned(), number, entry.series.clone())
    });
    entries
}

fn numbered(scope: &Scope) -> (&str, Option<u64>) {
    match scope.as_str().rsplit_once(':') {
        Some((kind, number)) => (kind, number.parse().ok()),
        None => (scope.as_str(), None),
    }
}

/// `entry` by its scope, and by its entity too where another of `all` has
/// the same scope.
fn labeled(cells: &Cells<'_>, entry: &Entry, all: &[&Entry]) -> LabeledCell {
    let scope = &entry.series.scope;
    let is_shared = all
        .iter()
        .filter(|other| other.series.scope == *scope)
        .count()
        > 1;
    let mut label = scope_text(scope);
    if is_shared {
        label = label_text(&format!("{label} · {}", entry.series.entity));
    }
    LabeledCell {
        label,
        cell: cells.cell_of(entry),
    }
}

#[cfg(test)]
mod tests {
    use dgxtop_core::entity::{Entity, SCOPE_HOST};
    use dgxtop_core::reading::Missing;
    use dgxtop_core::snapshot::Value;
    use dgxtop_core::testing::{add, measured, missing, put, snapshot};
    use dgxtop_core::view::CellState;
    use dgxtop_state::Trends;

    use super::*;

    const PACKAGE: &str = "cpu.package.0";

    fn view(snapshot: &Snapshot) -> CpuView {
        let trends = Trends::default();
        let cells = Cells {
            snapshot,
            trends: &trends,
            now_ns: 2,
        };
        cpu_view(&cells, 60)
    }

    /// Logical CPU `number`, on physical core `number / 2`.
    fn add_core(snapshot: &mut Snapshot, number: u32) {
        let core = Entity::new(cpu_core(number), EntityKind::CpuCore, "")
            .with(attributes::PHYSICAL_PACKAGE, "0")
            .with(attributes::CORE_ID, (number / 2).to_string());
        add(snapshot, core);
    }

    fn clock(snapshot: &mut Snapshot, metric: Metric, core: u32, mhz: f64) {
        put(
            snapshot,
            metric,
            cpu_core(core),
            scope_core(core),
            measured(mhz, 1),
        );
    }

    fn heat(snapshot: &mut Snapshot, metric: Metric, scope: &str, value: Value) {
        put(snapshot, metric, PACKAGE, scope, value);
    }

    /// `(current, maximum, cores)` of each kind.
    fn kinds(view: &CpuView) -> Vec<(Option<f64>, Option<f64>, usize)> {
        let kinds = view.frequencies.iter();
        kinds
            .map(|kind| {
                (
                    kind.current.value_f64(),
                    kind.maximum.value_f64(),
                    kind.cores,
                )
            })
            .collect()
    }

    #[test]
    fn the_whole_cpu_keeps_zero_apart_from_nothing() {
        let mut snapshot = snapshot();
        put(
            &mut snapshot,
            Metric::CpuUtilizationSteal,
            CPU,
            SCOPE_HOST,
            measured(0.0, 1),
        );
        put(
            &mut snapshot,
            Metric::CpuLoad5m,
            HOST,
            SCOPE_HOST,
            measured(1.25, 1),
        );
        let host = Entity::new(HOST, EntityKind::Host, "");
        add(
            &mut snapshot,
            host.with(attributes::CPU_MODEL, "Xeon \u{1b}[31mW"),
        );
        let view = view(&snapshot);
        assert_eq!(view.steal.value_f64(), Some(0.0));
        assert_eq!(view.total.state, CellState::Unavailable);
        assert_eq!(
            view.load.map(|load| load.value_f64()),
            [None, Some(1.25), None]
        );
        assert_eq!(view.model.as_deref(), Some("Xeon W"));
    }

    /// Two threads of a physical core share its sensor; a core whose place
    /// the system does not tell gets no temperature of another.
    #[test]
    fn cores_stand_by_number_with_the_heat_of_their_physical_core() {
        let mut snapshot = snapshot();
        for number in [10, 3, 2] {
            add_core(&mut snapshot, number);
        }
        add(
            &mut snapshot,
            Entity::new(cpu_core(0), EntityKind::CpuCore, ""),
        );
        let metric = Metric::CpuTemperatureCore;
        heat(&mut snapshot, metric, "core:0", measured(70.0, 1));
        heat(&mut snapshot, metric, "core:1", measured(55.0, 1));
        let cores: Vec<(String, Option<f64>)> = view(&snapshot)
            .cores
            .into_iter()
            .map(|core| (core.core_id, core.temperature.value_f64()))
            .collect();
        let row = |id: &str, celsius| (id.to_owned(), celsius);
        assert_eq!(
            cores,
            [
                row("0", None),
                row("2", Some(55.0)),
                row("3", Some(55.0)),
                row("10", None),
            ]
        );
    }

    /// The GB10 has ten cores of 2.808 GHz and ten of 3.9 GHz, by turns. A
    /// kind runs at the mean of its cores that tell a frequency (D-67): an
    /// idle one tells none.
    #[test]
    fn cores_of_a_kind_share_their_maximum_frequency() {
        let mut snapshot = snapshot();
        for (core, now, maximum) in [
            (0, Some(2100.0), 2808.0),
            (1, Some(3300.0), 3900.0),
            (2, Some(2300.0), 2808.0),
            (3, None, 3900.0),
        ] {
            add_core(&mut snapshot, core);
            clock(&mut snapshot, Metric::CpuFrequencyMaximum, core, maximum);
            if let Some(mhz) = now {
                clock(&mut snapshot, Metric::CpuFrequencyCurrent, core, mhz);
            }
        }
        let slow = (Some(2200.0), Some(2808.0), 2);
        let fast = (Some(3300.0), Some(3900.0), 2);
        assert_eq!(kinds(&view(&snapshot)), [slow, fast]);

        // One without a maximum is a kind of its own, once it tells a
        // frequency.
        add_core(&mut snapshot, 4);
        assert_eq!(kinds(&view(&snapshot)), [slow, fast]);
        clock(&mut snapshot, Metric::CpuFrequencyCurrent, 4, 1800.0);
        let unknown = (Some(1800.0), None, 1);
        assert_eq!(kinds(&view(&snapshot)), [slow, fast, unknown]);
    }

    /// What binds a kind is the lowest of the limits set for its cores
    /// (D-136).
    #[test]
    fn the_limit_of_a_kind_is_the_lowest_of_its_cores() {
        let mut snapshot = snapshot();
        for core in 0..2 {
            add_core(&mut snapshot, core);
            clock(&mut snapshot, Metric::CpuFrequencyMaximum, core, 3900.0);
        }
        let limit = |snapshot: &Snapshot| view(snapshot).frequencies[0].limit.clone();
        assert_eq!(limit(&snapshot).state, CellState::Unavailable);
        clock(&mut snapshot, Metric::CpuFrequencyLimit, 0, 3200.0);
        clock(&mut snapshot, Metric::CpuFrequencyLimit, 1, 3000.0);
        assert_eq!(limit(&snapshot).value_f64(), Some(3000.0));
    }

    /// The temperature of the GB10's package is that of its hottest cluster
    /// (D-68, D-137), which the CPU line names; where a sensor tells the
    /// package's own, no cluster stands for it.
    #[test]
    fn a_package_names_the_cluster_its_heat_is_of() {
        let mut snapshot = snapshot();
        let (cluster, package) = (Metric::CpuTemperatureCluster, Metric::CpuTemperaturePackage);
        for (scope, celsius) in [
            ("cluster:1p", 87.6),
            ("cluster:0e", 74.8),
            ("cluster:0p", 87.6),
        ] {
            heat(&mut snapshot, cluster, scope, measured(celsius, 1));
        }
        let other = measured(99.0, 1);
        put(&mut snapshot, cluster, "cpu.package.1", "cluster:0p", other);
        let derived = Value {
            kind: SampleKind::Derived,
            ..measured(87.6, 1)
        };
        heat(&mut snapshot, package, "package:0", derived);
        let told = view(&snapshot);
        assert_eq!(told.hottest_cluster.as_deref(), Some("cluster 0p"));
        let labels: Vec<&str> = told
            .package_temperatures
            .iter()
            .map(|row| row.label.as_str())
            .collect();
        assert_eq!(
            labels,
            [
                "package 0",
                "cluster 0e",
                "cluster 0p · cpu.package.0",
                "cluster 1p",
                "cluster 0p · cpu.package.1",
            ]
        );

        for (value, why) in [
            (measured(87.6, 1), "its own sensor"),
            (missing(Missing::NoInput, 1), "no temperature"),
        ] {
            heat(&mut snapshot, package, "package:0", value);
            assert_eq!(view(&snapshot).hottest_cluster, None, "{why}");
        }
    }
}
