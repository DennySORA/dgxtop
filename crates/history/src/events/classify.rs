//! What a line of the system's journal tells (D-177).

use dgxtop_core::event::system::{LineOf, SystemLine};
use dgxtop_core::event::trace::NVIDIA;
use dgxtop_core::event::{EventKind, says_a_failure};
use dgxtop_core::gpu_error::{GpuError, gpu_error, is_fault};

use super::kernel_report::module_of;

/// The kernel's `err`: from here on a line is told even where nothing here
/// knows it.
const ERROR: u8 = 3;
/// How the lines of NVIDIA's driver begin. It gives the same priority to an
/// error and to its greeting, so its words decide (D-181).
const NVIDIA_LINES: [&str; 6] = [
    "NVRM: ",
    "nvidia-modeset: ",
    "nvidia-uvm: ",
    "nvidia_uvm: ",
    "nvidia-nvlink: ",
    "[drm:nv_drm",
];
/// The other modules that drive a GPU say with the priority what an error is.
const GPU_LINES: [&str; 6] = ["nvidia ", "nvidia-", "amdgpu ", "i915 ", "xe ", "nouveau "];
/// An update of the driver replaced the files, and the kernel still runs the
/// old one.
const OLD_DRIVER: [&str; 3] = [
    "API mismatch",
    "disagrees about version of symbol",
    "Unknown symbol nvUvm",
];
const OLD_DRIVER_WORDS: &str =
    "the driver was updated, but the old one still runs: restart the machine";

/// What a line tells: its kind, what it is about, and in one line what.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Told {
    pub(super) kind: EventKind,
    pub(super) subject: String,
    pub(super) summary: String,
}

fn told(kind: EventKind, subject: impl Into<String>, summary: impl Into<String>) -> Told {
    Told {
        kind,
        subject: subject.into(),
        summary: summary.into(),
    }
}

/// `None` for a line that tells of nothing wrong.
pub(super) fn classify(line: &SystemLine) -> Option<Told> {
    let text = line.text.trim();
    match line.of {
        LineOf::JournalStarted | LineOf::JournalStopped => None,
        LineOf::UnitFailed => {
            let why = text.split_once(": ").map_or(text, |(_, why)| why);
            Some(told(EventKind::ServiceFailure, line.unit.as_str(), why))
        }
        LineOf::MemoryWatch => Some(told(EventKind::OutOfMemory, line.unit.as_str(), text)),
        LineOf::HardwareWatch => of_the_watch(text),
        LineOf::Kernel => of_the_kernel(text, line.priority),
    }
}

/// `rasdaemon` prints each record with the name of its table.
fn of_the_watch(text: &str) -> Option<Told> {
    let kinds = [
        ("mce_record", EventKind::CpuError, "CPU"),
        ("Hardware event", EventKind::CpuError, "CPU"),
        ("mc_event", EventKind::MemoryError, "RAM"),
        ("arm_event", EventKind::CpuError, "CPU"),
        ("extlog_event", EventKind::HardwareError, "hardware"),
        ("aer_event", EventKind::PcieError, "PCIe"),
        ("non_standard_event", EventKind::HardwareError, "hardware"),
    ];
    let mut kinds = kinds.into_iter();
    let (_, kind, subject) = kinds.find(|(name, ..)| text.contains(&format!("{name}:")))?;
    Some(told(kind, subject, text))
}

fn of_the_kernel(text: &str, priority: u8) -> Option<Told> {
    let of_a_part = of_a_crash(text)
        .or_else(|| of_the_hardware(text))
        .or_else(|| of_a_drive(text))
        .or_else(|| of_a_program(text));
    if of_a_part.is_some() {
        return of_a_part;
    }
    if text.contains("NVRM: Xid (") {
        return of_a_gpu(text);
    }
    if let Some(module) = module_of(text) {
        // The kernel found something that must not be, and went on.
        let kind = if module.starts_with(NVIDIA) {
            EventKind::DriverError
        } else {
            EventKind::KernelMessage
        };
        let module = if module.is_empty() { "kernel" } else { module };
        return Some(told(kind, module, text));
    }
    if let Some(told) = of_a_gpu_driver(text, priority) {
        return Some(told);
    }
    (priority <= ERROR && !text.is_empty() && !is_of_nvidia(text))
        .then(|| told(EventKind::KernelMessage, source(text), text))
}

