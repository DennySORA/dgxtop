//! GPU state shared by the NVML adapter and the Viewer (D-47).
//!
//! The reasons the driver holds the clocks below their target ("throttle
//! reasons"), by their public NVML clocks-event bit values, and how each
//! GPU reaches the others (D-54: the `PCIe` path and direct peer access),
//! so every layer reads one meaning.

/// How much a throttle reason matters to someone reading the GPU view.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ThrottleSeverity {
    /// Expected (no work, a configured clock).
    Benign,
    /// Clocks capped by the power budget or a setting worth knowing.
    Notice,
    /// Slowed down by heat or a hardware signal.
    Alert,
}

/// One throttle reason: its NVML bit and its words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThrottleReason {
    pub bit: u64,
    pub label: &'static str,
    pub severity: ThrottleSeverity,
}

/// Every reason NVML reports, in bit order.
///
/// The board limit and the reliability (voltage) limit came with later
/// drivers (D-147); a GPU under full load commonly runs at its voltage
/// limit, which is the top of its boost, not a fault.
pub const THROTTLE_REASONS: [ThrottleReason; 11] = [
    reason(0x1, "idle", ThrottleSeverity::Benign),
    reason(0x2, "application clocks", ThrottleSeverity::Benign),
    reason(0x4, "power cap", ThrottleSeverity::Notice),
    reason(0x8, "hardware slowdown", ThrottleSeverity::Alert),
    reason(0x10, "sync boost", ThrottleSeverity::Benign),
    reason(0x20, "thermal slowdown", ThrottleSeverity::Alert),
    reason(0x40, "hardware thermal slowdown", ThrottleSeverity::Alert),
    reason(0x80, "power brake", ThrottleSeverity::Alert),
    reason(0x100, "display clocks", ThrottleSeverity::Benign),
    reason(0x200, "board limit", ThrottleSeverity::Notice),
    reason(0x400, "voltage limit", ThrottleSeverity::Notice),
];

const fn reason(bit: u64, label: &'static str, severity: ThrottleSeverity) -> ThrottleReason {
    ThrottleReason {
        bit,
        label,
        severity,
    }
}

/// The known reasons set in `bits`, in bit order; unknown bits are ignored.
pub fn throttle_reasons(bits: u64) -> impl Iterator<Item = &'static ThrottleReason> {
    THROTTLE_REASONS
        .iter()
        .filter(move |reason| bits & reason.bit != 0)
}

/// A GPU less busy than this, in percent, is at rest: a desktop drawing its
/// windows is no work a lower clock could slow down.
const AT_WORK_PERCENT: f64 = 10.0;

/// The bits of `bits` whose reasons slow work down (D-146) on a GPU that is
/// `utilization` percent busy.
///
/// Heat and a hardware signal always do, a limit of the power, the board or
/// the voltage only while the GPU works. At rest the driver names the limit
/// its lowest clock sits at, and nobody waits for it (D-160), as nobody
/// waits for idle or set clocks.
#[must_use]
pub fn slowing_reasons(bits: u64, utilization: Option<f64>) -> u64 {
    let least = if utilization.is_some_and(|busy| busy < AT_WORK_PERCENT) {
        ThrottleSeverity::Alert
    } else {
        ThrottleSeverity::Notice
    };
    throttle_reasons(bits)
        .filter(|reason| reason.severity >= least)
        .fold(0, |slowing, reason| slowing | reason.bit)
}

/// The most serious severity among `bits`; `None` when no reason is set.
#[must_use]
pub fn throttle_severity(bits: u64) -> Option<ThrottleSeverity> {
    throttle_reasons(bits).map(|reason| reason.severity).max()
}

