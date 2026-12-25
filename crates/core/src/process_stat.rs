//! The compact per-process record of the procfs `process` group (D-79,
//! D-86).
//!
//! One `process.cpu.ticks` observation per process instead of one per
//! metric, its other facts riding along as `proc.<field>:<value>` reason
//! codes. The observation schema stays as it is: a record already carries
//! free tags this way (NVML's `gpu_usage:*`), and a tag costs a few bytes
//! where a separate record repeats the whole key and provenance.
//!
//! A field the adapter could not read is left out, never sent as zero.

/// Prefix of every tag of the compact record.
pub const TAG_PREFIX: &str = "proc.";

const RSS: &str = "proc.rss:";
const UID: &str = "proc.uid:";
const STATE: &str = "proc.state:";
const DESCENDANTS: &str = "proc.descendants:";
const DESCENDANT_TICKS: &str = "proc.descendant_ticks:";
const DESCENDANT_RSS: &str = "proc.descendant_rss:";

/// Reason codes the adapter attaches when it could not read the RSS; the
/// collector passes the one it finds on to the row.
pub const PAGE_SIZE_UNKNOWN: &str = "PAGE_SIZE_UNKNOWN";
pub const RSS_FIELD_ABSENT: &str = "RSS_FIELD_ABSENT";
pub const RSS_PARSE_ERROR: &str = "RSS_PARSE_ERROR";
pub const RSS_BYTES_OVERFLOW: &str = "RSS_BYTES_OVERFLOW";
const RSS_FAILURES: [&str; 4] = [
    PAGE_SIZE_UNKNOWN,
    RSS_FIELD_ABSENT,
    RSS_PARSE_ERROR,
    RSS_BYTES_OVERFLOW,
];

/// The RSS failure among a record's reason codes, if any.
pub fn rss_failure<'a>(codes: impl IntoIterator<Item = &'a String>) -> Option<&'static str> {
    codes
        .into_iter()
        .find_map(|code| RSS_FAILURES.into_iter().find(|failure| code == failure))
}

/// What the read says of a process besides its own CPU ticks, which are
/// the record's value.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcessStat {
    /// Resident memory, bytes (pages × page size).
    pub rss_bytes: Option<u64>,
    /// Owner of `/proc/<pid>`.
    pub uid: Option<u32>,
    /// The state letter (`R`, `S`, `Z`, …).
    pub state: Option<char>,
    /// What its descendants use; `None` when nobody looked.
    pub descendants: Option<DescendantStat>,
}

/// What a process's descendants, at any depth, use, as counters (D-77).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DescendantStat {
    /// Descendants running now.
    pub processes: u64,
    /// CPU time, clock ticks, of the descendants running now and of those
    /// reaped since the process started (the kernel adds a reaped child's
    /// time to its parent's): it only grows while the descendants stay in
    /// the tree. `None` when one's time is unknown: a total that left it
    /// out would drop and the next would count its whole time as new.
    pub cpu_ticks: Option<u64>,
    /// Resident memory of the descendants running now; `None` when one's
    /// is unknown.
    pub rss_bytes: Option<u64>,
}

impl ProcessStat {
    /// The tags this stat travels as, in a fixed order.
    pub fn reason_codes(&self) -> Vec<String> {
        let mut codes = Vec::with_capacity(6);
        let mut push = |prefix: &str, value: Option<u64>| {
            if let Some(value) = value {
                codes.push(format!("{prefix}{value}"));
            }
        };
        push(RSS, self.rss_bytes);
        push(UID, self.uid.map(u64::from));
        if let Some(descendants) = self.descendants {
            push(DESCENDANTS, Some(descendants.processes));
            push(DESCENDANT_TICKS, descendants.cpu_ticks);
            push(DESCENDANT_RSS, descendants.rss_bytes);
        }
        if let Some(state) = self.state {
            codes.push(format!("{STATE}{state}"));
        }
        codes
    }