/// Whether NVIDIA's driver wrote it, an error or not.
pub(super) fn is_of_nvidia(text: &str) -> bool {
    NVIDIA_LINES.iter().any(|begin| text.starts_with(begin)) || text.contains("[nvidia-drm]")
}

fn of_a_gpu_driver(text: &str, priority: u8) -> Option<Told> {
    let kind = EventKind::DriverError;
    if is_of_nvidia(text) {
        if has(text, &OLD_DRIVER) {
            return Some(told(kind, NVIDIA, OLD_DRIVER_WORDS));
        }
        let is_error = priority <= ERROR || says_a_failure(text);
        let text = text.strip_prefix("NVRM: ").unwrap_or(text);
        return is_error.then(|| told(kind, NVIDIA, text));
    }
    let is_of_a_gpu = GPU_LINES.iter().any(|begin| text.starts_with(begin));
    let module = text.split([' ', '-']).next().unwrap_or_default();
    (priority <= ERROR && is_of_a_gpu).then(|| told(kind, module, text))
}

fn has(text: &str, any: &[&str]) -> bool {
    any.iter().any(|part| text.contains(part))
}

fn of_a_crash(text: &str) -> Option<Told> {
    let crash = [
        "Kernel panic",
        "Oops:",
        "kernel BUG at",
        "BUG: unable to handle",
        "BUG: kernel NULL pointer",
        "Internal error:",
        "double fault",
    ];
    if has(text, &crash) {
        return Some(told(EventKind::KernelCrash, "kernel", text));
    }
    let standstill = [
        "soft lockup",
        "hard LOCKUP",
        "rcu: INFO:",
        "self-detected stall",
        "detected stalls on CPUs",
        "blocked for more than",
    ];
    has(text, &standstill).then(|| told(EventKind::Lockup, "kernel", text))
}

fn of_the_hardware(text: &str) -> Option<Told> {
    let after = |mark: &str| {
        let rest = text.split_once(mark)?.1.trim_start();
        let word = rest.split(|it: char| it.is_whitespace() || matches!(it, ':' | ',' | ';'));
        word.into_iter().find(|word| !word.is_empty())
    };
    if text.contains("severity=Corrected") || has(text, &["Correctable error message received"]) {
        return Some(told(EventKind::PcieError, source(text), text));
    }
    if has(
        text,
        &[
            "PCIe Bus Error: severity=Uncorrect",
            "device recovery failed",
        ],
    ) {
        return Some(told(EventKind::HardwareError, source(text), text));
    }
    if text.starts_with("EDAC") && has(text, &[" CE ", " UE "]) {
        return Some(told(EventKind::MemoryError, "RAM", text));
    }
    if has(
        text,
        &[
            "temperature above threshold",
            "critical temperature reached",
        ],
    ) {
        return Some(told(EventKind::CpuHeat, "CPU", text));
    }
    if !text.contains("[Hardware Error]") && !text.contains("Machine check events logged") {
        return None;
    }
    // Only the lines that begin a report count; the rest is their detail.
    if has(text, &["mce:", "Machine check"]) {
        let cpu = after("CPU ").or_else(|| after("CPU:")).unwrap_or_default();
        let cpu = format!("CPU {cpu}");
        return Some(told(EventKind::CpuError, cpu.trim_end(), text));
    }
    let section = text.split_once("section_type:")?.1.trim();
    let kind = if section.contains("processor") {
        EventKind::CpuError
    } else if section.contains("memory") {
        EventKind::MemoryError
    } else {
        EventKind::HardwareError
    };
    Some(told(kind, section, text))
}

