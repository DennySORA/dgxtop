//! Reads the report that the kernel writes of a standstill or a crash, line
//! by line (D-181): who it is about, where that was and who called it. The
//! registers, the lists of modules and the stacks of the other CPUs, which
//! are most of a report, are left to the journal.

use dgxtop_core::event::trace::Trace;

/// What a task does that waits: where it does so is what matters.
const WAITS: [&str; 9] = [
    "__schedule",
    "schedule",
    "io_schedule",
    "__wait_for_common",
    "wait_for_completion",
    "rwsem_down_",
    "down_",
    "__mutex_lock",
    "mutex_lock",
];
/// From here on every stack is the same: a program that asks the kernel, or
/// a thread of its own.
const ENTRIES: [&str; 7] = [
    "__x64_sys_",
    "__arm64_sys_",
    "do_syscall_64",
    "invoke_syscall",
    "entry_SYSCALL",
    "ret_from_fork",
    "kthread",
];
const NOISE: [&str; 6] = [
    "Modules linked in:",
    "Code: ",
    "Tainted: ",
    "\"echo 0 >",
    "RIP: 0033:",
    "Call ",
];
/// The names before a colon that are no registers.
const NO_REGISTERS: [&str; 5] = ["RIP", "CPU", "pc", "lr", "PC"];

/// How far a report was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Head,
    Stack,
    /// What interrupted it stands above its own stack.
    Interrupt,
    Over,
}

/// Reads one report after the line that opens it.
#[derive(Debug)]
pub(super) struct Reader {
    part: Part,
}

impl Reader {
    /// Takes the line in that opens a report, into what is known of the same
    /// trouble. Returns whether that says something new.
    pub(super) fn open(text: &str, trace: &mut Trace) -> (Self, bool) {
        let mut reader = Self { part: Part::Head };
        let is_new = if let Some((task, rest)) = blocked_task(text) {
            reader.open_of_one_that_waits(task, rest, trace)
        } else if is_of_a_busy_cpu(text) {
            reader.open_of_a_busy_cpu(text, trace)
        } else {
            // A crash can take several lines to say what it is.
            if !trace.stack.is_empty() {
                reader.part = Part::Over;
            }
            true
        };
        (reader, is_new)
    }

    fn open_of_one_that_waits(&mut self, task: &str, rest: &str, trace: &mut Trace) -> bool {
        let (name, pid) = program(task);
        let is_new = trace.waits(name);
        if trace.cpu.is_none() {
            trace.seconds = trace.seconds.max(number_after(rest, "more than "));
            if trace.program.is_empty() && trace.stack.is_empty() {
                name.clone_into(&mut trace.program);
                trace.pid = pid;
            }
        }
        if trace.program != name || !trace.stack.is_empty() {
            self.part = Part::Over;
        }
        is_new
    }

    fn open_of_a_busy_cpu(&mut self, text: &str, trace: &mut Trace) -> bool {
        let last = text.rsplit_once('[');
        let task = last.and_then(|(_, task)| task.trim_end().strip_suffix(']'));
        let (name, pid) = task.map_or(("", None), program);
        let seconds = number_after(text, "stuck for ");
        if let Some(cpu) = trace.cpu {
            self.part = Part::Over;
            let is_same = number_after(text, "CPU#") == u64::from(cpu);
            if is_same || name.is_empty() || name == trace.program {
                trace.seconds = trace.seconds.max(seconds);
                return false;
            }
            // It spins for what the first one holds.
            return trace.waits(name);
        }
        trace.begin_with_the_cause();
        name.clone_into(&mut trace.program);
        trace.pid = pid;
        trace.seconds = trace.seconds.max(seconds);
        let cpu = ["CPU#", "on cpu "].into_iter();
        let cpu = cpu.filter(|mark| text.contains(mark));
        let mut cpu = cpu.map(|mark| number_after(text, mark));
        trace.cpu = cpu.next().and_then(|cpu| u32::try_from(cpu).ok());
        true
    }

