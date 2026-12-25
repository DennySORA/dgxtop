//! Replay adapter and fixture validation integration tests.
// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

#[expect(dead_code, reason = "each suite uses its part of the shared helpers")]
#[path = "fixtures/adapters_c/support.rs"]
mod support;

use std::path::Path;

use dgxtop_adapters::replay::{
    self, FaultKind, FixtureFault, FixtureSample, FixtureSource, FixtureValue, ReplayAdapter,
    ReplayError, ReplayFixture,
};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::identity::{
    EntityId, MetricId, OriginId, OriginIdentity, OriginRelation, ProfileId, Scope, SourceId,
};
use dgxtop_core::metric::{NativeUnit, ids};
use dgxtop_core::observation::Isolation;
use dgxtop_core::ports::TelemetryPort;
use dgxtop_core::process_stat::ProcessStat;
use dgxtop_core::quality::{Namespace, Quality, RawKind, ReadStatus, SampleKind};
use dgxtop_core::testing::adapter_id;
use support::*;

/// Violation code of an invalid fixture; other errors have none.
const fn code_of(error: &ReplayError) -> Option<&'static str> {
    match error {
        ReplayError::Invalid(violation) => Some(violation.code),
        _ => None,
    }
}

const ADAPTER: &str = "replay";
const DEMO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures/replay/demo.json");
const PROCESS_ENTITY: &str = "process:pid:[1]:42:7";

fn fixture_source(
    id: &str,
    entity: &str,
    metric: &str,
    scope: &str,
    unit: &str,
    kind: RawKind,
    group: &str,
) -> FixtureSource {
    FixtureSource {
        source_id: SourceId::new(id).unwrap(),
        entity_id: EntityId::new(entity).unwrap(),
        metric_id: MetricId::new(metric).unwrap(),
        scope: Scope::new(scope).unwrap(),
        native_unit: NativeUnit::new(unit).unwrap(),
        raw_kind: kind,
        sample_kind: SampleKind::Replay,
        read_group: group.to_owned(),
        origin: OriginIdentity::unknown(),
        quality: Quality::Verified,
        profile_id: ProfileId::new("test-profile").unwrap(),
        profile_revision: 1,
        profile_rank: 0,
        driver: None,
        device_path: None,
        channel: None,
        label: None,
        counter_modulus: None,
        update_interval_ms: None,
        rows: false,
    }
}

fn sample(id: &str, value: FixtureValue) -> FixtureSample {
    FixtureSample::value(SourceId::new(id).unwrap(), value)
}

fn row(id: &str, value: u64) -> FixtureSample {
    let mut sample = sample(id, FixtureValue::U64(value));
    sample.entity_id = Some(EntityId::new(PROCESS_ENTITY).unwrap());
    sample.channel = Some("python3".to_owned());
    sample
}