/// How the `PCIe` fabric joins two GPUs, nearest first: NVML's topology
/// levels, which `nvidia-smi topo -m` prints as `PIX` to `SYS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum GpuLink {
    /// Both on one board (a dual-GPU card).
    SameBoard,
    /// Through one `PCIe` switch.
    OneSwitch,
    /// Through several `PCIe` switches, not the host bridge.
    Switches,
    /// Through the CPU's `PCIe` host bridge.
    HostBridge,
    /// Between host bridges of one NUMA node.
    NumaNode,
    /// Across NUMA nodes, over the CPU interconnect.
    System,
}

impl GpuLink {
    const ALL: [Self; 6] = [
        Self::SameBoard,
        Self::OneSwitch,
        Self::Switches,
        Self::HostBridge,
        Self::NumaNode,
        Self::System,
    ];

    /// `nvidia-smi topo -m`'s name of the path.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::SameBoard => "BOARD",
            Self::OneSwitch => "PIX",
            Self::Switches => "PXB",
            Self::HostBridge => "PHB",
            Self::NumaNode => "NODE",
            Self::System => "SYS",
        }
    }

    /// What the path goes through, in words.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::SameBoard => "same board",
            Self::OneSwitch => "one PCIe switch",
            Self::Switches => "PCIe switches",
            Self::HostBridge => "host bridge",
            Self::NumaNode => "host bridges of one NUMA node",
            Self::System => "across NUMA nodes",
        }
    }

    fn parse(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|link| link.code() == code)
    }
}

/// Whether a GPU may read and write another GPU's memory directly (P2P);
/// without it, copies between them go through system memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerAccess {
    pub read: bool,
    pub write: bool,
}

impl PeerAccess {
    const fn code(self) -> &'static str {
        match (self.read, self.write) {
            (true, true) => "rw",
            (true, false) => "r",
            (false, true) => "w",
            (false, false) => "none",
        }
    }

    fn parse(code: &str) -> Option<Self> {
        let (read, write) = match code {
            "rw" => (true, true),
            "r" => (true, false),
            "w" => (false, true),
            "none" => (false, false),
            _ => return None,
        };
        Some(Self { read, write })
    }

    /// `P2P read/write`, `P2P read only`, `no P2P`.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match (self.read, self.write) {
            (true, true) => "P2P read/write",
            (true, false) => "P2P read only",
            (false, true) => "P2P write only",
            (false, false) => "no P2P",
        }
    }
}

/// How one GPU reaches another, by the other's NVML index; a part the
/// driver could not answer is `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpuPeer {
    pub index: u32,
    pub link: Option<GpuLink>,
    pub access: Option<PeerAccess>,
}

/// Unknown part of a peer entry.
const UNKNOWN_PART: &str = "?";

/// The entity attribute of a GPU's peers: `index:path:access` entries
/// separated by spaces (`1:PHB:none`), `?` for an unknown part.
#[must_use]
pub fn format_peers(peers: &[GpuPeer]) -> String {
    let entries: Vec<String> = peers
        .iter()
        .map(|peer| {
            format!(
                "{}:{}:{}",
                peer.index,
                peer.link.map_or(UNKNOWN_PART, GpuLink::code),
                peer.access.map_or(UNKNOWN_PART, PeerAccess::code)
            )
        })
        .collect();
    entries.join(" ")
}

/// The peers of [`format_peers`]' attribute; an entry that is not
/// `index:path:access` (one cut by the attribute's length bound) is
/// skipped.
#[must_use]
pub fn parse_peers(attribute: &str) -> Vec<GpuPeer> {
    attribute
        .split_whitespace()
        .filter_map(|entry| {
            let mut parts = entry.split(':');
            let index = parts.next()?.parse().ok()?;
            let link = parts.next()?;
            let access = parts.next()?;
            if parts.next().is_some() {
                return None;
            }
            let link = known(link, GpuLink::parse).ok()?;
            let access = known(access, PeerAccess::parse).ok()?;
            Some(GpuPeer {
                index,
                link,
                access,
            })
        })
        .collect()
}

/// A part that is neither the unknown mark nor a value `parse` knows.
struct InvalidPart;

