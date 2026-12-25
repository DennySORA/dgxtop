//! Contract suite: every serialized Rust DTO must validate against the JSON
//! Schemas in `contracts/`, every example in `contracts/examples/` must parse
//! into the Rust type and re-serialize to a schema-valid document, and the
//! closed enum sets of the schemas must equal the Rust enums (AT02, AT40).

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

mod structure;

use std::path::PathBuf;

use dgxtop_core::canonical::{CanonicalSample, CanonicalValue};
use dgxtop_core::config::Config;
use dgxtop_core::identity::SourceId;
use dgxtop_core::metric::{CanonicalUnit, Scalar};
use dgxtop_core::observation::{
    AdapterManifest, IpcRequest, IpcRequestKind, Observation, ObservationBatch,
};
use dgxtop_core::quality::{Freshness, Quality, SampleKind, SelectionState};
use serde_json::{Value, json};

/// dgxtop's contracts: the JSON Schemas and, under `examples/`, documents
/// that follow them.
fn contracts_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../contracts")
}

fn load_json(relative: &str) -> Value {
    let path = contracts_dir().join(relative);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    serde_json::from_str(&text).unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn validator(schema_name: &str) -> jsonschema::Validator {
    jsonschema::options()
        .should_validate_formats(true)
        .build(&load_json(schema_name))
        .unwrap_or_else(|error| panic!("{schema_name} does not compile: {error}"))
}

#[track_caller]
fn assert_valid(schema_name: &str, instance: &Value) {
    let validator = validator(schema_name);
    let errors: Vec<String> = validator
        .iter_errors(instance)
        .map(|error| format!("{} at {}", error, error.instance_path()))
        .collect();
    assert!(
        errors.is_empty(),
        "{schema_name} rejected {instance}: {errors:#?}"
    );
}

#[track_caller]
fn assert_invalid(schema_name: &str, instance: &Value) {
    assert!(
        !validator(schema_name).is_valid(instance),
        "{schema_name} unexpectedly accepted {instance}"
    );
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("serializable contract value")
}

/// Example file -> (schema, parse into Rust, re-serialize, validate again).
macro_rules! example_round_trip {
    ($test:ident, $example:literal, $schema:literal, $ty:ty) => {
        #[test]
        fn $test() {
            let original = load_json(concat!("examples/", $example));
            assert_valid($schema, &original);
            let parsed: $ty = serde_json::from_value(original.clone())
                .unwrap_or_else(|error| panic!("{} does not parse: {error}", $example));
            let reencoded = to_value(&parsed);
            assert_valid($schema, &reencoded);
        }
    };
}

example_round_trip!(
    example_observation_cpu_package,
    "observation.cpu-package.json",
    "observation.schema.json",
    Observation
);
example_round_trip!(
    example_observation_conflicting,
    "observation.conflicting-source.json",
    "observation.schema.json",
    Observation
);
example_round_trip!(
    example_observation_batch,
    "observation-batch.partial.json",
    "observation-batch.schema.json",
    ObservationBatch
);
example_round_trip!(
    example_canonical_conflict,
    "canonical.conflict.json",
    "canonical.schema.json",
    CanonicalSample
);
/// D-88: the REF configuration, written by an earlier version, parses; dgxtop
/// writes it back without the retired keys and everything else as written.
#[test]
fn example_config_reference() {
    let original = load_json("examples/config.reference.json");
    assert_valid("config.schema.json", &original);
    let parsed = Config::from_json(&original.to_string()).unwrap();
    assert_eq!(
        parsed.retired_keys_present(),
        vec![
            "store.raw_candidate_seconds",
            "store.max_query_scan_records",
            "runtime.max_history_result_bytes",
            "viewer.redline_threshold_percent"
        ]
    );
    let reencoded = to_value(&parsed);
    assert_valid("config.schema.json", &reencoded);
    let mut expected = original;
    dgxtop_core::config::remove_retired_keys(&mut expected);
    assert_eq!(reencoded, expected);
}
example_round_trip!(
    example_ipc_request,
    "ipc-request.read.json",
    "ipc-request.schema.json",
    IpcRequest
);
example_round_trip!(
    example_adapter_manifest,
    "adapter-manifest.nvml.json",
    "adapter-manifest.schema.json",
    AdapterManifest
);

#[test]
fn display_module_example_matches_schema() {
    assert_valid(
        "display-module.schema.json",
        &load_json("examples/display-module.cpu.json"),
    );
}

#[test]
fn embedded_default_config_is_schema_valid() {
    assert_valid(
        "config.schema.json",
        &to_value(&Config::defaults().unwrap()),
    );
}

#[test]
fn canonical_units_match_schema_enum() {
    let schema = load_json("canonical.schema.json");
    let mut allowed: Vec<String> = schema["properties"]["unit"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap().to_owned())
        .collect();
    allowed.sort();
    let units = [
        CanonicalUnit::DegC,
        CanonicalUnit::Watts,
        CanonicalUnit::Bytes,
        CanonicalUnit::BytesPerSecond,
        CanonicalUnit::Percent,
        CanonicalUnit::MHz,
        CanonicalUnit::Count,
        CanonicalUnit::CountPerSecond,
        CanonicalUnit::Milliseconds,
        CanonicalUnit::Joules,
    ];
    let mut rust: Vec<String> = units
        .iter()
        .map(|unit| to_value(unit).as_str().unwrap().to_owned())
        .collect();
    rust.sort();
    assert_eq!(rust, allowed);
}

fn selected_value() -> CanonicalValue {
    CanonicalValue {
        key: serde_json::from_value(json!({
            "host_id":"demo-host","boot_id":"demo-boot","entity_id":"cpu.package.0",
            "metric_id":"cpu.temperature.package","scope":"package:0"
        }))
        .unwrap(),
        cycle_id: 42,
        source_id: Some(SourceId::new("hwmon:coretemp.0:temp1").unwrap()),
        source_generation: Some(1),
        unit: CanonicalUnit::DegC,
        value: Some(Scalar::from_f64(0.0).unwrap()),
        sample_kind: SampleKind::Measured,
        selection_state: SelectionState::Selected,
        quality: Quality::Verified,
        freshness: Freshness::Fresh,
        measurement_freshness: Freshness::Unknown,
        observed_boot_ns: None,
        read_finished_boot_ns: 42_000_000_000,
        policy_revision: 1,
        candidate_source_ids: vec![SourceId::new("thermal:x86_pkg_temp:zone2").unwrap()],
        reason_codes: vec![],
        eligible_for_history: true,
    }
}

#[test]
fn canonical_samples_follow_schema_conditionals() {
    let selected = selected_value();
    selected.validate().unwrap();
    assert_valid(
        "canonical.schema.json",
        &to_value(&CanonicalSample::commit(selected.clone(), 9, 43)),
    );

    let mut conflict = selected.clone();
    conflict.selection_state = SelectionState::Conflict;
    conflict.value = None;
    conflict.source_id = None;
    conflict.source_generation = None;
    conflict.eligible_for_history = false;
    conflict.validate().unwrap();
    assert_valid(
        "canonical.schema.json",
        &to_value(&CanonicalSample::commit(conflict, 9, 43)),
    );

    // A value carried by a conflict is rejected by both Rust and the schema.
    let mut broken = selected;
    broken.selection_state = SelectionState::Conflict;
    assert!(broken.validate().is_err());
    assert_invalid(
        "canonical.schema.json",
        &to_value(&CanonicalSample::commit(broken, 9, 43)),
    );
}

#[test]
fn ipc_requests_for_every_kind_are_schema_valid() {
    let mut request: IpcRequest =
        serde_json::from_value(load_json("examples/ipc-request.read.json")).unwrap();
    assert_valid("ipc-request.schema.json", &to_value(&request));
    for kind in [IpcRequestKind::Discover, IpcRequestKind::Shutdown] {
        request.kind = kind;
        request.source_slots.clear();
        request.validate().unwrap();
        assert_valid("ipc-request.schema.json", &to_value(&request));
    }
}

#[test]
fn u64_values_are_decimal_strings_up_to_max() {
    let mut observation: Observation =
        serde_json::from_value(load_json("examples/observation.cpu-package.json")).unwrap();
    observation.value = Some(Scalar::from_u64(u64::MAX));
    observation.cycle_id = u64::MAX;
    let encoded = to_value(&observation);
    assert_eq!(encoded["value"]["value"], "18446744073709551615");
    assert_valid("observation.schema.json", &encoded);
    let back: Observation = serde_json::from_value(encoded).unwrap();
    assert_eq!(back.value.unwrap().as_u64(), Some(u64::MAX));

    let mut overflow = load_json("examples/observation.cpu-package.json");
    overflow["cycle_id"] = json!("18446744073709551616");
    assert!(serde_json::from_value::<Observation>(overflow).is_err());
}

#[test]
fn unknown_fields_are_rejected_by_rust_and_schema() {
    let mut config = load_json("examples/config.reference.json");
    config["runtime"]["turbo"] = json!(true);
    assert_invalid("config.schema.json", &config);
    assert!(Config::from_json(&config.to_string()).is_err());
}

#[test]
fn failed_reads_carry_null_values_in_both_layers() {
    let batch = load_json("examples/observation-batch.partial.json");
    let parsed: ObservationBatch = serde_json::from_value(batch).unwrap();
    let failed = &parsed.records[1];
    assert!(failed.value.is_none());
    let mut zero_filled = to_value(failed);
    zero_filled["value"] = json!({"type": "f64", "value": 0.0});
    assert_invalid("observation.schema.json", &zero_filled);
    assert!(
        serde_json::from_value::<Observation>(zero_filled)
            .unwrap()
            .validate()
            .is_err()
    );
}

#[test]
fn every_schema_compiles() {
    for name in [
        "adapter-manifest.schema.json",
        "canonical.schema.json",
        "config.schema.json",
        "display-module.schema.json",
        "ipc-request.schema.json",
        "observation-batch.schema.json",
        "observation.schema.json",
    ] {
        let _ = validator(name);
    }
}
