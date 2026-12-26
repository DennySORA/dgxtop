//! How often each `NVMe` drive lost its power without a word before.
//!
//! Only root may ask, and only through a program that knows how: `nvme` of
//! nvme-cli or `smartctl` of smartmontools, whichever is there.

use std::path::Path;

use dgxtop_core::event::system::DriveCounters;
use serde_json::Value;

use super::quiet;
use crate::files::Root;

const CLASS: &str = "/sys/class/nvme";
/// Where the programs are, with what they are asked.
const PROGRAMS: [(&str, &[&str]); 2] = [
    ("/usr/sbin/nvme", &["smart-log", "--output-format=json"]),
    ("/usr/sbin/smartctl", &["--json", "--attributes"]),
];

pub(super) fn counters() -> Vec<DriveCounters> {
    let mut programs = PROGRAMS.iter();
    let Some((program, asks)) = programs.find(|(program, _)| Path::new(program).exists()) else {
        return Vec::new();
    };
    let root = Root::host();
    let drives = root.names(CLASS).unwrap_or_default().into_iter();
    let counters = drives.filter_map(|name| {
        let output = quiet(program)
            .args(*asks)
            .arg(format!("/dev/{name}"))
            .output()
            .ok()?;
        let serial = root.word(&format!("{CLASS}/{name}/serial"))?;
        counted(&serde_json::from_slice(&output.stdout).ok()?, name, serial)
    });
    counters.collect()
}

fn counted(document: &Value, name: String, serial: String) -> Option<DriveCounters> {
    let log = document.get("nvme_smart_health_information_log");
    let log = log.unwrap_or(document);
    let count = |field: &str| match log.get(field)? {
        Value::String(count) => count.parse().ok(),
        count => count.as_u64(),
    };
    Some(DriveCounters {
        name,
        serial,
        power_cycles: count("power_cycles")?,
        unsafe_stops: count("unsafe_shutdowns")?,
        media_errors: count("media_errors").unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn both_programs_tell_the_same_counters() {
        let log = json!({"power_cycles": 224, "unsafe_shutdowns": "92", "media_errors": 1});
        let of = |document: &Value| counted(document, "nvme0".to_owned(), "S1".to_owned());
        let told = of(&log).unwrap();
        assert_eq!((told.power_cycles, told.unsafe_stops), (224, 92));
        let nested = json!({"nvme_smart_health_information_log": log});
        assert_eq!(of(&nested), Some(told));
        assert_eq!(of(&json!({"error": "permission denied"})), None);
    }
}