/// Package temperature, a counter, a simulated `SoC` and a process row; 3 cycles.
fn base_fixture() -> ReplayFixture {
    let mut temperature = fixture_source(
        "hwmon:t:temp1",
        "cpu.package.0",
        ids::CPU_TEMPERATURE_PACKAGE,
        "package:0",
        "mdegC",
        RawKind::Gauge,
        "hwmon.fast",
    );
    temperature.origin = OriginIdentity::confirmed(OriginId::new("x86_pkg_therm:0").unwrap());
    let counter = fixture_source(
        "procfs:t:user",
        "cpu",
        ids::CPU_TIME_USER,
        "host",
        "ticks",
        RawKind::Counter,
        "procfs.cpu",
    );
    let mut soc = fixture_source(
        "thermal:t:soc",
        "soc",
        ids::SOC_TEMPERATURE,
        "soc",
        "mdegC",
        RawKind::Gauge,
        "thermal.fast",
    );
    soc.sample_kind = SampleKind::Simulated;
    soc.quality = Quality::Usable;
    let mut ticks = fixture_source(
        "procfs:process:cpu.ticks",
        "host",
        ids::PROCESS_CPU_TICKS,
        "process",
        "ticks",
        RawKind::Counter,
        "procfs.process",
    );
    ticks.rows = true;
    let mut soc_timeout =
        FixtureSample::status(SourceId::new("thermal:t:soc").unwrap(), ReadStatus::Timeout);
    soc_timeout.reasons.push("SYNTHETIC_TIMEOUT".to_owned());
    ReplayFixture {
        format: replay::FIXTURE_FORMAT.to_owned(),
        seed: 7,
        namespace_label: "unit".to_owned(),
        host_id: None,
        sampling_ms: 1000,
        simulated_latency_us: 0,
        entities: Vec::new(),
        sources: vec![temperature, counter, soc, ticks],
        cycles: vec![
            vec![
                sample("hwmon:t:temp1", FixtureValue::F64(68000.0)),
                sample("procfs:t:user", FixtureValue::U64(100)),
                sample("thermal:t:soc", FixtureValue::F64(42000.0)),
                row("procfs:process:cpu.ticks", 100),
            ],
            vec![
                sample("hwmon:t:temp1", FixtureValue::F64(69000.0)),
                sample("procfs:t:user", FixtureValue::U64(110)),
                soc_timeout,
                row("procfs:process:cpu.ticks", 200),
            ],
            vec![
                sample("hwmon:t:temp1", FixtureValue::F64(0.0)),
                sample("procfs:t:user", FixtureValue::U64(120)),
                row("procfs:process:cpu.ticks", 300),
            ],
        ],
        faults: Vec::new(),
    }
}

fn replay_adapter(
    fixture: &ReplayFixture,
    clock: &std::sync::Arc<dgxtop_core::testing::FakeClock>,
) -> ReplayAdapter {
    ReplayAdapter::from_fixture(fixture, adapter_id(ADAPTER), time(clock), &host()).unwrap()
}

fn read_group_records(
    adapter: &mut ReplayAdapter,
    group: &str,
    cycle: u64,
    clock: &std::sync::Arc<dgxtop_core::testing::FakeClock>,
) -> Vec<dgxtop_core::observation::Observation> {
    records(&read_all(
        adapter,
        ADAPTER,
        group,
        cycle,
        deadline(clock),
        &Vec::new(),
    ))
}

fn violation_of(fixture: &ReplayFixture) -> &'static str {
    fixture
        .validate()
        .expect_err("fixture must be rejected")
        .code
}

#[test]
fn validation_rejects_live_sample_kinds() {
    for live in [
        SampleKind::Measured,
        SampleKind::Derived,
        SampleKind::Estimated,
    ] {
        let mut fixture = base_fixture();
        fixture.sources[0].sample_kind = live;
        assert_eq!(violation_of(&fixture), "LIVE_SAMPLE_KIND");
        let clock = clock();
        let error =
            ReplayAdapter::from_fixture(&fixture, adapter_id(ADAPTER), time(&clock), &host())
                .err()
                .unwrap();
        assert_eq!(code_of(&error), Some("LIVE_SAMPLE_KIND"));
    }
}

/// A process sample may carry its stat as tags (D-86), exactly as the
/// encoder writes them; any other lower-case reason is rejected.
#[test]
fn validation_accepts_process_stat_tags_only_as_encoded() {
    let mut fixture = base_fixture();
    fixture.cycles[0][3].reasons = ProcessStat {
        rss_bytes: Some(4096),
        uid: Some(1000),
        ..ProcessStat::default()
    }
    .reason_codes();
    fixture.validate().unwrap();
    for reason in ["proc.rss:-1", "proc.rss:007", "lower_case"] {
        fixture.cycles[0][3].reasons = vec![reason.to_owned()];
        assert_eq!(violation_of(&fixture), "SAMPLE_REASON", "{reason}");
    }
}

#[test]
fn validation_rejects_unknown_metric_ids() {
    let mut fixture = base_fixture();
    fixture.sources[0].metric_id = MetricId::new("cpu.bogus.metric").unwrap();
    assert_eq!(violation_of(&fixture), "UNKNOWN_METRIC");
    let text = String::from_utf8(base_fixture().to_json_bytes().unwrap())
        .unwrap()
        .replace("cpu.temperature.package", "cpu.temperature.bogus");
    let error = ReplayFixture::from_json_slice(text.as_bytes()).unwrap_err();
    assert_eq!(code_of(&error), Some("UNKNOWN_METRIC"));
    let malformed = String::from_utf8(base_fixture().to_json_bytes().unwrap())
        .unwrap()
        .replace("cpu.temperature.package", "Not-A-Metric");
    assert_eq!(
        code_of(&ReplayFixture::from_json_slice(malformed.as_bytes()).unwrap_err()),
        Some("DECODE")
    );
}

