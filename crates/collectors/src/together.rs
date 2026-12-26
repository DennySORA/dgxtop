//! One figure from several sensors: a package a machine has no sensor of
//! its own for, and what the CPU and the GPUs draw together.

use dgxtop_core::entity::{HOST, PACKAGE_PREFIX, SCOPE_HOST, scope_package};
use dgxtop_core::identity::{EntityId, Scope, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Answer, Missing, Quality, Remark, SampleKind};
use dgxtop_core::snapshot::{Entry, Value, Values};

/// Readings further apart are of different moments.
const ONE_MOMENT_NS: u64 = 250_000_000;
/// The two groups of a GB10's cores whose power its firmware tells.
const POWER_CLUSTERS: [&str; 2] = ["cluster:p", "cluster:e"];
/// The efficiency and the performance cores of a GB10's two clusters.
const TEMPERATURE_CLUSTERS: [&str; 4] = ["cluster:0e", "cluster:0p", "cluster:1e", "cluster:1p"];

/// What a GB10's core clusters draw together, for its package `package`:
/// its firmware tells the clusters and no package. `None` where nothing
/// tells a cluster's power.
#[must_use]
pub fn cluster_power(values: &Values, package: &EntityId, now_ns: u64) -> Option<Entry> {
    let parts =
        POWER_CLUSTERS.map(|scope| values.get(Metric::CpuPowerCluster, package.as_str(), scope));
    let answer = one_moment(&parts)
        .and_then(|()| levels(&parts, now_ns))
        .and_then(|watts| number(watts.iter().sum()));
    entry(
        package_series(Metric::CpuPowerPackage, package)?,
        &parts,
        answer,
        Remark::ClusterSum,
    )
}

/// The hottest of a GB10's core clusters, for its package `package` (D-68).
/// `None` where no cluster has a sensor.
#[must_use]
pub fn cluster_temperature(values: &Values, package: &EntityId, now_ns: u64) -> Option<Entry> {
    let parts = TEMPERATURE_CLUSTERS
        .map(|scope| values.get(Metric::CpuTemperatureCluster, package.as_str(), scope));
    let answer = one_moment(&parts)
        .and_then(|()| levels(&parts, now_ns))
        .and_then(|celsius| number(celsius.into_iter().fold(f64::NEG_INFINITY, f64::max)));
    entry(
        package_series(Metric::CpuTemperaturePackage, package)?,
        &parts,
        answer,
        Remark::ClusterMaximum,
    )
}

/// What the CPU packages and the GPUs `gpus` draw together (D-106). It has
/// a value only while every one of them has: a part of the sum would pass
/// for the whole. `None` on a host without both.
#[must_use]
pub fn total_power<'a>(
    values: &Values,
    gpus: impl Iterator<Item = &'a EntityId>,
    now_ns: u64,
) -> Option<Entry> {
    let mut parts: Vec<Option<&Entry>> = values
        .of(Metric::CpuPowerPackage)
        .iter()
        .map(Some)
        .collect();
    let packages = parts.len();
    parts.extend(gpus.map(|gpu| values.of_entity(Metric::GpuPowerDraw, gpu.as_str()).first()));
    if packages == 0 || parts.len() == packages {
        return None;
    }
    let answer = levels(&parts, now_ns).and_then(|watts| number(watts.iter().sum()));
    entry(
        Series::new(Metric::HostPowerTotal, HOST, SCOPE_HOST),
        &parts,
        answer,
        Remark::TotalPower,
    )
}

/// `metric` of the package itself: `package:0` of `cpu.package.0`.
fn package_series(metric: Metric, package: &EntityId) -> Option<Series> {
    let number: u32 = package
        .as_str()
        .strip_prefix(PACKAGE_PREFIX)?
        .parse()
        .ok()?;
    let scope: Scope = scope_package(number);
    Some(Series::new(metric, package.clone(), scope))
}

/// Every part's level now.
fn levels(parts: &[Option<&Entry>], now_ns: u64) -> Result<Vec<f64>, Missing> {
    parts
        .iter()
        .map(|part| part.and_then(|part| part.level(now_ns)))
        .collect::<Option<Vec<f64>>>()
        .ok_or(Missing::NoInput)
}

fn one_moment(parts: &[Option<&Entry>]) -> Result<(), Missing> {
    let read = || parts.iter().flatten().map(|part| part.read_ns);
    let apart = read().max().unwrap_or(0) - read().min().unwrap_or(0);
    if apart > ONE_MOMENT_NS {
        return Err(Missing::InputsNotAligned);
    }
    Ok(())
}

fn number(value: f64) -> Answer {
    Scalar::real(value).ok_or(Missing::Invalid)
}

