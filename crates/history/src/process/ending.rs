//! How a run ended (D-76), from what dgxtop can see without root: its own
//! signals, a zombie's wait status, the errors of the GPUs and the kernel's
//! OOM-kill count. Who else signalled a process is not visible to an
//! unprivileged reader; a wait status says only which signal it was.

use std::collections::BTreeMap;

use dgxtop_core::action::Signal;
use dgxtop_core::gpu_error::{is_of_a_program, reported_errors};
use dgxtop_core::process_history::EndCause;
use dgxtop_core::process_probe::ExitStatus;
use dgxtop_core::snapshot::Snapshot;

/// A signal dgxtop sent and an error of a GPU count as the cause of an end
/// this soon after.
pub(super) const CAUSE_WINDOW_NS: u64 = 60 * 1_000_000_000;

const SIGKILL: u8 = 9;

/// What was known when a run was found ended.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct EndEvidence {
    /// The signal dgxtop sent it within [`CAUSE_WINDOW_NS`].
    pub(super) signal: Option<Signal>,
    /// Its wait status, read while it was a zombie.
    pub(super) status: Option<ExitStatus>,
    /// The kernel's OOM-kill count rose since the previous probe.
    pub(super) oom_rose: bool,
    /// The driver reported this error of one of its GPUs within
    /// [`CAUSE_WINDOW_NS`].
    pub(super) gpu_error: Option<u16>,
    /// It was restored at startup and never listed since.
    pub(super) while_away: bool,
}

/// The last error the driver reported of each GPU, by what the GPU is called.
#[derive(Debug, Default)]
pub(super) struct GpuFaults(BTreeMap<String, GpuFault>);

#[derive(Debug, Clone, Copy)]
struct GpuFault {
    code: u16,
    /// On the boot clock.
    at_ns: u64,
    /// It was the fault of a run that is over.
    is_spent: bool,
}

impl GpuFaults {
    /// Takes over what `snapshot` tells. A GPU that is gone tells nothing
    /// more: its last error stays.
    pub(super) fn follow(&mut self, snapshot: &Snapshot, now_ns: u64) {
        for error in reported_errors(snapshot, now_ns) {
            let known = self.0.get(&error.label);
            if known.is_none_or(|known| known.at_ns != error.at_ns) {
                let fault = GpuFault {
                    code: error.code,
                    at_ns: error.at_ns,
                    is_spent: false,
                };
                self.0.insert(error.label, fault);
            }
        }
    }

    /// The error that may have ended a run on `gpus` now.
    pub(super) fn recent(&self, gpus: &[String], now_ns: u64) -> Option<u16> {
        let its = gpus.iter().filter_map(|gpu| self.0.get(gpu));
        let mut recent = its.filter(|fault| {
            !fault.is_spent && now_ns.saturating_sub(fault.at_ns) <= CAUSE_WINDOW_NS
        });
        recent.next().map(|fault| fault.code)
    }

    /// The error `code` explains how a run on `gpus` ended. One that was a
    /// program's own fault explains no other.
    pub(super) fn explained(&mut self, code: u16, gpus: &[String]) {
        for (gpu, fault) in &mut self.0 {
            let is_it = fault.code == code && gpus.contains(gpu);
            fault.is_spent |= is_it && is_of_a_program(code);
        }
    }
}

/// dgxtop's own signal first (it is why the process ended, whatever its
/// status), then an error of its GPU unless it ended well, then the OOM
/// killer where its count rose as the run ended with a SIGKILL or no status,
/// then the status, else not visible.
pub(super) const fn end_cause(evidence: EndEvidence) -> EndCause {
    if evidence.while_away {
        return EndCause::WhileAway;
    }
    if let Some(signal) = evidence.signal {
        return EndCause::SignaledByDgxtop(signal);
    }
    let ended_well = matches!(evidence.status, Some(ExitStatus::Exited(0)));
    if let Some(error) = evidence.gpu_error
        && !ended_well
    {
        return EndCause::GpuError(error);
    }
    match evidence.status {
        Some(ExitStatus::Signaled(SIGKILL)) | None if evidence.oom_rose => EndCause::OutOfMemory,
        Some(ExitStatus::Signaled(signal)) => EndCause::Signal(signal),
        Some(ExitStatus::Exited(code)) => EndCause::Exit(code),
        None => EndCause::NotVisible,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cause(signal: Option<Signal>, status: Option<ExitStatus>, oom_rose: bool) -> EndCause {
        end_cause(EndEvidence {
            signal,
            status,
            oom_rose,
            ..EndEvidence::default()
        })
    }

    #[test]
    fn dgxtops_signal_explains_any_end() {
        assert_eq!(
            cause(Some(Signal::Sigterm), Some(ExitStatus::Exited(0)), true),
            EndCause::SignaledByDgxtop(Signal::Sigterm)
        );
    }

    #[test]
    fn a_rising_oom_count_explains_a_sigkill_or_a_silent_end() {
        assert_eq!(
            cause(None, Some(ExitStatus::Signaled(9)), true),
            EndCause::OutOfMemory
        );
        assert_eq!(cause(None, None, true), EndCause::OutOfMemory);
        assert_eq!(
            cause(None, Some(ExitStatus::Exited(1)), true),
            EndCause::Exit(1),
            "an exit code is not the OOM killer"
        );
        assert_eq!(
            cause(None, Some(ExitStatus::Signaled(9)), false),
            EndCause::Signal(9),
            "a SIGKILL from someone else"
        );
    }

    /// A program that fails on the GPU ends in many ways; one that ends well
    /// was another one's neighbour.
    #[test]
    fn an_error_of_its_gpu_explains_a_run_that_did_not_end_well() {
        let ended = |status| {
            end_cause(EndEvidence {
                status,
                gpu_error: Some(31),
                ..EndEvidence::default()
            })
        };
        let error = EndCause::GpuError(31);
        assert_eq!(ended(None), error);
        assert_eq!(ended(Some(ExitStatus::Exited(1))), error);
        assert_eq!(ended(Some(ExitStatus::Signaled(6))), error);
        assert_eq!(ended(Some(ExitStatus::Exited(0))), EndCause::Exit(0));
    }

    #[test]
    fn without_evidence_the_cause_is_not_visible() {
        assert_eq!(cause(None, None, false), EndCause::NotVisible);
        assert_eq!(
            end_cause(EndEvidence {
                signal: Some(Signal::Sigkill),
                while_away: true,
                ..EndEvidence::default()
            }),
            EndCause::WhileAway
        );
    }
}
