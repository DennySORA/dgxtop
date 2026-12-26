use dgxtop_core::entity::{CPU, SCOPE_GPU, SCOPE_HOST};
use dgxtop_core::identity::{Pid, Series};
use dgxtop_core::metric::Scalar;
use dgxtop_core::process_table::GpuUsageKind;
use dgxtop_core::reading::{
    AdapterId, Answer, GpuProcess, Missing, Moment, Quality, Reading, Sample, SampleKind, Source,
};
use dgxtop_core::snapshot::LastGood;
use dgxtop_core::testing::host;

use super::*;

const SECOND: u64 = 1_000_000_000;
const PACKAGE: &str = "cpu.package.0";
const GPU: &str = "gpu:GPU-a";

fn state() -> State {
    State::new(host(), 1_000, Grid::default())
}

fn source(id: &str, series: Series, group: ReadGroup, rank: u8) -> Source {
    Source {
        id: id.into(),
        series,
        group,
        rank,
        quality: Quality::Verified,
        kind: SampleKind::Measured,
        remark: None,
    }
}

fn temperature(id: &str, rank: u8) -> Source {
    let series = Series::new(Metric::CpuTemperaturePackage, PACKAGE, "package:0");
    source(id, series, ReadGroup::Sensors, rank)
}

fn received(id: &str) -> Source {
    let series = Series::new(Metric::NetRxBps, "netif:a", "interface");
    source(id, series, ReadGroup::Interfaces, 0)
}

fn catalog(sources: Vec<Source>) -> Catalog {
    Catalog {
        sources,
        ..Catalog::default()
    }
}

/// One reading of the sources of a catalog, in their order.
fn read(state: &mut State, adapter: AdapterId, at_ns: u64, samples: &[Result<Sample, Missing>]) {
    let group = match adapter {
        AdapterId::Network => ReadGroup::Interfaces,
        AdapterId::Procfs => ReadGroup::Cpu,
        _ => ReadGroup::Sensors,
    };
    let mut readings = Readings::new(group, at_ns);
    for (place, sample) in (0..).zip(samples) {
        readings.values.push(Reading {
            source: place,
            sample: *sample,
        });
    }
    state.apply(adapter, readings);
}

const fn level(level: f64) -> Sample {
    Sample::Level(Scalar::Real(level))
}

/// The package's temperature: its value, its source and whether that is
/// the second best.
fn shown(state: &State) -> (Answer, &str, bool) {
    let value = &state.snapshot().values.of(Metric::CpuTemperaturePackage)[0];
    (value.answer, value.source.as_str(), value.is_fallback)
}

#[test]
fn the_best_source_is_shown_and_the_next_one_stands_in() {
    let mut state = state();
    state.set_catalog(AdapterId::Hwmon, catalog(vec![temperature("core", 0)]));
    state.set_catalog(AdapterId::Thermal, catalog(vec![temperature("zone", 1)]));
    let is = |level| Ok(Scalar::Real(level));
    read(&mut state, AdapterId::Thermal, SECOND, &[Ok(level(50.0))]);
    assert_eq!(
        shown(&state),
        (is(50.0), "zone", true),
        "the first there is"
    );
    read(&mut state, AdapterId::Hwmon, SECOND, &[Ok(level(51.0))]);
    assert_eq!(shown(&state), (is(51.0), "core", false));
    read(
        &mut state,
        AdapterId::Thermal,
        2 * SECOND,
        &[Ok(level(52.0))],
    );
    assert_eq!(shown(&state).1, "core");

    read(
        &mut state,
        AdapterId::Hwmon,
        2 * SECOND,
        &[Err(Missing::Failed)],
    );
    assert_eq!(shown(&state), (Err(Missing::Failed), "core", false));
    read(
        &mut state,
        AdapterId::Thermal,
        3 * SECOND,
        &[Ok(level(53.0))],
    );
    assert_eq!(shown(&state), (is(53.0), "zone", true));
    read(
        &mut state,
        AdapterId::Hwmon,
        3 * SECOND,
        &[Err(Missing::Failed)],
    );
    assert_eq!(shown(&state).1, "zone", "a reason replaces no value");
    read(&mut state, AdapterId::Hwmon, 4 * SECOND, &[Ok(level(54.0))]);
    assert_eq!(shown(&state), (is(54.0), "core", false));

    // The better one is heard no more: it stands until it is too old.
    read(
        &mut state,
        AdapterId::Thermal,
        6 * SECOND,
        &[Ok(level(56.0))],
    );
    assert_eq!(shown(&state).1, "core");
    read(
        &mut state,
        AdapterId::Thermal,
        7 * SECOND,
        &[Ok(level(57.0))],
    );
    assert_eq!(shown(&state), (is(57.0), "zone", true));
}