/// The value of `series` worked out from `parts`: as old as the newest, of
/// the time that all of them tell of, as good as the worst and current as
/// long as every one is. `None` when
/// there is no part at all.
fn entry(
    series: Series,
    parts: &[Option<&Entry>],
    answer: Answer,
    remark: Remark,
) -> Option<Entry> {
    let known = || parts.iter().flatten();
    let first = known().next()?;
    let verified = known().all(|part| part.quality == Quality::Verified);
    let replayed = known().any(|part| part.kind == SampleKind::Replay);
    Some(Entry {
        series,
        value: Value {
            answer,
            source: first.source.clone(),
            adapter: first.adapter,
            quality: if verified {
                Quality::Verified
            } else {
                Quality::Usable
            },
            kind: if replayed {
                SampleKind::Replay
            } else {
                SampleKind::Derived
            },
            remark: Some(remark),
            read_ns: known().map(|part| part.read_ns).max()?,
            since_ns: known().map(|part| part.since_ns).max()?,
            pieces: Vec::new(),
            stale_ns: known().map(|part| part.stale_ns).min()?,
            // A sensor of its own comes before what others tell of it.
            rank: u8::MAX,
            is_fallback: false,
            last_good: None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::snapshot::Snapshot;
    use dgxtop_core::testing::{measured, missing, put, snapshot};

    const PACKAGE: &str = "cpu.package.0";
    const SECOND: u64 = 1_000_000_000;

    fn with(metric: Metric, readings: &[(&str, f64, u64)]) -> Snapshot {
        let mut snapshot = snapshot();
        for (scope, level, read_ns) in readings {
            let value = Value {
                stale_ns: read_ns + 3 * SECOND,
                ..measured(*level, *read_ns)
            };
            put(&mut snapshot, metric, PACKAGE, *scope, value);
        }
        snapshot
    }

    #[test]
    fn a_package_without_a_sensor_draws_what_its_clusters_draw() {
        let both = [("cluster:p", 30.0, SECOND), ("cluster:e", 12.5, SECOND + 9)];
        let snapshot = with(Metric::CpuPowerCluster, &both);
        let power = cluster_power(&snapshot.values, &PACKAGE.into(), 2 * SECOND).unwrap();
        assert_eq!(
            power.series,
            Series::new(Metric::CpuPowerPackage, PACKAGE, "package:0")
        );
        assert_eq!(power.answer, Ok(Scalar::Real(42.5)));
        assert_eq!(power.kind, SampleKind::Derived);
        assert_eq!((power.read_ns, power.stale_ns), (SECOND + 9, 4 * SECOND));

        let one = with(Metric::CpuPowerCluster, &both[..1]);
        let power = cluster_power(&one.values, &PACKAGE.into(), SECOND).unwrap();
        assert_eq!(power.answer, Err(Missing::NoInput), "never half of it");
        let apart = [("cluster:p", 30.0, SECOND), ("cluster:e", 12.5, 2 * SECOND)];
        let power = with(Metric::CpuPowerCluster, &apart);
        let power = cluster_power(&power.values, &PACKAGE.into(), 2 * SECOND).unwrap();
        assert_eq!(power.answer, Err(Missing::InputsNotAligned));
        assert_eq!(cluster_power(&Values::default(), &PACKAGE.into(), 1), None);
    }

    #[test]
    fn a_package_without_a_sensor_is_as_hot_as_its_hottest_cluster() {
        let mut readings = vec![
            ("cluster:0e", 41.0, SECOND),
            ("cluster:0p", 58.5, SECOND),
            ("cluster:1e", 40.0, SECOND),
        ];
        let three = with(Metric::CpuTemperatureCluster, &readings);
        let hottest = cluster_temperature(&three.values, &PACKAGE.into(), SECOND).unwrap();
        assert_eq!(hottest.answer, Err(Missing::NoInput));
        readings.push(("cluster:1p", 57.0, SECOND));
        let four = with(Metric::CpuTemperatureCluster, &readings);
        let hottest = cluster_temperature(&four.values, &PACKAGE.into(), SECOND).unwrap();
        assert_eq!(hottest.answer, Ok(Scalar::Real(58.5)));
        let late = cluster_temperature(&four.values, &PACKAGE.into(), 5 * SECOND).unwrap();
        assert_eq!(late.answer, Err(Missing::NoInput), "no longer current");
    }

    /// A part of the sum would pass for the whole (D-106).
    #[test]
    fn the_total_needs_every_part() {
        let gpus: [EntityId; 2] = ["gpu:GPU-a".into(), "gpu:GPU-b".into()];
        let mut snapshot = with(Metric::CpuPowerPackage, &[("package:0", 45.0, SECOND)]);
        let total = |snapshot: &Snapshot, count: usize| {
            total_power(&snapshot.values, gpus.iter().take(count), SECOND)
        };
        assert_eq!(total(&snapshot, 0), None, "it would repeat the CPU's");
        for (gpu, watts) in gpus.iter().zip([300.0, 20.0]) {
            put(
                &mut snapshot,
                Metric::GpuPowerDraw,
                gpu.clone(),
                "gpu",
                measured(watts, 1),
            );
        }
        assert_eq!(total(&snapshot, 2).unwrap().answer, Ok(Scalar::Real(365.0)));
        let failed = missing(Missing::TimedOut, 1);
        put(
            &mut snapshot,
            Metric::GpuPowerDraw,
            gpus[1].clone(),
            "gpu",
            failed,
        );
        assert_eq!(total(&snapshot, 2).unwrap().answer, Err(Missing::NoInput));
        assert_eq!(total_power(&Values::default(), gpus.iter(), 1), None);
    }
}