fn of_a_drive(text: &str) -> Option<Told> {
    let named = ["error, dev ", "I/O error on dev "];
    let named = named.iter().find_map(|mark| text.split_once(mark));
    if let Some((_, rest)) = named {
        let drive = rest.split([',', ' ']).next().unwrap_or_default();
        let is_real = !["loop", "sr", "fd", "zram", "nbd"]
            .iter()
            .any(|kind| drive.starts_with(kind));
        return is_real.then(|| told(EventKind::DriveError, drive, text));
    }
    let is_nvme = text.starts_with("nvme")
        && has(
            text,
            &[
                "timeout",
                "resetting controller",
                "controller is down",
                "Removing after probe",
            ],
        );
    let is_ata = text.starts_with("ata") && has(text, &["exception Emask", "hard resetting link"]);
    if is_nvme || is_ata {
        return Some(told(EventKind::DriveError, source(text), text));
    }
    let file_systems = ["EXT4-fs error", "XFS (", "BTRFS", "FAT-fs"];
    let is_broken = [
        "EXT4-fs error",
        "Corruption",
        "corrupt",
        "Remounting filesystem read-only",
        "forced readonly",
        "Filesystem has been shut down",
    ];
    let is_file_system = has(text, &file_systems) || text.contains("Remounting filesystem");
    (is_file_system && has(text, &is_broken))
        .then(|| told(EventKind::FileSystemError, "file system", text))
}

fn of_a_program(text: &str) -> Option<Told> {
    // The driver of a GPU uses the same words for its own memory.
    if !text.starts_with("NVRM") && text.contains("ut of memory: Killed process") {
        let name = text
            .split_once('(')
            .and_then(|(_, rest)| rest.split_once(')'));
        let name = name.map_or("?", |(name, _)| name);
        return Some(told(EventKind::OutOfMemory, name, text));
    }
    let is_crash = has(
        text,
        &[
            ": segfault at ",
            "general protection fault",
            "trap invalid opcode",
            "trap divide error",
        ],
    );
    let program = text.strip_prefix("traps: ").unwrap_or(text);
    let (name, rest) = program.split_once('[')?;
    (is_crash && rest.starts_with(|it: char| it.is_ascii_digit()))
        .then(|| told(EventKind::ProgramCrash, name, text))
}

/// `NVRM: Xid (PCI:0000:01:00): 31, pid=4242, name=python3, …`
fn of_a_gpu(text: &str) -> Option<Told> {
    let (device, rest) = text.split_once("Xid (")?.1.split_once("): ")?;
    let code = rest.split([',', ' ']).next()?.parse().ok()?;
    if !is_fault(code) {
        return None;
    }
    let gpu = device.trim_start_matches("PCI:");
    let field = |name: &str| {
        let value = rest.split_once(name)?.1.split(',').next()?.trim();
        Some(value.trim_matches('\'').to_owned())
    };
    let program = field("name=").filter(|name| !name.contains("<unknown>"));
    Some(match gpu_error(code) {
        Some(GpuError::OfProgram(what)) => {
            let who = program.map_or_else(String::new, |name| format!("{name}: "));
            let summary = format!("{who}{what} (Xid {code})");
            told(EventKind::GpuProgramError, gpu, summary)
        }
        Some(GpuError::OfGpu(what, remedy)) => {
            let summary = format!("{what} (Xid {code}) · {}", remedy.words());
            told(EventKind::GpuFailure, gpu, summary)
        }
        None => told(EventKind::GpuFailure, gpu, format!("Xid {code}")),
    })
}