#[test]
fn the_last_value_stands_beside_the_reason_there_is_none() {
    let mut state = state();
    state.set_catalog(AdapterId::Hwmon, catalog(vec![temperature("core", 0)]));
    read(&mut state, AdapterId::Hwmon, SECOND, &[Ok(level(51.0))]);
    read(
        &mut state,
        AdapterId::Hwmon,
        2 * SECOND,
        &[Err(Missing::Failed)],
    );
    read(
        &mut state,
        AdapterId::Hwmon,
        3 * SECOND,
        &[Err(Missing::TimedOut)],
    );
    let value = &state.snapshot().values.of(Metric::CpuTemperaturePackage)[0];
    assert_eq!(value.answer, Err(Missing::TimedOut));
    let last = LastGood {
        value: Scalar::Real(51.0),
        read_ns: SECOND,
    };
    assert_eq!(value.last_good, Some(last));
    assert_eq!((value.read_ns, value.stale_ns), (3 * SECOND, 6 * SECOND));
}

/// A reader that starts again, or a device beside it that comes or goes,
/// costs no source its rate.
#[test]
fn a_counter_goes_on_through_a_new_catalog() {
    let mut state = state();
    let rate = |state: &State| state.snapshot().values.of(Metric::NetRxBps)[0].answer;
    state.set_catalog(AdapterId::Network, catalog(vec![received("a")]));
    read(
        &mut state,
        AdapterId::Network,
        SECOND,
        &[Ok(Sample::Count(100))],
    );
    assert_eq!(rate(&state), Err(Missing::Warmup));
    let mut moved = catalog(vec![temperature("new", 0), received("a")]);
    moved.sources[0].group = ReadGroup::Interfaces;
    state.set_catalog(AdapterId::Network, moved);
    let samples = [Ok(level(1.0)), Ok(Sample::Count(700))];
    read(&mut state, AdapterId::Network, 3 * SECOND, &samples);
    assert_eq!(rate(&state), Ok(Scalar::Real(300.0)));
    // A reading that failed is no new start either.
    read(
        &mut state,
        AdapterId::Network,
        4 * SECOND,
        &[Ok(level(1.0)), Err(Missing::Failed)],
    );
    let samples = [Ok(level(1.0)), Ok(Sample::Count(900))];
    read(&mut state, AdapterId::Network, 5 * SECOND, &samples);
    assert_eq!(rate(&state), Ok(Scalar::Real(100.0)));
}

/// The row of a CPU tells every share of its time.
#[test]
fn a_place_that_tells_several_series_keeps_each_through_a_new_catalog() {
    let mut state = state();
    let metrics = [Metric::CpuUtilizationUser, Metric::CpuUtilizationSystem];
    let sources = metrics.map(|metric| {
        let series = Series::new(metric, CPU, SCOPE_HOST);
        source("cpu:row", series, ReadGroup::Cpu, 0)
    });
    let shares = |user: u64, system: u64, whole: u64| {
        [user, system].map(|part| Ok(Sample::Share { part, whole }))
    };
    let procfs = AdapterId::Procfs;
    state.set_catalog(procfs, catalog(sources.to_vec()));
    read(&mut state, procfs, SECOND, &shares(10, 5, 100));
    let mut more = catalog(sources.to_vec());
    more.sources.push(received("new"));
    state.set_catalog(procfs, more);
    read(&mut state, procfs, 2 * SECOND, &shares(60, 25, 200));
    let told = metrics.map(|metric| state.snapshot().values.of(metric)[0].answer);
    assert_eq!(told, [50.0, 20.0].map(|percent| Ok(Scalar::Real(percent))));
}

/// An interface that got the name of one that went is another one.
#[test]
fn what_comes_back_is_counted_from_its_start() {
    let mut state = state();
    let network = AdapterId::Network;
    state.set_catalog(network, catalog(vec![received("a")]));
    for (second, sample, expected) in [
        (1, Ok(Sample::Count(100)), Err(Missing::Warmup)),
        (2, Err(Missing::Removed), Err(Missing::Removed)),
        (3, Ok(Sample::Count(900)), Err(Missing::Warmup)),
        (4, Ok(Sample::Count(950)), Ok(Scalar::Real(50.0))),
    ] {
        read(&mut state, network, second * SECOND, &[sample]);
        let rate = state.snapshot().values.of(Metric::NetRxBps)[0].answer;
        assert_eq!(rate, expected, "second {second}");
    }
}

