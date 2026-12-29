//! Optional host evidence. A monitor may log vectors of limits by slot,
//! whereas the fast reader knows each GPU by its persistent identifier.

use dgxtop_core::event::LimitChange;
use dgxtop_core::event::power::Limit;
use dgxtop_core::event::system::{LimitBaseline, SystemLine};
use dgxtop_core::text::sanitize_message;

use super::{JOURNAL, NEAR_MS, Reading, Recorder, describe, same_watts, update};

pub(super) fn slot(name: &str) -> (&str, Option<&str>) {
    if let Some(rest) = name.strip_prefix("GPU ") {
        return ("GPU", rest.split_whitespace().next());
    }
    (name, None)
}

/// Ordered by specificity when the journal has several possible leads.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Activity {
    Driver,
    Handoff,
    Policy,
    Request,
    Applied,
}

/// Never keep an entire invocation, environment, user or working directory.
pub(in crate::events) struct Hint {
    boot: String,
    pub(super) at_ms: i64,
    pub(super) kind: Activity,
    pub(super) label: &'static str,
    pub(super) detail: String,
    device: Option<String>,
    target: Option<f64>,
}

impl Hint {
    fn of(line: &SystemLine) -> Option<Self> {
        let text = line.text.as_str();
        let mut hint = Self {
            boot: line.boot.clone(),
            at_ms: line.at_ms,
            kind: Activity::Driver,
            label: "driver activity nearby",
            detail: String::new(),
            device: None,
            target: None,
        };
        if text.starts_with("CPU long/short W: ") {
            hint.label = "power-cap reported settings";
            hint.kind = Activity::Policy;
            hint.detail = hint.label.to_owned();
        } else if let Some(command) = text.split_once("COMMAND=").map(|(_, rest)| rest) {
            let mut args = command.split_whitespace();
            if !args.next()?.ends_with("/nvidia-smi") {
                return None;
            }
            while let Some(arg) = args.next() {
                match arg {
                    "-i" | "--id" => hint.device = Some(args.next()?.to_owned()),
                    "-pl" | "--power-limit" => hint.target = Some(args.next()?.parse().ok()?),
                    _ => {
                        if let Some(id) = arg.strip_prefix("--id=") {
                            hint.device = Some(id.to_owned());
                        }
                        if let Some(value) = arg.strip_prefix("--power-limit=") {
                            hint.target = Some(value.parse().ok()?);
                        }
                    }
                }
            }
            hint.label = "nvidia-smi request nearby";
            hint.kind = Activity::Request;
            hint.detail = format!("nvidia-smi requested {} W", hint.target?);
        } else if let Some(body) = text.strip_prefix("Power limit for GPU ") {
            let (device, watts) = body.split_once(" was set to ")?;
            hint.device = Some(device.to_owned());
            hint.target = Some(watts.split_whitespace().next()?.parse().ok()?);
            hint.kind = Activity::Applied;
            hint.label = "nvidia-smi reported a limit";
            hint.detail = format!("nvidia-smi reported {} W", hint.target?);
        } else {
            let mut words = text.split_whitespace();
            let action = match words.next()? {
                "[gpu-passthrough]" if words.next()?.starts_with("Return") => {
                    hint.kind = Activity::Handoff;
                    hint.label = "VM handoff nearby";
                    "GPU returning to host"
                }
                "vfio-pci" => "VFIO driver activity",
                "nvidia" => "NVIDIA driver activity",
                _ => return None,
            };
            let pci = words.next()?.trim_end_matches(':');
            if !pci.contains(':')
                || !pci
                    .bytes()
                    .all(|it| it.is_ascii_hexdigit() || matches!(it, b':' | b'.'))
            {
                return None;
            }
            hint.detail = format!("{action} at {pci}");
            hint.device = Some(pci.to_owned());
        }
        Some(hint)
    }

    pub(super) fn matches(&self, name: &str, change: &LimitChange) -> bool {
        if self.boot != change.boot
            || self.at_ms.abs_diff(change.observed_ms) > NEAR_MS.unsigned_abs()
        {
            return false;
        }
        if self.kind == Activity::Policy {
            return true;
        }
        if !name.starts_with("GPU ") || self.target.is_some_and(|w| !same_watts(w, change.after_w))
        {
            return false;
        }
        let Some(device) = self.device.as_deref() else {
            return true;
        };
        if device.contains(':') {
            // A vector in the journal carries slot numbers only. An adjacent
            // VM handoff is a clue, not a slot-to-PCI address mapping.
            return (change.source == JOURNAL && self.kind == Activity::Handoff)
                || name.split_whitespace().any(|part| {
                    // nvidia-smi can pad the PCI domain to eight digits.
                    part.trim_start_matches('0')
                        .eq_ignore_ascii_case(device.trim_start_matches('0'))
                });
        }
        device == change.id || name.split_whitespace().nth(1) == Some(device)
    }
}

