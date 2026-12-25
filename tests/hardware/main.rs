//! Hardware suite (run with `-- --ignored hardware_`): the program itself
//! reads this machine, its GPUs and file systems through the child
//! processes, and writes down what it found. It only reads.

// A test-only crate: its helpers may unwrap and panic, so a broken fixture
// fails loudly (`allow-*-in-tests` reaches the whole crate).
#![cfg(test)]

use std::path::Path;
use std::process::Command;

use dgxtop_core::naming::adapters;
use serde_json::Value;

#[test]
#[ignore = "hardware: reads this machine's /proc, /sys, file systems and GPUs"]
fn hardware_every_adapter_reads_this_machine() {
    let has_gpu = Path::new("/dev/nvidia0").exists();
    let home = std::env::temp_dir().join(format!("dgxtop-hardware-{}", std::process::id()));
    let output = Command::new(env!("CARGO_BIN_EXE_dgxtop"))
        .arg("--snapshot-json")
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_STATE_HOME", home.join("state"))
        .output()
        .unwrap();
    std::fs::remove_dir_all(&home).unwrap_or_default();
    assert!(output.status.success(), "{output:?}");
    let document: Value = serde_json::from_slice(&output.stdout).unwrap();

    let list = document["adapters"].as_array().unwrap();
    for name in adapters::LIVE {
        if has_gpu || name != adapters::NVML {
            let adapter = list.iter().find(|adapter| adapter["id"] == name);
            assert_eq!(adapter.unwrap()["state"], "healthy", "{name}: {list:?}");
        }
    }
    let metrics = document["metrics"].as_array().unwrap();
    for (metric, expected) in [
        ("cpu.utilization.total", true),
        ("memory.used", true),
        ("network.rx.bytes_per_second", true),
        ("filesystem.used", true),
        ("gpu.utilization.compute", has_gpu),
    ] {
        let values = metrics
            .iter()
            .filter(|sample| sample["metric"] == metric && sample["value"].is_number())
            .count();
        println!("{metric}: {values} values");
        assert_eq!(values > 0, expected, "{metric}");
    }
}