/// An idle CPU has no frequency to tell, however often it is asked.
#[test]
fn a_source_that_says_nothing_is_not_waited_for() {
    let mut state = state();
    let network = AdapterId::Network;
    let series = Series::new(Metric::CpuFrequencyCurrent, "cpu.core.0", "core:0");
    let silent = source("frequency", series, ReadGroup::Interfaces, 0);
    let mut sources = vec![received("a"), silent];
    state.set_catalog(network, catalog(sources.clone()));
    assert!(!state.is_complete(network), "nothing was read yet");
    for (second, is_complete) in [(1, false), (2, true)] {
        let counted = [Ok(Sample::Count(second))];
        read(&mut state, network, second * SECOND, &counted);
        assert_eq!(state.is_complete(network), is_complete, "second {second}");
    }
    let series = Series::new(Metric::NetTxBps, "netif:a", "interface");
    sources.push(source("new", series, ReadGroup::Interfaces, 0));
    state.set_catalog(network, catalog(sources));
    assert!(!state.is_complete(network), "a new one was never read");
}

#[test]
fn what_is_gone_takes_its_values_with_it() {
    let mut state = state();
    let interface = Entity::new("netif:a", EntityKind::NetworkInterface, "eno1");
    let mut found = catalog(vec![received("a"), temperature("zone", 1)]);
    found.entities = vec![interface.with("ifname", "eno1")];
    state.set_catalog(AdapterId::Network, found);
    let mut hwmon = catalog(vec![temperature("core", 0)]);
    hwmon.entities = vec![Entity::new("netif:a", EntityKind::Sensor, "x").with("speed", "9")];
    state.set_catalog(AdapterId::Hwmon, hwmon);
    let described = state.snapshot().entity(&"netif:a".into()).cloned();
    let described = described.map(|part| (part.name, part.attributes.len()));
    assert_eq!(
        described,
        Some(("x".to_owned(), 2)),
        "the first describes it"
    );
    let samples = [Ok(Sample::Count(1)), Ok(level(50.0))];
    read(&mut state, AdapterId::Network, SECOND, &samples);
    read(&mut state, AdapterId::Hwmon, SECOND, &[Ok(level(51.0))]);
    state.set_catalog(AdapterId::Network, Catalog::default());
    assert_eq!(state.snapshot().values.of(Metric::NetRxBps), []);
    assert_eq!(shown(&state).1, "core", "another adapter's value stays");
    state.set_catalog(AdapterId::Hwmon, Catalog::default());
    assert_eq!(state.snapshot().values.iter().count(), 0);
    assert_eq!(state.snapshot().entities.len(), 0);
    // What the thread read just before it heard of it.
    let mut late = Readings::new(ReadGroup::Interfaces, 2 * SECOND);
    late.values.push(Reading {
        source: 0,
        sample: Ok(Sample::Count(1)),
    });
    state.apply(AdapterId::Network, late);
    assert_eq!(state.snapshot().values.iter().count(), 0);
}

/// GB10 tells its clusters only; a sensor of the package itself would win.
#[test]
fn a_package_without_a_sensor_has_what_its_clusters_tell() {
    let mut state = state();
    let cluster = |scope: &str| {
        let series = Series::new(Metric::CpuTemperatureCluster, PACKAGE, scope);
        source(scope, series, ReadGroup::Zones, 0)
    };
    let zones = ["cluster:0e", "cluster:0p", "cluster:1e", "cluster:1p"].map(cluster);
    state.set_catalog(AdapterId::Thermal, catalog(zones.into()));
    let celsius = [
        Ok(level(40.0)),
        Ok(level(61.0)),
        Ok(level(41.0)),
        Ok(level(60.0)),
    ];
    read(&mut state, AdapterId::Thermal, SECOND, &celsius);
    state.settle(SECOND);
    assert_eq!(shown(&state), (Ok(Scalar::Real(61.0)), "cluster:0e", false));
    state.set_catalog(AdapterId::Hwmon, catalog(vec![temperature("core", 3)]));
    read(&mut state, AdapterId::Hwmon, SECOND, &[Ok(level(70.0))]);
    state.settle(SECOND);
    assert_eq!(shown(&state).1, "core");
    assert_eq!(state.snapshot().revision, 2);
}