/// The monitor's GPU vector can shrink while a guest owns one card. Other
/// GPUs can move down a slot, so wait for the full vector before comparing.
fn snapshot(line: &SystemLine, baseline: &mut LimitBaseline) -> Vec<Limit> {
    let text = line.text.as_str();
    let long = text.strip_prefix("power limits (CPU long, CPU short, GPUs) are now [");
    let named = text.strip_prefix("CPU long/short W: [");
    let Some((vector, tail)) = long.or(named).and_then(|s| s.split_once(']')) else {
        return vec![];
    };
    let mut values: Vec<_> = vector
        .split(',')
        .map(|w| w.trim().parse::<f64>().ok())
        .collect();
    let mut models = Vec::new();
    if named.is_some()
        && let Some(cards) = tail.strip_prefix(" | ")
    {
        for card in cards.split(", ") {
            let Some((model, value)) = card.strip_suffix(" W").and_then(|s| s.rsplit_once(' '))
            else {
                return vec![];
            };
            let label = model.strip_prefix("NVIDIA GeForce ").unwrap_or(model);
            models.push(sanitize_message(label));
            values.push(value.parse().ok());
        }
    }
    if values.len() < 2 {
        return vec![];
    }
    if baseline.boot != line.boot {
        *baseline = LimitBaseline {
            boot: line.boot.clone(),
            ..LimitBaseline::default()
        };
    }
    let gpus = values.len() - 2;
    if gpus < baseline.models.len() {
        values.truncate(2);
    } else {
        // A host first seen with one GPU assigned to a guest can regain
        // additional slots, or enumerate cards in a different order. Do
        // not compare a slot with a different model or an ambiguous index.
        for (i, previous) in baseline.models.iter().enumerate() {
            let changed = match models.get(i) {
                Some(model) if !previous.is_empty() => model != previous,
                _ => gpus != baseline.models.len(),
            };
            if changed {
                baseline.readings.remove(&format!("GPU {i}"));
            }
        }
        if models.is_empty() {
            baseline.models.resize(gpus, String::new());
        } else {
            baseline.models = models;
        }
    }
    values
        .into_iter()
        .enumerate()
        .filter_map(|(i, watts)| {
            let id = match i {
                0 => "CPU 0 PL1".to_owned(),
                1 => "CPU 0 PL2".to_owned(),
                _ => format!("GPU {}", i - 2),
            };
            let model = i
                .checked_sub(2)
                .and_then(|index| baseline.models.get(index));
            let name = model
                .filter(|model| !model.is_empty())
                .map_or_else(|| id.clone(), |model| format!("{id} {model}"));
            Some(Limit {
                id,
                name,
                watts: watts?,
            })
        })
        .collect()
}

impl Recorder {
    pub(in crate::events) fn read_limits(&mut self, now_ms: i64) {
        let read = self
            .system
            .power_after(self.progress.limit_cursor.as_deref());
        if read.cursor.is_some() {
            self.progress.limit_cursor = read.cursor;
        }
        let previous = self.limit_hints.len();
        self.limit_hints
            .extend(read.lines.iter().filter_map(Hint::of));
        for line in &read.lines {
            for limit in snapshot(line, &mut self.progress.journal_limits) {
                let change = update(
                    &mut self.progress.journal_limits,
                    &line.boot,
                    line.at_ms,
                    &limit,
                    Reading::Journal,
                );
                if let Some(change) = change {
                    self.report_change(&limit.name, change);
                }
            }
        }
        self.add_limit_context(previous);
        self.limit_hints
            .retain(|hint| hint.boot == self.boot && hint.at_ms >= now_ms.saturating_sub(NEAR_MS));
    }

    fn add_limit_context(&mut self, previous: usize) {
        let new = &self.limit_hints[previous..];
        let Some(first_ms) = new.iter().map(|hint| hint.at_ms).min() else {
            return;
        };
        // Sensor reports normally arrive before the next journal poll.
        let recent = self
            .log
            .events()
            .iter()
            .rev()
            .take_while(|it| it.event.at_ms >= first_ms.saturating_sub(NEAR_MS));
        let numbers: Vec<_> = recent
            .filter_map(|it| {
                let event = &it.event;
                let change = event.limit_change.as_ref()?;
                new.iter()
                    .any(|hint| hint.matches(&event.subject, change))
                    .then_some(it.number)
            })
            .collect();
        for number in numbers {
            self.log
                .change(number, |event| describe(event, &self.limit_hints));
        }
    }
}