#[test]
fn validation_rejects_oversize_inputs() {
    let sysfs = FakeSysfs::new("replay-oversize");
    let path = sysfs.path("/huge.json");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(replay::MAX_FIXTURE_BYTES + 1).unwrap();
    let error = ReplayFixture::load(&path).unwrap_err();
    assert_eq!(code_of(&error), Some("FILE_TOO_LARGE"));
    let bytes = vec![b' '; usize::try_from(replay::MAX_FIXTURE_BYTES).unwrap() + 1];
    assert_eq!(
        code_of(&ReplayFixture::from_json_slice(&bytes).unwrap_err()),
        Some("FILE_TOO_LARGE")
    );
    let missing = ReplayFixture::load(Path::new("/nonexistent/dgxtop/fixture.json")).unwrap_err();
    assert!(
        matches!(missing, ReplayError::Io { .. }),
        "I/O is an infrastructure error"
    );

    let mut too_many_sources = base_fixture();
    let template = too_many_sources.sources[1].clone();
    too_many_sources.sources = (0..=replay::MAX_SOURCES)
        .map(|index| FixtureSource {
            source_id: SourceId::new(format!("procfs:t:{index}")).unwrap(),
            ..template.clone()
        })
        .collect();
    too_many_sources.cycles = vec![Vec::new()];
    assert_eq!(violation_of(&too_many_sources), "TOO_MANY_SOURCES");

    let mut too_many_cycles = base_fixture();
    too_many_cycles.cycles = vec![Vec::new(); replay::MAX_CYCLES + 1];
    assert_eq!(violation_of(&too_many_cycles), "TOO_MANY_CYCLES");
}

#[test]
fn adapter_ids_and_manifests_stay_in_the_replay_namespace() {
    let clock = clock();
    let wrong =
        ReplayAdapter::from_fixture(&base_fixture(), adapter_id("hwmon"), time(&clock), &host());
    assert!(matches!(wrong, Err(ReplayError::NotReplayAdapter(_))));
    let adapter = ReplayAdapter::from_fixture(
        &base_fixture(),
        adapter_id("replay-3"),
        time(&clock),
        &host(),
    )
    .unwrap();
    assert_eq!(adapter.manifest().sample_namespace, Namespace::Replay);
    assert_eq!(adapter.manifest().isolation, Isolation::InProcessReplay);
    adapter.manifest().validate().unwrap();
}

#[test]
fn records_are_labelled_replay_and_stamped_with_the_current_clock() {
    let clock = clock();
    let mut adapter = replay_adapter(&base_fixture(), &clock);
    let (_, pages) = discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    let catalog = sources(&pages);
    assert_eq!(catalog.len(), 4);
    let temperature = source(&catalog, "hwmon:t:temp1");
    assert_eq!(temperature.read_group.as_str(), "hwmon.fast");
    assert_eq!(temperature.sample_kind, SampleKind::Replay);
    assert!(temperature.metric.is_some());
    assert!(
        source(&catalog, "procfs:process:cpu.ticks")
            .metric
            .is_none(),
        "rows have no single key"
    );

    clock.advance_ms(1_234);
    let now = clock.now_boot_ns();
    let readings = read_group_records(&mut adapter, "hwmon.fast", 0, &clock);
    assert_eq!(readings.len(), 1, "only the requested read group");
    let reading = &readings[0];
    assert_eq!(value_of(reading), 68000.0);
    assert_eq!(reading.sample_kind, SampleKind::Replay);
    assert_eq!(reading.reason_codes[0], "REPLAY_FIXTURE");
    assert_eq!(reading.read_started_boot_ns, now);
    assert_eq!(reading.read_finished_boot_ns, now);
    assert_eq!(
        reading.provenance.origin_relation,
        OriginRelation::Confirmed
    );
    assert_eq!(reading.key.host_id, host());

    let soc = read_group_records(&mut adapter, "thermal.fast", 0, &clock);
    assert_eq!(soc[0].sample_kind, SampleKind::Simulated);
    assert_eq!(soc[0].reason_codes[0], "SYNTHETIC_FIXTURE");
    assert_eq!(soc[0].quality, Quality::Usable);
}

