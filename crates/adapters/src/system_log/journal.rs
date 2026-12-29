//! The lines of systemd's journal, as `journalctl -o json` prints them.

use dgxtop_core::event::system::{LineOf, SystemLine, SystemLines};
use serde_json::Value;

/// In JSON, of every boot, only what is used.
pub(super) const ASK: [&str; 4] = [
    "--no-pager",
    "--quiet",
    "--output=json",
    "--output-fields=MESSAGE,PRIORITY,MESSAGE_ID,UNIT,USER_UNIT,_TRANSPORT",
];
pub(super) const ASK_FOR_THE_END: [&str; 4] = [
    "--no-pager",
    "--quiet",
    "--output=json",
    "--output-fields=MESSAGE,SYSLOG_IDENTIFIER",
];

/// Ask for policy and driver activity separately, without reading arbitrary
/// shell sessions into the diagnostic history. Only parsed facts are kept.
pub(super) const POWER_LINES: &str = concat!(
    r"--grep=^(power limits \(CPU long|CPU long/short W: |Power limit for GPU |",
    r"\[gpu-passthrough\] Return|(?:nvidia|vfio-pci) [[:xdigit:]:.]+: vgaarb:)",
    r"|COMMAND=\S*/nvidia-smi .*?(?:-pl\s|--power-limit[= ])",
);
pub(super) const POWER_WRITERS: [&str; 13] = [
    "_TRANSPORT=kernel",
    "+",
    "SYSLOG_IDENTIFIER=power-cap",
    "+",
    "SYSLOG_IDENTIFIER=nvidia-smi",
    "+",
    "SYSLOG_IDENTIFIER=run-vm.sh",
    "+",
    "SYSLOG_IDENTIFIER=sudo",
    "+",
    "SYSLOG_IDENTIFIER=crash-recorder",
    "+",
    "SYSLOG_IDENTIFIER=python3",
];

/// As text for a reader, with times to the microsecond.
pub(super) const ASK_FOR_TEXT: [&str; 3] = ["--no-pager", "--quiet", "--output=short-iso-precise"];

/// The messages systemd numbers, and what they tell.
const NUMBERED: [(&str, LineOf); 4] = [
    ("f77379a8490b408bbe5f6940505a777b", LineOf::JournalStarted),
    ("d93fb3c9c24d451a97cea615ce59c00b", LineOf::JournalStopped),
    ("d9b373ed55a64feb8242e02dbe79a49c", LineOf::UnitFailed),
    ("d989611b15e44c9dbf31e3c81256e4ed", LineOf::MemoryWatch),
];
/// The programs that write down what the hardware reports.
const HARDWARE_WATCHES: [&str; 2] = ["rasdaemon", "mcelog"];

/// Asks for the kernel's lines, or one of the others.
pub(super) fn matches() -> Vec<String> {
    let mut matches = vec!["_TRANSPORT=kernel".to_owned()];
    let numbered = NUMBERED.iter().map(|(id, _)| format!("MESSAGE_ID={id}"));
    let watches = HARDWARE_WATCHES
        .iter()
        .map(|name| format!("SYSLOG_IDENTIFIER={name}"));
    for next in numbered.chain(watches) {
        matches.push("+".to_owned());
        matches.push(next);
    }
    matches
}