    /// Takes the next line in; whether it is worth to be kept.
    pub(super) fn read(&mut self, line: &str, trace: &mut Trace) -> bool {
        let text = line.trim();
        if self.part == Part::Over {
            return false;
        }
        if let Some(mark) = text.strip_prefix('<') {
            self.part = match mark {
                "/TASK>" => Part::Over,
                "TASK>" => Part::Stack,
                // `</IRQ>` leads back to the stack.
                mark if mark.starts_with('/') => Part::Stack,
                _ => Part::Interrupt,
            };
            return false;
        }
        let is_of_the_others = text.starts_with("Sending NMI") || text.starts_with("NMI backtrace");
        if text.starts_with("---[") || (is_of_the_others && !trace.stack.is_empty()) {
            self.part = Part::Over;
            return false;
        }
        if text.starts_with("Call ") {
            self.part = Part::Stack;
            return false;
        }
        let is_frame = match self.part {
            Part::Head => place(text).or_else(|| place_of_a_warning(text)),
            Part::Stack => frame(text),
            Part::Interrupt | Part::Over => return false,
        };
        if let Some((function, module)) = is_frame {
            if trace.stack.is_empty() && is_one_of(function, &WAITS) {
                return false;
            }
            if is_one_of(function, &ENTRIES) {
                self.part = Part::Over;
                return false;
            }
            trace.step(function, module);
            return true;
        }
        if let Some((_, rest)) = text.split_once("Comm: ")
            && trace.program.is_empty()
        {
            take_program(text, rest, trace);
        }
        !is_noise(line)
    }
}

/// `CPU: 15 UID: 1000 PID: 4242 Comm: blender Tainted: G …`
fn take_program(text: &str, rest: &str, trace: &mut Trace) {
    let name = rest.split(" Tainted").next().unwrap_or(rest);
    let name = name.split(" Not tainted").next().unwrap_or(name);
    name.trim().clone_into(&mut trace.program);
    trace.pid = u32::try_from(number_after(text, "PID: ")).ok();
    if trace.cpu.is_none() {
        trace.cpu = u32::try_from(number_after(text, "CPU: ")).ok();
    }
}

fn is_one_of(function: &str, names: &[&str]) -> bool {
    names.iter().any(|name| function.starts_with(name))
}

fn is_of_a_busy_cpu(text: &str) -> bool {
    let words = ["soft lockup", "hard LOCKUP", "stall"];
    words.iter().any(|word| text.contains(word))
}

/// `chrome:858535` and the rest of `INFO: task chrome:858535 blocked for
/// more than 120 seconds.`
fn blocked_task(text: &str) -> Option<(&str, &str)> {
    text.split_once("task ")?.1.split_once(" blocked for ")
}

/// `kworker/15:2:1234`: a name can hold colons too.
fn program(task: &str) -> (&str, Option<u32>) {
    match task.rsplit_once(':') {
        Some((name, pid)) => (name, pid.parse().ok()),
        None => (task, None),
    }
}

/// The whole number after `mark`, or 0.
fn number_after(text: &str, mark: &str) -> u64 {
    let rest = text.split_once(mark).map_or("", |(_, rest)| rest);
    let end = rest.find(|it: char| !it.is_ascii_digit());
    let digits = rest.get(..end.unwrap_or(rest.len()));
    digits.and_then(|it| it.parse().ok()).unwrap_or(0)
}

/// `btreeUnlink` and `nvidia` of `btreeUnlink+0x1df/0x360 [nvidia]`. What
/// only lay on the stack, marked by a `?`, is no frame.
fn frame(text: &str) -> Option<(&str, &str)> {
    let (function, rest) = text.split_once("+0x")?;
    if function.is_empty() || function.contains(' ') {
        return None;
    }
    let module = rest.split_once('[').and_then(|(_, it)| it.split_once(']'));
    let module = module.map_or("", |(module, _)| module);
    // `.isra.0` is of the compiler, and a build's id can follow a module.
    let function = function.split('.').next()?;
    Some((function, module.split(' ').next()?))
}

/// Where the CPU was, as x86 (`RIP: 0010:`) and arm64 (`pc : `) say it.
fn place(text: &str) -> Option<(&str, &str)> {
    let x86 = text.strip_prefix("RIP: 0010:");
    x86.or_else(|| text.strip_prefix("pc : ")).and_then(frame)
}

