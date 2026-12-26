//! What the kernel's own report of a standstill or a crash says (D-181).
//!
//! Which program was where, who called that, and who waits for it: with it a
//! trouble nobody has seen before still has a place to look for.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::span_words;

/// Functions kept of a stack, the nearest first.
const MOST_FRAMES: usize = 16;
/// Programs kept that wait.
const MOST_WAITING: usize = 32;
/// Functions that are enough to look for the same trouble.
const SEARCHED: usize = 2;
/// A name of a program's own has at least so many letters.
const LEAST_NAME: usize = 8;
/// Names that every driver error has.
const EVERYDAY_NAMES: [&str; 6] = [
    "nvAssertFailedNoLog",
    "nvAssertOkFailedNoLog",
    "nvCheckFailedNoLog",
    "nvCheckOkFailedNoLog",
    "NVIDIA",
    "NV_OK",
];
/// The kernel module of NVIDIA's driver, with which the names of the others
/// begin.
pub const NVIDIA: &str = "nvidia";

/// See the module documentation. What was not told is empty.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Trace {
    /// The program that did not get on, or that the kernel failed in.
    pub program: String,
    pub pid: Option<u32>,
    /// The CPU it keeps busy; none where it only waits.
    pub cpu: Option<u32>,
    /// The longest time that was told.
    pub seconds: u64,
    /// Where it was: in the nearest function of a module, or else in the
    /// nearest of the kernel's own.
    pub function: String,
    /// `nvidia`; empty for the kernel itself.
    pub module: String,
    /// `btreeUnlink [nvidia]`, the nearest first.
    pub stack: Vec<String>,
    /// The programs that wait, and how often each was told of.
    pub waiting: BTreeMap<String, u32>,
}

impl Trace {
    /// Adds the next function of the stack, on the way out.
    pub fn step(&mut self, function: &str, module: &str) {
        let frame = if module.is_empty() {
            function.to_owned()
        } else {
            format!("{function} [{module}]")
        };
        // Some kernels name the first one twice.
        if self.stack.len() == MOST_FRAMES || self.stack.last() == Some(&frame) {
            return;
        }
        self.stack.push(frame);
        let is_nearest_of_a_module = self.module.is_empty() && !module.is_empty();
        if self.function.is_empty() || is_nearest_of_a_module {
            function.clone_into(&mut self.function);
            module.clone_into(&mut self.module);
        }
    }

    /// Notes that `program` waits. Whether it was not known to.
    pub fn waits(&mut self, program: &str) -> bool {
        if let Some(times) = self.waiting.get_mut(program) {
            *times = times.saturating_add(1);
            return false;
        }
        if self.waiting.len() == MOST_WAITING {
            return false;
        }
        self.waiting.insert(program.to_owned(), 1);
        true
    }

    /// Lets go who only waited: the one that keeps a CPU busy is the cause.
    pub fn begin_with_the_cause(&mut self) {
        *self = Self {
            seconds: self.seconds,
            waiting: std::mem::take(&mut self.waiting),
            ..Self::default()
        };
    }

    #[must_use]
    pub fn is_of_nvidia(&self) -> bool {
        self.module.starts_with(NVIDIA)
    }

    /// Whose code it was in, as a part of a sentence.
    #[must_use]
    pub fn owner(&self) -> String {
        match self.module.as_str() {
            "" => "the kernel".to_owned(),
            _ if self.is_of_nvidia() => "NVIDIA's driver".to_owned(),
            module => format!("the kernel module {module}"),
        }
    }

    /// `NVIDIA's driver (btreeUnlink)`
    #[must_use]
    pub fn place(&self) -> String {
        let owner = self.owner();
        if self.function.is_empty() {
            owner
        } else {
            format!("{owner} ({})", self.function)
        }
    }