fn with_processes() -> State {
    let mut state = state();
    let host = Entity::new(HOST, EntityKind::Host, "node").with(attributes::CLK_TCK, "100");
    let procfs = Catalog {
        entities: vec![host],
        ..Catalog::default()
    };
    state.set_catalog(AdapterId::Procfs, procfs);
    let gpu = Catalog {
        entities: vec![Entity::new(GPU, EntityKind::Gpu, "RTX")],
        ..Catalog::default()
    };
    state.set_catalog(AdapterId::Nvml, gpu);
    state
}

fn processes(state: &mut State, at_ns: u64, cpu_ticks: u64) {
    let mut readings = Readings::new(ReadGroup::Process, at_ns);
    readings.processes.push(ProcessFacts {
        pid: Pid::new(7).unwrap(),
        start_ticks: 1,
        name: "train".to_owned(),
        command: String::new(),
        uid: None,
        state: None,
        cpu_ticks,
        rss_bytes: None,
        descendants: None,
    });
    state.apply(AdapterId::Procfs, readings);
}

fn list(state: &mut State, at_ns: u64, processes: Result<u64, Missing>) {
    let mut readings = Readings::new(ReadGroup::GpuProcess, at_ns);
    readings.gpu_lists.push(GpuProcessList {
        gpu: GPU.into(),
        processes: processes.map(|bytes| {
            vec![GpuProcess {
                pid: Pid::new(7).unwrap(),
                usage: GpuUsageKind::Compute,
                memory_bytes: Some(bytes),
                utilization_percent: None,
                encoder_percent: None,
                decoder_percent: None,
            }]
        }),
    });
    state.apply(AdapterId::Nvml, readings);
}

/// What the only process of the table uses: CPU and GPU memory.
fn used(state: &State) -> (Option<f64>, Option<u64>) {
    let row = &state.snapshot().processes.rows[0];
    let held = row.gpus.first().and_then(|link| link.memory_bytes);
    (row.cpu_percent, held)
}

#[test]
fn processes_and_the_lists_of_the_gpus_make_one_table() {
    let mut state = with_processes();
    processes(&mut state, SECOND, 100);
    state.settle(SECOND);
    assert_eq!(used(&state), (None, None));
    list(&mut state, 2 * SECOND, Ok(5));
    state.settle(2 * SECOND);
    assert_eq!(used(&state), (None, Some(5)), "a list alone is news too");
    processes(&mut state, 3 * SECOND, 300);
    list(&mut state, 3 * SECOND, Err(Missing::Failed));
    state.settle(3 * SECOND);
    assert_eq!(used(&state), (Some(100.0), Some(5)), "one list was missed");
    state.settle(5 * SECOND);
    assert_eq!(used(&state), (Some(100.0), None), "it is too old now");
    list(&mut state, 6 * SECOND, Ok(6));
    state.set_catalog(AdapterId::Nvml, Catalog::default());
    state.settle(6 * SECOND);
    assert_eq!(used(&state).1, None, "the GPU is gone");
}

#[test]
fn a_new_interval_begins_the_trends_again() {
    let mut state = state();
    let series = Series::new(Metric::CpuUtilizationTotal, CPU, SCOPE_HOST);
    let busy = source("busy", series.clone(), ReadGroup::Cpu, 0);
    state.set_catalog(AdapterId::Procfs, catalog(vec![busy]));
    for at in 1..4 {
        read(
            &mut state,
            AdapterId::Procfs,
            at * SECOND,
            &[Ok(level(5.0))],
        );
        state.settle(at * SECOND);
    }
    state.set_interval(1_000);
    assert_eq!(state.trends().trend(&series, 9).steps.len(), 8);
    state.set_interval(500);
    assert_eq!(state.trends().trend(&series, 9).steps.len(), 0);
    assert_eq!(state.snapshot().interval_ms, 500);
}

