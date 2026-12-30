//! What the program answers in the shell, and what it refuses.

use std::path::Path;

use serde_json::{Value, json};

use crate::home::{DEMO, Home, NOTHING};

impl Home {
    /// What it prints when all is well.
    fn answer(&self, arguments: &[&str]) -> String {
        let output = self.run(arguments);
        assert!(output.status.success(), "{arguments:?}: {output:?}");
        assert_eq!(output.stderr, b"", "{arguments:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    /// What it prints, and tells beside it, when the user can set something
    /// right.
    fn refusal(&self, arguments: &[&str]) -> (String, String) {
        let output = self.run(arguments);
        assert_eq!(output.status.code(), Some(2), "{arguments:?}: {output:?}");
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (text(output.stdout), text(output.stderr))
    }
}

/// `install.sh` and the release look for these lines.
#[test]
fn the_version_is_told() {
    let home = Home::new("version");
    let version = format!("dgxtop {}\n", env!("CARGO_PKG_VERSION"));
    assert_eq!(home.answer(&["--version"]), version);
    let told = home.answer(&["--version", "--verbose"]);
    assert!(told.starts_with(&version), "{told}");
    let target = format!("\ntarget: {}-unknown-linux-gnu\n", std::env::consts::ARCH);
    assert!(told.contains(&target), "{told}");
    let sqlite = told.lines().find(|line| line.starts_with("sqlite: "));
    assert!(sqlite.unwrap().ends_with("(runtime gate >= 3.51.3: ok)"));
}

/// Whether `told` has a line for the setting `name` that says `value`.
fn says(told: &str, name: &str, value: &str) -> bool {
    let mut values = told.lines().filter_map(|line| line.strip_prefix(name));
    values.any(|rest| rest.starts_with(' ') && rest.trim_start() == value)
}

#[test]
fn the_settings_are_told_with_what_does_not_fit() {
    let home = Home::new("settings");
    let told = home.answer(&["--check-config"]);
    assert!(told.contains("none yet: the defaults hold"), "{told}");
    assert!(says(&told, "sampling.interval_ms", "1000"), "{told}");
    assert_eq!(home.files(), NOTHING);

    // As an earlier dgxtop left it. Names that are gone are nobody's
    // mistake.
    home.configure(
        r#"{"schema_version": 2, "revision": 41,
            "sampling": {"interval_ms": 5000, "stale_factor": 3},
            "actions": {"allow_force": false, "confirmation_ttl_ms": 10000},
            "viewer": {"folded": ["history.host_power", "history.gpu_power"], "fps": 4}}"#,
    );
    let told = home.answer(&["--check-config", "-i", "0.5", "--no-gpu"]);
    for (name, value) in [
        ("sampling.interval_ms", "500 (for this run; saved: 5000)"),
        ("sampling.gpu_enabled", "false (for this run; saved: true)"),
        ("actions.allow_force", "false"),
        ("viewer.folded", "history.gpu_power"),
        ("viewer.theme", "dark"),
    ] {
        assert!(says(&told, name, value), "{name} is {value}: {told}");
    }
    assert!(!told.contains("ignored"), "{told}");

    home.configure(r#"{"sampling": {"interval_ms": 5}, "viewer": {"theme": "green"}}"#);
    let (told, _) = home.refusal(&["--check-config"]);
    let why = "sampling.interval_ms: 5 is not a number from 100 to 60000, so 1000 holds";
    assert!(told.contains(why), "{told}");
    assert!(says(&told, "sampling.interval_ms", "1000"), "{told}");
    assert!(says(&told, "viewer.theme", "green"), "{told}");
    assert_eq!(home.files(), [home.settings()], "it only looks");
}

/// A script gets no answer that is none.
#[test]
fn what_cannot_be_is_refused() {
    let home = Home::new("refused");
    home.configure("{\n  oops\n}");
    let unreadable = home.settings().display().to_string();
    for (arguments, why) in [
        (&["--interval", "0.01"][..], "--interval must be"),
        (&["--theme", "neon"], "--theme must be one of"),
        (&["--config", "relative.json"], "path error: "),
        (&["--replay", "/no/such/file"], "--replay /no/such/file: "),
        (&["--redact"], "--snapshot-json"),
        (
            &["--snapshot-json", "--check-config"],
            "cannot be used with",
        ),
        (
            &["--snapshot-json", "--state-dir", "/x"],
            "cannot be used with",
        ),
        (&["--check-config"], &unreadable),
        (&["--snapshot-json"], "line 2 column 3"),
    ] {
        let (printed, told) = home.refusal(arguments);
        assert_eq!(printed, "", "{arguments:?}");
        assert!(told.contains(why), "{arguments:?}: {told}");
    }
    assert_eq!(home.files(), [home.settings()]);
}

fn list<'a>(document: &'a Value, name: &str) -> &'a [Value] {
    document[name].as_array().unwrap()
}