/// Who a line of the kernel is from: what stands before its first colon.
fn source(text: &str) -> &str {
    match text.split_once(": ") {
        Some((who, _)) if who.len() <= 40 => who,
        _ => "kernel",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(of: LineOf, priority: u8, text: &str) -> SystemLine {
        SystemLine {
            at_ms: 0,
            boot: "b".to_owned(),
            of,
            priority,
            unit: "some.service".to_owned(),
            text: text.to_owned(),
        }
    }

    fn kernel(text: &str) -> Option<(EventKind, String)> {
        let told = classify(&line(LineOf::Kernel, 4, text))?;
        Some((told.kind, told.subject))
    }

    #[test]
    fn each_trouble_of_the_kernel_has_its_kind_and_its_part() {
        use EventKind as K;
        for (text, kind, subject) in [
            (
                "Kernel panic - not syncing: Fatal exception",
                K::KernelCrash,
                "kernel",
            ),
            (
                "watchdog: BUG: soft lockup - CPU#3 stuck for 26s!",
                K::Lockup,
                "kernel",
            ),
            (
                "INFO: task dd:99 blocked for more than 120 seconds.",
                K::Lockup,
                "kernel",
            ),
            (
                "mce: [Hardware Error]: CPU 12: Machine Check: 0 Bank 0: 9",
                K::CpuError,
                "CPU 12",
            ),
            (
                "mce: [Hardware Error]: Machine check events logged",
                K::CpuError,
                "CPU",
            ),
            (
                "{1}[Hardware Error]:  section_type: memory error",
                K::MemoryError,
                "memory error",
            ),
            (
                "{1}[Hardware Error]:  section_type: PCIe error",
                K::HardwareError,
                "PCIe error",
            ),
            (
                "EDAC MC0: 1 CE memory read error on CPU_SrcID#0",
                K::MemoryError,
                "RAM",
            ),
            (
                "pcieport 0000:00:1c.0: PCIe Bus Error: severity=Corrected, type=x",
                K::PcieError,
                "pcieport 0000:00:1c.0",
            ),
            (
                "CPU3: Package temperature above threshold, cpu clock throttled",
                K::CpuHeat,
                "CPU",
            ),
            (
                "Out of memory: Killed process 42 (python3) total-vm:1kB",
                K::OutOfMemory,
                "python3",
            ),
            (
                "Memory cgroup out of memory: Killed process 42 (cc1plus)",
                K::OutOfMemory,
                "cc1plus",
            ),
            (
                "app[77]: segfault at 0 ip 0 sp 0 error 4 in libc.so",
                K::ProgramCrash,
                "app",
            ),
            (
                "traps: app[77] trap invalid opcode ip:0 sp:0 error:0",
                K::ProgramCrash,
                "app",
            ),
        ] {
            assert_eq!(kernel(text), Some((kind, subject.to_owned())), "{text}");
        }
    }

    #[test]
    fn a_failed_read_names_its_drive() {
        use EventKind as K;
        for (text, kind, subject) in [
            (
                "I/O error, dev sdb, sector 8 op 0x0:(READ) flags 0x0",
                K::DriveError,
                "sdb",
            ),
            (
                "Buffer I/O error on dev sdd, logical block 4, async page read",
                K::DriveError,
                "sdd",
            ),
            (
                "device offline error, dev sdd, sector 32 op 0x0:(READ)",
                K::DriveError,
                "sdd",
            ),
            (
                "nvme nvme0: I/O tag 7 (1007) opcode 0x2 timeout, aborting",
                K::DriveError,
                "nvme nvme0",
            ),
            (
                "ata3.00: exception Emask 0x0 SAct 0x0",
                K::DriveError,
                "ata3.00",
            ),
            (
                "EXT4-fs error (device sdb1): ext4_lookup:1: bad",
                K::FileSystemError,
                "file system",
            ),
        ] {
            assert_eq!(kernel(text), Some((kind, subject.to_owned())), "{text}");
        }
    }

    #[test]
    fn what_is_no_trouble_or_only_the_detail_of_one_is_left_out() {
        for text in [
            "usb 1-2: new high-speed USB device number 4",
            "{1}[Hardware Error]:   physical_address: 0x1",
            "I/O error, dev loop3, sector 0",
            "NVRM: Xid (PCI:0000:01:00): 45, pid=7, name=python3, Ch 1",
            "XFS (sdb1): Mounting V5 Filesystem",
        ] {
            assert_eq!(kernel(text), None, "{text}");
        }
        let unknown = "ACPI Error: Aborting method";
        assert_eq!(kernel(unknown), None);
        let as_error = classify(&line(LineOf::Kernel, 3, unknown)).unwrap();
        assert_eq!(as_error.kind, EventKind::KernelMessage);
    }

    /// The driver writes its errors with the priority of its greeting.
    #[test]
    fn the_drivers_own_errors_are_told_and_its_everyday_lines_are_not() {
        for text in [
            "NVRM: intermapRegisterDmaMapping: Failed to insert new mapping node for range 0x1!",
            "NVRM: GPU1 nvAssertFailedNoLog: Assertion failed: NV_OK == status @ gpu_vaspace.c:4155",
            "NVRM: nvCheckOkFailedNoLog: Check failed: Out of memory [NV_ERR_NO_MEMORY]",
            "nvidia-modeset: ERROR: GPU:0: Idling display engine timed out",
            "[drm:nv_drm_atomic_commit [nvidia_drm]] *ERROR* [nvidia-drm] Flip event timeout",
            "NVRM: The NVIDIA probe routine was not called for 1 device(s).",
            "WARNING: CPU: 3 PID: 7 at nv.c:12 nv_drm_x+0x1/0x2 [nvidia_drm]",
        ] {
            let kind = kernel(text).map(|(kind, _)| kind);
            assert_eq!(kind, Some(EventKind::DriverError), "{text}");
        }
        for text in [
            "NVRM: loading NVIDIA UNIX Open Kernel Module for x86_64  620.85.02  Release Build",
            "NVRM: GPU at PCI:0000:01:00: GPU-5c9b20b6-48a6-3f10-d330-71de85f770cd",
            "nvidia-modeset: Loading NVIDIA UNIX Open Kernel Mode Setting Driver for x86_64",
            "[drm] [nvidia-drm] [GPU ID 0x00000100] Loading driver",
            "nvidia 0000:01:00.0: [drm] Cannot find any crtc or sizes",
        ] {
            assert_eq!(kernel(text), None, "{text}");
        }
        let updated = "NVRM: API mismatch: the client 'nvidia-smi' (pid 7)";
        let updated = classify(&line(LineOf::Kernel, 4, updated)).unwrap();
        assert!(updated.summary.ends_with("restart the machine"));
        let other = classify(&line(
            LineOf::Kernel,
            3,
            "amdgpu 0000:03:00.0: ring gfx timeout",
        ));
        assert_eq!(other.unwrap().subject, "amdgpu");
    }

    #[test]
    fn an_error_of_a_gpu_is_the_programs_or_its_own() {
        let xid = |code: u16| {
            let text = format!("NVRM: Xid (PCI:0000:01:00): {code}, pid=42, name=python3, Ch 8");
            classify(&line(LineOf::Kernel, 4, &text)).unwrap()
        };
        let of_program = xid(31);
        assert_eq!(of_program.kind, EventKind::GpuProgramError);
        assert_eq!(of_program.subject, "0000:01:00");
        assert!(of_program.summary.starts_with("python3: its GPU code"));
        assert_eq!(xid(79).kind, EventKind::GpuFailure);
        assert_eq!(xid(999).kind, EventKind::GpuFailure);
    }

    #[test]
    fn a_service_and_a_watch_are_told_by_name() {
        let failed = line(
            LineOf::UnitFailed,
            4,
            "some.service: Failed with result 'exit-code'.",
        );
        let failed = classify(&failed).unwrap();
        assert_eq!(failed.subject, "some.service");
        assert_eq!(failed.summary, "Failed with result 'exit-code'.");
        let watch = |text| classify(&line(LineOf::HardwareWatch, 6, text)).map(|it| it.kind);
        assert_eq!(
            watch("mce_record: 2026 bank=0, corrected"),
            Some(EventKind::CpuError)
        );
        assert_eq!(watch("Enabled event ras:mc_event"), None);
    }
}