#[test]
fn failed_samples_have_no_value_and_absent_samples_have_no_record() {
    let clock = clock();
    let mut adapter = replay_adapter(&base_fixture(), &clock);
    discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    let timeout = read_group_records(&mut adapter, "thermal.fast", 1, &clock);
    assert_eq!(timeout[0].read_status, ReadStatus::Timeout);
    assert!(timeout[0].value.is_none());
    assert!(
        timeout[0]
            .reason_codes
            .contains(&"SYNTHETIC_TIMEOUT".to_owned())
    );
    assert_eq!(
        read_group_records(&mut adapter, "thermal.fast", 2, &clock),
        [] as [dgxtop_core::observation::Observation; 0]
    );
    let zero = read_group_records(&mut adapter, "hwmon.fast", 2, &clock);
    assert_eq!(zero[0].read_status, ReadStatus::Ok);
    assert_eq!(
        value_of(&zero[0]),
        0.0,
        "0 is a value, not a missing sample"
    );
}

#[test]
fn cycles_wrap_and_counters_keep_increasing_across_loops() {
    let clock = clock();
    let mut adapter = replay_adapter(&base_fixture(), &clock);
    discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    let values: Vec<u64> = (0..8)
        .map(|cycle| {
            read_group_records(&mut adapter, "procfs.cpu", cycle, &clock)[0]
                .value
                .unwrap()
                .as_u64()
                .unwrap()
        })
        .collect();
    assert_eq!(values, vec![100, 110, 120, 130, 140, 150, 160, 170]);
    let gauges: Vec<f64> = [0, 3, 6]
        .iter()
        .map(|cycle| value_of(&read_group_records(&mut adapter, "hwmon.fast", *cycle, &clock)[0]))
        .collect();
    assert_eq!(gauges, vec![68000.0; 3], "gauges repeat per loop");
}

#[test]
fn removed_source_reads_removed_then_leaves_the_catalog() {
    let mut fixture = base_fixture();
    fixture.faults.push(FixtureFault {
        cycle: 1,
        read_group: None,
        kind: FaultKind::RemoveSource {
            source_id: SourceId::new("hwmon:t:temp1").unwrap(),
        },
    });
    let clock = clock();
    let mut adapter = replay_adapter(&fixture, &clock);
    let (generation, _) = discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    assert_eq!(
        read_group_records(&mut adapter, "hwmon.fast", 0, &clock)[0].read_status,
        ReadStatus::Ok
    );
    let removed = read_group_records(&mut adapter, "hwmon.fast", 1, &clock);
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].read_status, ReadStatus::Removed);
    assert!(removed[0].value.is_none());
    let (next, pages) = discover(&mut adapter, ADAPTER, generation, deadline(&clock));
    assert!(next > generation);
    assert_eq!(
        pages.last().unwrap().removed_sources,
        vec![SourceId::new("hwmon:t:temp1").unwrap()]
    );
    assert_eq!(
        read_group_records(&mut adapter, "hwmon.fast", 2, &clock),
        [] as [dgxtop_core::observation::Observation; 0]
    );
    assert_eq!(
        read_group_records(&mut adapter, "hwmon.fast", 3, &clock),
        [] as [dgxtop_core::observation::Observation; 0]
    );
}