fn metric<'a>(document: &'a Value, name: &str) -> &'a Value {
    let mut metrics = list(document, "metrics").iter();
    metrics.find(|metric| metric["metric"] == name).unwrap()
}

/// D-140. Everything of the program but the screen is in it: the readers,
/// the state and what they make of a second reading.
#[test]
fn a_snapshot_is_one_document_and_leaves_nothing_behind() {
    let home = Home::new("snapshot");
    let snapshot = ["--snapshot-json", "--interval", "0.2", "--replay", DEMO];
    let text = home.answer(&snapshot);
    let document: Value = serde_json::from_str(&text).unwrap();
    for (name, value) in [
        ("format", json!("dgxtop-snapshot/1")),
        ("dgxtop_version", json!(env!("CARGO_PKG_VERSION"))),
        ("namespace", json!("replay")),
        ("interval_ms", json!(200)),
        ("processes_truncated", json!(false)),
        ("redacted", json!(false)),
    ] {
        assert_eq!(document[name], value, "{name}");
    }
    let [reader] = list(&document, "adapters") else {
        panic!("one recording: {:?}", document["adapters"]);
    };
    assert_eq!(
        (&reader["id"], &reader["state"]),
        (&json!("replay"), &json!("healthy"))
    );

    // Only a second reading gives a rate.
    let rate = metric(&document, "disk.read.bytes_per_second");
    assert!(rate["value"].as_f64() > Some(0.0), "{rate}");
    assert_eq!(rate["stale"], false, "{rate}");
    let gpu = &metric(&document, "gpu.temperature")["entity"];
    let mut entities = list(&document, "entities").iter();
    let named = entities.find(|entity| entity["id"] == *gpu).unwrap();
    assert_eq!(
        (&named["kind"], &named["name"]),
        (&json!("gpu"), &json!("Demo GPU 0"))
    );
    let processes = list(&document, "processes");
    let mut pids: Vec<&Value> = processes.iter().map(|process| &process["pid"]).collect();
    pids.sort_by_key(|pid| pid.as_i64());
    assert_eq!(pids, [&json!(4242), &json!(5150)]);
    for process in processes {
        assert!(
            process["gpus"][0]["memory_bytes"].as_u64() > Some(0),
            "{process}"
        );
        assert!(process.get("command").is_none(), "it may hold a secret");
    }

    // One to share tells as much and names nobody (D-145).
    let shared = home.answer(&[&snapshot[..], &["--redact"]].concat());
    for name in [
        "5e1d0a2c-0000-4000-8000-000000000001",
        "eno1",
        "python3",
        "torchrun",
    ] {
        assert!(text.contains(name) && !shared.contains(name), "{name}");
    }
    let shared: Value = serde_json::from_str(&shared).unwrap();
    assert_eq!(shared["redacted"], true);
    for name in ["metrics", "entities", "processes"] {
        assert_eq!(
            list(&shared, name).len(),
            list(&document, name).len(),
            "{name}"
        );
    }
    assert_eq!(home.files(), NOTHING);
}

/// It only reads: /proc, /sys, the file systems and the GPUs.
#[test]
#[ignore = "reads this machine: just hardware"]
fn hardware_every_adapter_reads_this_machine() {
    let home = Home::new("hardware");
    let has_gpu = Path::new("/dev/nvidia0").exists();
    let document: Value = serde_json::from_str(&home.answer(&["--snapshot-json"])).unwrap();
    let found: Value = serde_json::from_str(&home.answer(&["--diagnostics-json"])).unwrap();
    for adapters in [list(&document, "adapters"), list(&found, "adapters")] {
        assert_eq!(adapters.len(), 7, "{adapters:?}");
        for adapter in adapters {
            let is_there = has_gpu || adapter["id"] != "nvml";
            assert!(!is_there || adapter["state"] == "healthy", "{adapter}");
        }
    }
    for (name, is_there) in [
        ("cpu.utilization.total", true),
        ("memory.used", true),
        ("network.rx.bytes_per_second", true),
        ("filesystem.used", true),
        ("gpu.utilization.compute", has_gpu),
    ] {
        let metrics = list(&document, "metrics").iter();
        let values =
            metrics.filter(|metric| metric["metric"] == name && metric["value"].is_number());
        assert_eq!(values.count() > 0, is_there, "{name}");
    }
    assert_eq!(home.files(), NOTHING);
}