    /// `blender is stuck in NVIDIA's driver (btreeUnlink) · 11 min · 7
    /// programs wait`
    #[must_use]
    pub fn words(&self) -> String {
        let mut words = match (self.program.as_str(), self.cpu) {
            ("", _) => format!("{} does not answer", self.owner()),
            (program, Some(_)) => format!("{program} is stuck in {}", self.place()),
            (program, None) => format!("{program} waits in {}", self.place()),
        };
        if self.seconds > 0 {
            let seconds = i64::try_from(self.seconds).unwrap_or(i64::MAX);
            words = format!("{words} · {}", span_words(seconds));
        }
        let others = self.waiting.keys().filter(|name| **name != self.program);
        match others.count() {
            0 => words,
            1 => format!("{words} · 1 program waits"),
            others => format!("{words} · {others} programs wait"),
        }
    }

    /// The functions from the one it was in on, the nearest first.
    fn way(&self) -> impl Iterator<Item = &str> {
        let names = self.stack.iter();
        let names = names.filter_map(|frame| frame.split(' ').next());
        names.skip_while(|name| *name != self.function)
    }

    /// `intermapDelDmaMapping ← dmaFreeMapping_GM107`: who called the
    /// function it was in.
    #[must_use]
    pub fn callers(&self, most: usize) -> String {
        let callers: Vec<_> = self.way().skip(1).take(most).collect();
        callers.join(" ← ")
    }

    /// What finds the reports of others: the functions, without addresses.
    #[must_use]
    pub fn search(&self) -> Option<String> {
        let mut names: Vec<_> = self.way().take(SEARCHED).collect();
        if names.is_empty() {
            return None;
        }
        names.extend(Some(self.module.as_str()).filter(|module| !module.is_empty()));
        Some(names.join(" "))
    }
}

/// What finds the reports of others where the kernel tells of no stack: the
/// names in `lines` that only the driver's source has.
#[must_use]
pub fn names_in<'a>(lines: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let mut names: Vec<&str> = Vec::new();
    for word in lines
        .into_iter()
        .flat_map(|line| line.split([' ', ':', '(']))
    {
        let word = word.trim_matches(|it: char| !it.is_ascii_alphanumeric());
        if is_a_name(word) && !names.contains(&word) && names.len() < SEARCHED {
            names.push(word);
        }
    }
    (!names.is_empty()).then(|| names.join(" "))
}

/// `intermapRegisterDmaMapping`, `gpu_vaspace.c` or `NV_ERR_NO_MEMORY`.
fn is_a_name(word: &str) -> bool {
    let is_plain = |it: char| it.is_ascii_alphanumeric() || matches!(it, '_' | '.');
    let mut letters = word.chars().skip(1);
    word.len() >= LEAST_NAME
        && word.chars().all(is_plain)
        && word.starts_with(|it: char| it.is_ascii_alphabetic())
        && (word.contains('_') || letters.any(|it| it.is_ascii_uppercase()))
        && !EVERYDAY_NAMES.contains(&word)
}

/// What ran when it happened: whoever looks for the same trouble needs it.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Versions {
    /// `6.12.122+deb13-amd64`
    pub kernel: String,
    /// `620.85.02`, of NVIDIA's.
    pub nvidia: String,
    /// It is the one with open kernel modules.
    pub is_open: bool,
}

impl Versions {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.kernel.is_empty() && self.nvidia.is_empty()
    }

    /// Takes in what a line says that the kernel writes when it starts, or
    /// the driver when it is loaded.
    pub fn take(&mut self, line: &str) {
        if let Some(rest) = line.strip_prefix("Linux version ") {
            let kernel = rest.split(' ').next().unwrap_or_default();
            kernel.clone_into(&mut self.kernel);
        } else if let Some((_, rest)) = line.split_once("NVRM: loading NVIDIA UNIX")
            && let Some(version) = rest.split_whitespace().find(|word| is_version(word))
        {
            version.clone_into(&mut self.nvidia);
            self.is_open = rest.contains("Open Kernel Module");
        }
    }

    /// `620.85.02 (open)`
    #[must_use]
    pub fn driver(&self) -> Option<String> {
        let kind = if self.is_open { " (open)" } else { "" };
        (!self.nvidia.is_empty()).then(|| format!("{}{kind}", self.nvidia))
    }

    /// Where NVIDIA wants to hear of it.
    #[must_use]
    pub const fn tracker(&self) -> &'static str {
        if self.is_open {
            "github.com/NVIDIA/open-gpu-kernel-modules/issues"
        } else {
            "forums.developer.nvidia.com/c/gpu-graphics/linux/148"
        }
    }
}