/// `WARNING: CPU: 3 PID: 7 at drivers/a.c:12 function+0x1/0x2 [module]`
fn place_of_a_warning(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("WARNING: ")?;
    let place = rest.find("+0x")?;
    let begin = rest.get(..place)?.rfind(' ')? + 1;
    frame(rest.get(begin..)?)
}

/// What no person reads in a report.
fn is_noise(line: &str) -> bool {
    let text = line.trim();
    // A list of modules goes on over several lines.
    let is_list = line.starts_with(' ') && !text.contains("+0x") && !text.contains(": ");
    let is_register = text.split_once(':').is_some_and(|(name, rest)| {
        let name = name.trim();
        let begin = rest.trim_start().as_bytes().get(..4);
        name.len() <= 6
            && !NO_REGISTERS.contains(&name)
            && begin.is_some_and(|begin| begin.iter().all(u8::is_ascii_hexdigit))
    });
    text.is_empty()
        || is_list
        || is_register
        || text.starts_with("? ")
        || NOISE.iter().any(|mark| text.starts_with(mark))
}

/// The module that a line names in brackets after its function.
pub(super) fn module_of(text: &str) -> Option<&str> {
    place_of_a_warning(text).map(|(_, module)| module)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOFT_LOCKUP: &str = "watchdog: BUG: soft lockup - CPU#15 stuck for 26s! [blender:4242]
Modules linked in: nvme_fabrics nvme_keyring tcp_diag
 snd_intel_sdw_acpi btintel snd_rawmidi
CPU: 15 UID: 1000 PID: 4242 Comm: blender Tainted: G           OE      6.12.122
Tainted: [O]=OOT_MODULE, [E]=UNSIGNED_MODULE
Hardware name: Example Board, BIOS 1.0
RIP: 0010:btreeUnlink+0x1df/0x360 [nvidia]
Code: ff 66 2e 0f 1f 84
RSP: 0018:ffffce184d47f458 EFLAGS: 00000206
FS:  00007f89fda61e80(0000) GS:ffff88dcbf580000(0000) knlGS:0000000000000000
Call Trace:
 <IRQ>
 watchdog_timer_fn+0x1/0x2
 </IRQ>
 <TASK>
 intermapDelDmaMapping+0xb3/0x160 [nvidia]
 ? dmaFreeMap_IMPL+0x35/0x40 [nvidia]
 virtmemUnmapFrom_IMPL.isra.0+0x3d2/0x916 [nvidia]
 __x64_sys_ioctl+0x94/0xc0
 do_syscall_64+0x87/0x1b0
RIP: 0033:0x7f8a01d1859b
 </TASK>
Sending NMI from CPU 15 to CPUs 0-14,16-31:
CPU: 9 UID: 1000 PID: 4300 Comm: chrome Tainted: G";

    const HUNG_TASK: &str = "INFO: task nvidia-smi:42 blocked for more than 120 seconds.
      Tainted: G           OEL     6.12.122
\"echo 0 > /proc/sys/kernel/hung_task_timeout_secs\" disables this message.
task:nvidia-smi      state:D stack:0     pid:42   tgid:42   ppid:2      flags:0x00004000
Call Trace:
 <TASK>
 __schedule+0x4ea/0xbe0
 rwsem_down_read_slowpath+0x260/0x4a0
 down_read+0x48/0xa0
 os_acquire_rwlock_read+0x2b/0x40 [nvidia]
 rmapiLockAcquire+0x2ac/0x350 [nvidia]
 </TASK>";

    /// Reads a report into `trace`; the lines that are kept.
    fn read<'a>(report: &'a str, trace: &mut Trace) -> Vec<&'a str> {
        let mut lines = report.lines();
        let opening = lines.next().unwrap();
        let (mut reader, is_new) = Reader::open(opening, trace);
        let kept = lines.filter(|line| reader.read(line, trace));
        let kept: Vec<&str> = kept.collect();
        is_new.then_some(opening).into_iter().chain(kept).collect()
    }

    #[test]
    fn a_soft_lockup_names_the_program_its_place_and_who_called_it() {
        let mut trace = Trace::default();
        let kept = read(SOFT_LOCKUP, &mut trace);
        assert_eq!((trace.program.as_str(), trace.pid), ("blender", Some(4242)));
        assert_eq!((trace.cpu, trace.seconds), (Some(15), 26));
        assert_eq!(
            trace.stack,
            [
                "btreeUnlink [nvidia]",
                "intermapDelDmaMapping [nvidia]",
                "virtmemUnmapFrom_IMPL [nvidia]"
            ]
        );
        assert_eq!(kept.len(), 6, "without registers and modules: {kept:?}");
        assert!(kept[1].contains("Comm: blender") && kept[3].starts_with("RIP: 0010"));

        // Twenty more of them say only how long it goes on.
        let later = SOFT_LOCKUP.replace("26s", "651s");
        assert_eq!(read(&later, &mut trace), [] as [&str; 0]);
        assert_eq!((trace.seconds, trace.stack.len()), (651, 3));
    }

    #[test]
    fn who_waits_is_not_the_cause_once_a_busy_cpu_is_known() {
        let mut trace = Trace::default();
        read(HUNG_TASK, &mut trace);
        assert_eq!(trace.stack[0], "os_acquire_rwlock_read [nvidia]");
        assert_eq!((trace.program.as_str(), trace.cpu), ("nvidia-smi", None));
        read(SOFT_LOCKUP, &mut trace);
        assert_eq!((trace.program.as_str(), trace.cpu), ("blender", Some(15)));
        assert_eq!(trace.function, "btreeUnlink");
        read(HUNG_TASK, &mut trace);
        assert_eq!((trace.waiting["nvidia-smi"], trace.stack.len()), (2, 3));
        let other = "watchdog: BUG: soft lockup - CPU#3 stuck for 22s! [kworker/3:1:77]";
        assert_eq!(read(other, &mut trace), [other]);
        assert_eq!(trace.waiting["kworker/3:1"], 1);
    }

    #[test]
    fn a_stall_names_its_cpu_only_in_the_lines_after_it() {
        let mut trace = Trace::default();
        read(
            "rcu: INFO: rcu_preempt detected stalls on CPUs/tasks:
rcu: \t15-...0: (1 GPs behind) idle=1a2c
Sending NMI from CPU 3 to CPUs 15:
NMI backtrace for cpu 15
CPU: 15 PID: 77 Comm: my program Not tainted 6.17.0-1026-nvidia
pc : spin+0x1/0x20 [nvidia 4f2a]
lr : spin+0x9/0x20 [nvidia 4f2a]
x29: ffff8000a1b2c3d4 x28: 0000000000000000
Call trace:
 spin+0x1/0x20 [nvidia 4f2a] (P)
 caller+0x1/0x20",
            &mut trace,
        );
        assert_eq!(
            (trace.program.as_str(), trace.cpu),
            ("my program", Some(15))
        );
        assert_eq!(trace.stack, ["spin [nvidia]", "caller"]);
    }

    #[test]
    fn a_crash_is_read_like_a_standstill() {
        let mut trace = Trace::default();
        read(
            "BUG: kernel NULL pointer dereference, address: 0000000000000008
#PF: supervisor read access in kernel mode
CPU: 3 PID: 9 Comm: train Tainted: G
RIP: 0010:uvm_get+0x1/0x2 [nvidia_uvm]
Call Trace:
 uvm_ioctl+0x1/0x2 [nvidia_uvm]
---[ end trace 0000000000000000 ]---
RIP: 0010:uvm_get+0x1/0x2 [nvidia_uvm]",
            &mut trace,
        );
        assert_eq!(trace.program, "train");
        assert_eq!(
            trace.stack,
            ["uvm_get [nvidia_uvm]", "uvm_ioctl [nvidia_uvm]"]
        );
        let (mut reader, is_new) = Reader::open("Kernel panic - not syncing", &mut trace);
        assert!(is_new && !reader.read("Call Trace:", &mut trace));
    }

    #[test]
    fn a_warning_names_its_module() {
        for text in [
            "WARNING: CPU: 3 PID: 7 at drivers/a.c:12 nv_x+0x1/0x2 [nvidia_drm]",
            "WARNING: drivers/a.c:12 at nv_x+0x1/0x2 [nvidia_drm], CPU#3: blender/7",
        ] {
            assert_eq!(module_of(text), Some("nvidia_drm"), "{text}");
        }
        assert_eq!(module_of("WARNING: something else"), None);
    }
}