/// Takes one line of the output in; what is no entry is left out.
pub(super) fn take(output: &str, found: &mut SystemLines) {
    let Ok(entry) = serde_json::from_str::<Value>(output) else {
        return;
    };
    if let Some(cursor) = word(&entry, "__CURSOR") {
        found.cursor = Some(cursor.to_owned());
    }
    let id = word(&entry, "MESSAGE_ID").unwrap_or_default();
    let numbered = NUMBERED.iter().find(|(known, _)| *known == id);
    let of = numbered.map_or_else(
        || match word(&entry, "_TRANSPORT") {
            Some("kernel") => LineOf::Kernel,
            _ => LineOf::HardwareWatch,
        },
        |(_, of)| *of,
    );
    let (Some(at_ms), Some(boot), Some(text)) =
        (at_ms(&entry), word(&entry, "_BOOT_ID"), message(&entry))
    else {
        return;
    };
    let priority = word(&entry, "PRIORITY").and_then(|it| it.parse().ok());
    let unit = word(&entry, "UNIT").or_else(|| word(&entry, "USER_UNIT"));
    found.lines.push(SystemLine {
        at_ms,
        boot: boot.to_owned(),
        of,
        priority: priority.unwrap_or(6),
        unit: unit.unwrap_or_default().to_owned(),
        text,
    });
}

/// `program: message`, with its time.
pub(super) fn last_line(output: &str) -> Option<(i64, String)> {
    let entry = serde_json::from_str::<Value>(output).ok()?;
    let text = message(&entry)?;
    let who = word(&entry, "SYSLOG_IDENTIFIER").unwrap_or("?");
    Some((at_ms(&entry)?, format!("{who}: {text}")))
}

fn word<'entry>(entry: &'entry Value, field: &str) -> Option<&'entry str> {
    entry.get(field)?.as_str()
}

fn at_ms(entry: &Value) -> Option<i64> {
    let at_us: i64 = word(entry, "__REALTIME_TIMESTAMP")?.parse().ok()?;
    Some(at_us / 1_000)
}

/// A message with bytes that are no text is a list of numbers.
fn message(entry: &Value) -> Option<String> {
    match entry.get("MESSAGE")? {
        Value::String(text) => Some(text.clone()),
        Value::Array(bytes) => {
            let bytes = bytes.iter().filter_map(Value::as_u64);
            let bytes: Vec<u8> = bytes.filter_map(|byte| u8::try_from(byte).ok()).collect();
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_told_by_its_number_or_who_wrote_it() {
        let mut found = SystemLines::default();
        for line in [
            r#"{"__CURSOR":"s=1","__REALTIME_TIMESTAMP":"1000000","_BOOT_ID":"b1","_TRANSPORT":"kernel","PRIORITY":"3","MESSAGE":"I/O error"}"#,
            r#"{"__CURSOR":"s=2","__REALTIME_TIMESTAMP":"2000000","_BOOT_ID":"b1","MESSAGE_ID":"d9b373ed55a64feb8242e02dbe79a49c","USER_UNIT":"a.service","_TRANSPORT":"journal","MESSAGE":"failed"}"#,
            r#"{"__CURSOR":"s=3","__REALTIME_TIMESTAMP":"3000000","_BOOT_ID":"b1","_TRANSPORT":"stdout","MESSAGE":[109,195,164]}"#,
            r#"{"__CURSOR":"s=4","__REALTIME_TIMESTAMP":"4000000","_BOOT_ID":"b1","_TRANSPORT":"kernel","MESSAGE":null}"#,
            "no entry",
        ] {
            take(line, &mut found);
        }
        assert_eq!(found.cursor.as_deref(), Some("s=4"));
        let told: Vec<_> = found
            .lines
            .iter()
            .map(|line| (line.at_ms, line.of, line.priority, line.text.as_str()))
            .collect();
        assert_eq!(
            told,
            [
                (1_000, LineOf::Kernel, 3, "I/O error"),
                (2_000, LineOf::UnitFailed, 6, "failed"),
                (3_000, LineOf::HardwareWatch, 6, "mä"),
            ]
        );
        assert_eq!(found.lines[1].unit, "a.service");
    }

    #[test]
    fn the_end_of_a_boot_says_who_wrote_it() {
        let line =
            r#"{"__REALTIME_TIMESTAMP":"5000000","SYSLOG_IDENTIFIER":"sshd","MESSAGE":"hi"}"#;
        assert_eq!(last_line(line), Some((5_000, "sshd: hi".to_owned())));
        assert_eq!(last_line("{}"), None);
    }
}