/// `620.85.02`, and not `x86_64`.
fn is_version(word: &str) -> bool {
    let mut parts = word.split('.');
    let is_number = |part: &str| !part.is_empty() && part.bytes().all(|it| it.is_ascii_digit());
    word.contains('.') && parts.all(is_number)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stuck() -> Trace {
        let mut trace = Trace {
            program: "blender".to_owned(),
            cpu: Some(15),
            seconds: 651,
            ..Trace::default()
        };
        for function in ["btreeUnlink", "btreeUnlink", "intermapDelDmaMapping"] {
            trace.step(function, "nvidia");
        }
        trace.step("do_syscall_64", "");
        trace
    }

    #[test]
    fn a_standstill_says_who_is_stuck_where_and_what_to_search_for() {
        let mut trace = stuck();
        assert_eq!(trace.stack.len(), 3, "the first one is named twice");
        assert!(trace.waits("chrome") && trace.waits("nvidia-smi"));
        assert!(!trace.waits("chrome") && trace.waits("blender"));
        assert_eq!(
            trace.words(),
            "blender is stuck in NVIDIA's driver (btreeUnlink) · 10 min · 2 programs wait"
        );
        let search = trace.search().unwrap();
        assert_eq!(search, "btreeUnlink intermapDelDmaMapping nvidia");
        assert_eq!(trace.callers(2), "intermapDelDmaMapping ← do_syscall_64");
    }

    #[test]
    fn a_line_of_the_driver_names_what_to_search_for() {
        let found = |line| names_in([line]);
        assert_eq!(
            found("NVRM: intermapRegisterDmaMapping: Failed to insert new mapping node"),
            Some("intermapRegisterDmaMapping".to_owned())
        );
        assert_eq!(
            found(
                "NVRM: GPU1 nvAssertFailedNoLog: Assertion failed: NV_OK == status @ gpu_vaspace.c:4155"
            ),
            Some("gpu_vaspace.c".to_owned())
        );
        assert_eq!(found("nvidia-modeset: it timed out at 0x1f"), None);
    }

    #[test]
    fn the_nearest_module_is_named_and_not_the_lock_it_spins_on() {
        let mut trace = Trace::default();
        assert_eq!(
            (trace.words(), trace.search()),
            ("the kernel does not answer".to_owned(), None)
        );
        trace.step("native_queued_spin_lock_slowpath", "");
        assert_eq!(
            trace.place(),
            "the kernel (native_queued_spin_lock_slowpath)"
        );
        trace.step("ext4_map_blocks", "ext4");
        trace.step("nvme_queue_rq", "nvme");
        assert_eq!(trace.place(), "the kernel module ext4 (ext4_map_blocks)");
        trace.begin_with_the_cause();
        assert_eq!(trace, Trace::default());
    }

    #[test]
    fn the_versions_are_read_from_what_each_start_writes() {
        let mut versions = Versions::default();
        assert!(versions.is_empty());
        for line in [
            "Linux version 6.12.122+deb13-amd64 (debian-kernel@lists.debian.org) (gcc 14)",
            "NVRM: loading NVIDIA UNIX Open Kernel Module for x86_64  620.85.02  Release Build",
            "NVRM: GPU at PCI:0000:01:00: GPU-1",
        ] {
            versions.take(line);
        }
        assert_eq!(versions.kernel, "6.12.122+deb13-amd64");
        assert_eq!(versions.driver().unwrap(), "620.85.02 (open)");
        assert!(versions.tracker().starts_with("github.com/NVIDIA"));
        versions.take("NVRM: loading NVIDIA UNIX x86_64 Kernel Module  535.54.03  Tue Jun  6");
        assert_eq!(versions.driver().unwrap(), "535.54.03");
    }
}