#[test]
fn generation_change_bumps_generations_once_per_cycle() {
    let mut fixture = base_fixture();
    fixture.faults.push(FixtureFault {
        cycle: 1,
        read_group: None,
        kind: FaultKind::GenerationChange,
    });
    let clock = clock();
    let mut adapter = replay_adapter(&fixture, &clock);
    let (generation, _) = discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    assert_eq!(
        read_group_records(&mut adapter, "hwmon.fast", 0, &clock)[0]
            .provenance
            .generation,
        1
    );
    let bumped = read_group_records(&mut adapter, "hwmon.fast", 1, &clock);
    assert_eq!(bumped[0].provenance.generation, 2);
    assert!(
        bumped[0]
            .reason_codes
            .contains(&"REPLAY_GENERATION_CHANGE".to_owned())
    );
    assert_eq!(
        read_group_records(&mut adapter, "procfs.cpu", 1, &clock)[0]
            .provenance
            .generation,
        2
    );
    let (next, pages) = discover(&mut adapter, ADAPTER, generation, deadline(&clock));
    assert!(next > generation);
    assert!(
        sources(&pages)
            .iter()
            .all(|descriptor| descriptor.generation == 2)
    );
    assert_eq!(
        read_group_records(&mut adapter, "hwmon.fast", 4, &clock)[0]
            .provenance
            .generation,
        3
    );
}

#[test]
fn large_groups_are_paged_consistently() {
    let mut fixture = base_fixture();
    let template = fixture.sources[0].clone();
    let mut cycle = Vec::new();
    for index in 0..300 {
        let id = format!("hwmon:t:extra{index}");
        fixture.sources.push(FixtureSource {
            source_id: SourceId::new(id.as_str()).unwrap(),
            origin: OriginIdentity::unknown(),
            scope: Scope::new(format!("package:{index}")).unwrap(),
            entity_id: EntityId::new(format!("cpu.package.{index}")).unwrap(),
            ..template.clone()
        });
        cycle.push(sample(&id, FixtureValue::F64(40000.0)));
    }
    fixture.cycles[0].extend(cycle);
    let clock = clock();
    let mut adapter = replay_adapter(&fixture, &clock);
    let pages = discover_all(&mut adapter, ADAPTER, 0, deadline(&clock));
    assert!(pages.len() >= 2);
    assert!(
        pages
            .iter()
            .all(|page| page.entities.len() + page.sources.len() <= 256)
    );
    let batches = read_all(
        &mut adapter,
        ADAPTER,
        "hwmon.fast",
        0,
        deadline(&clock),
        &Vec::new(),
    );
    assert_eq!(batches.len(), 2);
    assert_eq!(batches[0].records.len(), 256);
    assert_eq!(batches[0].error_code.as_deref(), Some("PAGE_CONTINUES"));
    assert_eq!(batches[1].records.len(), 45);
    assert!(!batches[1].continues());
}

#[test]
fn slot_selection_and_invalid_plans() {
    let clock = clock();
    let mut adapter = replay_adapter(&base_fixture(), &clock);
    let (_, pages) = discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    let slot = source(&sources(&pages), "procfs:t:user").slot;
    let selected = records(&read_all(
        &mut adapter,
        ADAPTER,
        "procfs.cpu",
        0,
        deadline(&clock),
        &[slot],
    ));
    assert_eq!(selected.len(), 1);
    let none = records(&read_all(
        &mut adapter,
        ADAPTER,
        "procfs.cpu",
        0,
        deadline(&clock),
        &[slot + 100],
    ));
    assert_eq!(none, [] as [dgxtop_core::observation::Observation; 0]);
    let unknown = adapter.read(&read_plan(
        ADAPTER,
        "fast",
        0,
        0,
        deadline(&clock),
        Vec::new(),
    ));
    assert_eq!(unknown.error_code.as_deref(), Some("UNKNOWN_READ_GROUP"));
    let expired = adapter.read(&read_plan(
        ADAPTER,
        "hwmon.fast",
        0,
        0,
        clock.now_boot_ns() - 1,
        Vec::new(),
    ));
    assert_eq!(expired.error_code.as_deref(), Some("DEADLINE_EXPIRED"));
    let other_group = records(&read_all(
        &mut adapter,
        ADAPTER,
        "nvml.fast",
        0,
        deadline(&clock),
        &Vec::new(),
    ));
    assert!(
        other_group.is_empty(),
        "known group without sources in this fixture"
    );
    adapter.shutdown();
    let after = adapter.read(&read_plan(
        ADAPTER,
        "hwmon.fast",
        1,
        0,
        deadline(&clock),
        Vec::new(),
    ));
    assert_eq!(after.error_code.as_deref(), Some("ADAPTER_SHUT_DOWN"));
}