/// The value is of the whole beat; what was seen in between makes it finer
/// for the charts, and what the next beat says does not count on it.
#[test]
fn a_counter_is_told_piece_by_piece() {
    let mut state = state();
    state.set_catalog(AdapterId::Network, catalog(vec![received("a")]));
    let count = |count| Ok(Sample::Count(count));
    let told = |state: &State| {
        let value = state.snapshot().values.of(Metric::NetRxBps);
        let value = value[0].value.clone();
        let pieces = value.pieces.iter();
        let pieces: Vec<_> = pieces.map(|it| (it.until_ns, it.level)).collect();
        (value.answer, value.since_ns, pieces)
    };
    read(&mut state, AdapterId::Network, SECOND, &[count(0)]);
    assert_eq!(told(&state), (Err(Missing::Warmup), SECOND, vec![]));

    let mut beat = Readings::new(ReadGroup::Interfaces, 2 * SECOND);
    beat.values.push(Reading {
        source: 0,
        sample: count(900),
    });
    let look = |at_ns, samples| Moment {
        at_ns,
        values: vec![Reading {
            source: 0,
            sample: samples,
        }],
    };
    let half = SECOND + SECOND / 2;
    beat.earlier = vec![
        look(half, count(100)),
        look(half + 1, Err(Missing::Failed)),
        look(9 * SECOND, Err(Missing::Failed)),
    ];
    state.apply(AdapterId::Network, beat);
    let pieces = vec![(half, 200.0), (2 * SECOND, 1_600.0)];
    assert_eq!(told(&state), (Ok(Scalar::Real(900.0)), SECOND, pieces));

    read(&mut state, AdapterId::Network, 3 * SECOND, &[count(1_000)]);
    let expected = (Ok(Scalar::Real(100.0)), 2 * SECOND, vec![]);
    assert_eq!(told(&state), expected, "nobody looked in between");
    read(
        &mut state,
        AdapterId::Network,
        4 * SECOND,
        &[Err(Missing::Removed)],
    );
    read(&mut state, AdapterId::Network, 5 * SECOND, &[count(5)]);
    assert_eq!(told(&state), (Err(Missing::Warmup), 5 * SECOND, vec![]));
}

/// What a driver averaged by itself is of the time since the last reading,
/// not of the moment it was asked.
#[test]
fn a_mean_of_the_driver_is_of_the_time_before() {
    let mut state = state();
    let power = Series::new(Metric::GpuPowerDraw, GPU, SCOPE_GPU);
    let heat = Series::new(Metric::GpuTemperature, GPU, SCOPE_GPU);
    let sources = [("power", &power), ("heat", &heat)];
    let sources = sources.map(|(id, series)| source(id, series.clone(), ReadGroup::Gpu, 0));
    state.set_catalog(AdapterId::Nvml, catalog(sources.to_vec()));
    let mut since = |at_ns, power_draw: Result<Sample, Missing>| {
        let mut readings = Readings::new(ReadGroup::Gpu, at_ns);
        for (place, sample) in (0..).zip([power_draw, Ok(level(50.0))]) {
            readings.values.push(Reading {
                source: place,
                sample,
            });
        }
        state.apply(AdapterId::Nvml, readings);
        let values = &state.snapshot().values;
        [&power, &heat].map(|series| values.of(series.metric)[0].since_ns / SECOND)
    };
    assert_eq!(
        since(SECOND, Ok(level(300.0))),
        [1, 1],
        "of what, nobody knows"
    );
    assert_eq!(since(2 * SECOND, Ok(level(310.0))), [1, 2]);
    assert_eq!(since(3 * SECOND, Err(Missing::Failed)), [2, 3]);
    assert_eq!(
        since(4 * SECOND, Ok(level(310.0))),
        [4, 4],
        "one was missed"
    );
    assert_eq!(since(60 * SECOND, Ok(level(310.0))), [60, 60], "it slept");
}

/// The GPUs of the catalog count, not the ones that answered (D-106).
#[test]
fn the_total_power_waits_for_every_gpu() {
    let mut state = with_processes();
    let draw = Series::new(Metric::GpuPowerDraw, GPU, SCOPE_GPU);
    let package = Series::new(Metric::CpuPowerPackage, PACKAGE, "package:0");
    let rapl = source("rapl", package, ReadGroup::Energy, 0);
    state.set_catalog(AdapterId::Powercap, catalog(vec![rapl]));
    read(&mut state, AdapterId::Powercap, SECOND, &[Ok(level(40.0))]);
    state.settle(SECOND);
    let total = |state: &State| state.snapshot().values.of(Metric::HostPowerTotal)[0].answer;
    assert_eq!(total(&state), Err(Missing::NoInput));
    let mut nvml = catalog(vec![source("draw", draw, ReadGroup::Gpu, 0)]);
    nvml.entities = vec![Entity::new(GPU, EntityKind::Gpu, "RTX")];
    state.set_catalog(AdapterId::Nvml, nvml);
    read(&mut state, AdapterId::Nvml, SECOND, &[Ok(level(300.0))]);
    state.settle(SECOND);
    assert_eq!(total(&state), Ok(Scalar::Real(340.0)));
}