    /// The stat in a record's reason codes; a field without its tag, or
    /// whose value does not parse, is absent. What the descendants use
    /// counts only beside their number.
    pub fn from_reason_codes<'a>(codes: impl IntoIterator<Item = &'a String>) -> Self {
        let mut stat = Self::default();
        let mut counted = false;
        let mut used = DescendantStat::default();
        for code in codes
            .into_iter()
            .filter(|code| code.starts_with(TAG_PREFIX))
        {
            if let Some(value) = code.strip_prefix(RSS) {
                stat.rss_bytes = value.parse().ok();
            } else if let Some(value) = code.strip_prefix(UID) {
                stat.uid = value.parse().ok();
            } else if let Some(value) = code.strip_prefix(STATE) {
                let mut letters = value.chars();
                stat.state = letters.next().filter(|_| letters.next().is_none());
            } else if let Some(value) = code.strip_prefix(DESCENDANTS) {
                if let Ok(processes) = value.parse() {
                    used.processes = processes;
                    counted = true;
                }
            } else if let Some(value) = code.strip_prefix(DESCENDANT_TICKS) {
                used.cpu_ticks = value.parse().ok();
            } else if let Some(value) = code.strip_prefix(DESCENDANT_RSS) {
                used.rss_bytes = value.parse().ok();
            }
        }
        stat.descendants = counted.then_some(used);
        stat
    }

    /// Whether `code` is one tag of this format exactly as the encoder
    /// writes it (a replay fixture may carry it as a sample reason).
    #[must_use]
    pub fn is_tag(code: &str) -> bool {
        // The parts of the descendants' use are read beside their number.
        let count = format!("{DESCENDANTS}0");
        let alone = Self::from_reason_codes([&code.to_owned()]).reason_codes();
        let beside = Self::from_reason_codes([&count, &code.to_owned()]).reason_codes();
        alone == [code] || beside == [count.as_str(), code]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::observation::MAX_REASON_CODES;

    fn full() -> ProcessStat {
        ProcessStat {
            rss_bytes: Some(u64::MAX),
            uid: Some(u32::MAX),
            state: Some('S'),
            descendants: Some(DescendantStat {
                processes: u64::MAX,
                cpu_ticks: Some(u64::MAX),
                rss_bytes: Some(u64::MAX),
            }),
        }
    }

    #[test]
    fn a_stat_round_trips_through_its_tags() {
        let stat = full();
        let codes = stat.reason_codes();
        assert_eq!(codes.len(), 6);
        assert_eq!(ProcessStat::from_reason_codes(&codes), stat);
    }

    #[test]
    fn every_tag_fits_a_reason_code() {
        let codes = full().reason_codes();
        assert!(codes.len() <= MAX_REASON_CODES);
        assert!(
            codes
                .iter()
                .all(|code| !code.is_empty() && code.len() <= 80),
            "{codes:?}"
        );
    }

    #[test]
    fn unread_fields_are_left_out_not_zero() {
        let stat = ProcessStat {
            uid: Some(1000),
            ..ProcessStat::default()
        };
        assert_eq!(stat.reason_codes(), vec!["proc.uid:1000".to_owned()]);
        let back = ProcessStat::from_reason_codes(&stat.reason_codes());
        assert_eq!(back.rss_bytes, None);
        assert_eq!(back.uid, Some(1000));
    }

    #[test]
    fn the_rss_failure_is_found_among_other_codes() {
        let codes: Vec<String> = ["proc.uid:1", RSS_BYTES_OVERFLOW, "OWNER_UNREADABLE"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(rss_failure(&codes), Some(RSS_BYTES_OVERFLOW));
        assert_eq!(rss_failure(&codes[..1]), None);
    }

    #[test]
    fn only_tags_as_the_encoder_writes_them_are_tags() {
        for code in full().reason_codes() {
            assert!(ProcessStat::is_tag(&code), "{code}");
        }
        for code in [
            "proc.rss:-1",
            "proc.rss:007",
            "proc.state:SS",
            "proc.unknown:5",
            "proc.uid:",
            "RSS_BYTES_OVERFLOW",
        ] {
            assert!(!ProcessStat::is_tag(code), "{code}");
        }
    }

    #[test]
    fn a_record_without_tags_has_no_stat() {
        let codes = vec![PAGE_SIZE_UNKNOWN.to_owned(), "gpu_usage:compute".to_owned()];
        assert_eq!(
            ProcessStat::from_reason_codes(&codes),
            ProcessStat::default()
        );
        assert_eq!(
            ProcessStat::from_reason_codes(&Vec::new()),
            ProcessStat::default()
        );
    }

    #[test]
    fn garbage_values_count_as_absent_and_other_codes_are_ignored() {
        let codes: Vec<String> = [
            "proc.rss:-1",
            "proc.state:SS",
            "proc.uid:",
            "proc.unknown:5",
            RSS_BYTES_OVERFLOW,
            "proc.descendant_ticks:9",
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            ProcessStat::from_reason_codes(&codes),
            ProcessStat::default(),
            "descendants without their number are nothing"
        );
    }
}