#[test]
fn shipped_demo_fixture_loads_and_shows_package_soc_and_conflict() {
    let clock = clock();
    let fixture = ReplayFixture::load(Path::new(DEMO)).unwrap();
    assert_eq!(fixture.cycles.len(), 60);
    assert_eq!(
        fixture
            .host_id
            .as_ref()
            .map(dgxtop_core::identity::HostId::as_str),
        Some("demo-host")
    );
    assert_eq!(
        ReplayFixture::from_json_slice(&fixture.to_json_bytes().unwrap()).unwrap(),
        fixture
    );
    let mut adapter =
        ReplayAdapter::from_path(Path::new(DEMO), adapter_id(ADAPTER), time(&clock), &host())
            .unwrap();
    let (_, pages) = discover(&mut adapter, ADAPTER, 0, deadline(&clock));
    let catalog = sources(&pages);
    assert!(
        catalog
            .iter()
            .all(|descriptor| descriptor.sample_kind == SampleKind::Simulated)
    );

    let hwmon = read_group_records(&mut adapter, "hwmon.fast", 0, &clock);
    let thermal = read_group_records(&mut adapter, "thermal.fast", 0, &clock);
    let package = record(&hwmon, "hwmon:coretemp@platform/coretemp.0:temp1");
    let alias = record(&thermal, "thermal:x86_pkg_temp:temp");
    let soc = record(&thermal, "thermal:soc_thermal:temp");
    assert_eq!(value_of(package), 68000.0);
    assert_eq!(value_of(soc), 42000.0);
    assert_eq!(package.key, alias.key);
    assert_eq!(package.provenance.origin_id, alias.provenance.origin_id);
    assert_ne!(
        package.key, soc.key,
        "package and SoC are different MetricKeys"
    );
    let package_one = record(&hwmon, "hwmon:coretemp@platform/coretemp.1:temp1");
    let bmc = record(&hwmon, "hwmon:demo-bmc@platform/ipmi_bmc.0:temp3");
    assert_eq!(package_one.key, bmc.key);
    assert_ne!(package_one.provenance.origin_id, bmc.provenance.origin_id);
    assert_eq!(bmc.provenance.origin_relation, OriginRelation::Confirmed);
    assert!(
        (value_of(package_one) - value_of(bmc)).abs() > 8000.0,
        "conflict example"
    );
    assert!(
        hwmon
            .iter()
            .all(|reading| reading.reason_codes[0] == "SYNTHETIC_FIXTURE")
    );

    let gpu_rows = read_group_records(&mut adapter, "nvml.process", 0, &clock);
    assert_eq!(gpu_rows.len(), 2);
    assert!(
        gpu_rows
            .iter()
            .all(|reading| reading.key.entity_id.as_str().starts_with("gpupid:"))
    );
    for group in [
        "procfs.cpu",
        "procfs.memory",
        "procfs.disk",
        "network.fast",
        "filesystem.capacity",
        "nvml.fast",
        "nvml.slow_health",
        "powercap.fast",
        "procfs.process",
    ] {
        assert!(
            !read_group_records(&mut adapter, group, 0, &clock).is_empty(),
            "{group}"
        );
    }
}

#[test]
fn fixture_values_round_trip_numbers_and_decimal_strings() {
    let json = br#"[68000.0, 42, "18446744073709551615"]"#;
    let values: Vec<FixtureValue> = serde_json::from_slice(json).unwrap();
    assert_eq!(
        values,
        vec![
            FixtureValue::F64(68000.0),
            FixtureValue::F64(42.0),
            FixtureValue::U64(u64::MAX)
        ]
    );
    assert_eq!(
        serde_json::to_string(&values).unwrap(),
        r#"[68000.0,42.0,"18446744073709551615"]"#
    );
    assert!(serde_json::from_slice::<FixtureValue>(b"9007199254740993").is_err());
    assert!(serde_json::from_slice::<FixtureValue>(br#""01""#).is_err());
}