/// The value of `part`, `None` for the unknown mark.
fn known<T>(part: &str, parse: impl FnOnce(&str) -> Option<T>) -> Result<Option<T>, InvalidPart> {
    if part == UNKNOWN_PART {
        Ok(None)
    } else {
        parse(part).map(Some).ok_or(InvalidPart)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peers_round_trip_and_bad_entries_are_skipped() {
        let peers = [
            GpuPeer {
                index: 1,
                link: Some(GpuLink::HostBridge),
                access: Some(PeerAccess {
                    read: false,
                    write: false,
                }),
            },
            GpuPeer {
                index: 2,
                link: None,
                access: Some(PeerAccess {
                    read: true,
                    write: true,
                }),
            },
        ];
        let attribute = format_peers(&peers);
        assert_eq!(attribute, "1:PHB:none 2:?:rw");
        assert_eq!(parse_peers(&attribute), peers);
        // A cut entry, an unknown code and a missing part are skipped.
        assert_eq!(
            parse_peers("1:PHB:none 2:PIX 3:LAN:rw x:SYS:r 4:SYS:r:extra 5:SYS:r"),
            vec![
                peers[0],
                GpuPeer {
                    index: 5,
                    link: Some(GpuLink::System),
                    access: Some(PeerAccess {
                        read: true,
                        write: false,
                    }),
                },
            ]
        );
        assert_eq!(parse_peers("").len(), 0);
    }

    #[test]
    fn bits_decode_to_reasons_in_order() {
        let labels: Vec<&str> = throttle_reasons(0x4 | 0x40 | 0x1000)
            .map(|reason| reason.label)
            .collect();
        assert_eq!(labels, vec!["power cap", "hardware thermal slowdown"]);
        assert_eq!(throttle_reasons(0).count(), 0);
        let mut bits: Vec<u64> = THROTTLE_REASONS.iter().map(|reason| reason.bit).collect();
        bits.dedup();
        assert_eq!(bits.len(), 11, "every reason has its own bit");
        let labels: Vec<&str> = throttle_reasons(0x200 | 0x400)
            .map(|reason| reason.label)
            .collect();
        assert_eq!(labels, vec!["board limit", "voltage limit"]);
    }

    /// An idle RTX 5080 (0 %, 180 MHz, P8) reports the voltage limit all
    /// day: nothing waits for it. Heat counts on a GPU at rest too.
    #[test]
    fn a_limit_slows_nothing_down_on_a_gpu_at_rest() {
        assert_eq!(slowing_reasons(0x400, Some(0.0)), 0);
        assert_eq!(slowing_reasons(0x4 | 0x200, Some(9.0)), 0);
        assert_eq!(slowing_reasons(0x400 | 0x20, Some(0.0)), 0x20);
        assert_eq!(slowing_reasons(0x400, Some(10.0)), 0x400);
    }

    #[test]
    fn the_worst_reason_sets_the_severity() {
        let busy = Some(97.0);
        assert_eq!(slowing_reasons(0x1 | 0x2 | 0x10 | 0x100, busy), 0);
        assert_eq!(slowing_reasons(0x1 | 0x4 | 0x20 | 0x1000, busy), 0x4 | 0x20);
        // The voltage limit holds the clocks below their maximum, as the
        // driver reported on an RTX 5080 under load (D-147).
        assert_eq!(slowing_reasons(0x1 | 0x400, busy), 0x400);
        assert_eq!(slowing_reasons(0x400, None), 0x400, "may be at work");
        assert_eq!(throttle_severity(0x400), Some(ThrottleSeverity::Notice));
        assert_eq!(throttle_severity(0), None);
        assert_eq!(throttle_severity(0x1), Some(ThrottleSeverity::Benign));
        assert_eq!(throttle_severity(0x1 | 0x4), Some(ThrottleSeverity::Notice));
        assert_eq!(throttle_severity(0x4 | 0x20), Some(ThrottleSeverity::Alert));
    }
}
