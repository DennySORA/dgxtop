//! The errors NVIDIA's driver numbers, which it calls Xid: what each means
//! and what helps, after the vendor's list
//! (<https://docs.nvidia.com/deploy/xid-errors/>).

use crate::clock::ms_to_ns;
use crate::entity::{Entity, SCOPE_GPU};
use crate::identity::EntityId;
use crate::metric::{Metric, Scalar};
use crate::snapshot::Snapshot;

/// One error in words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuError {
    /// A program's own fault, which ended it and no other, as the rest of a
    /// sentence about it: nothing is wrong with the GPU.
    OfProgram(&'static str),
    /// What happened to the GPU, as the rest of a sentence about it.
    OfGpu(&'static str, Remedy),
}

/// What helps a GPU after an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remedy {
    /// It is to be reset, which a restart of the machine does too.
    Restart,
    /// The hardware is in trouble.
    Check,
}

/// The last trouble the driver reported of a GPU.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedError {
    pub gpu: EntityId,
    /// What the GPU is called.
    pub label: String,
    /// The number of the error that began it.
    pub code: u16,
    /// When it began, on the boot clock.
    pub at_ns: u64,
}

/// What the driver reported since dgxtop opened it, of the GPUs that had an
/// error.
pub fn reported_errors(snapshot: &Snapshot, now_ns: u64) -> impl Iterator<Item = ReportedError> {
    let codes = snapshot.values.of(Metric::GpuErrorCode).iter();
    codes.filter_map(move |entry| {
        let gpu = &entry.series.entity;
        let code = entry.current(now_ns).and_then(Scalar::whole)?;
        let time = Metric::GpuErrorTime;
        let time = snapshot.values.get(time, gpu.as_str(), SCOPE_GPU)?;
        Some(ReportedError {
            gpu: gpu.clone(),
            label: snapshot.entity(gpu).map(Entity::gpu_label)?,
            code: u16::try_from(code).ok().filter(|code| *code > 0)?,
            at_ns: ms_to_ns(time.current(now_ns).and_then(Scalar::whole)?),
        })
    })
}

impl Remedy {
    #[must_use]
    pub const fn words(self) -> &'static str {
        match self {
            Self::Restart => "restart the machine",
            Self::Check => "check the card and its power",
        }
    }
}

/// Whether `code` was a program's own fault.
#[must_use]
pub const fn is_of_a_program(code: u16) -> bool {
    matches!(gpu_error(code), Some(GpuError::OfProgram(_)))
}

/// Whether `code` tells of something wrong. The driver also numbers what it
/// cleans up after a program that was killed (45), tests and its own notes.
#[must_use]
pub const fn is_fault(code: u16) -> bool {
    !matches!(code, 0 | 14 | 45 | 106 | 107 | 154 | 162 | 164 | 165 | 174)
}

/// What `code` means; `None` for one that is rare enough to look up.
#[must_use]
pub const fn gpu_error(code: u16) -> Option<GpuError> {
    use GpuError::{OfGpu, OfProgram};
    use Remedy::{Check, Restart};
    Some(match code {
        8 => OfProgram("its work on the GPU stalled"),
        11 | 25 | 32 | 69 => OfProgram("it sent the GPU broken commands"),
        13 => OfProgram("its GPU code failed, often past the end of an array"),
        31 => OfProgram("its GPU code used a wrong memory address"),
        43 => OfProgram("its GPU code failed, often a check of its own"),
        94 => OfProgram("a memory error of the GPU hit it"),
        183 => OfProgram("the GPU's firmware ran out of memory"),
        48 | 140 | 171 | 172 => OfGpu("a memory error could not be corrected", Restart),
        95 => OfGpu("a memory error may have reached every program", Restart),
        62 | 169 => OfGpu("its micro-controller stopped", Restart),
        63 => OfGpu("a failing row of its memory waits to be replaced", Restart),
        74 | 144..=150 => OfGpu("an NVLink connection failed", Restart),
        109 => OfGpu("it did not switch to another program in time", Restart),
        119 | 120 => OfGpu("its system processor (GSP) failed", Restart),
        143 => OfGpu("it did not start up", Restart),
        158 | 167 => OfGpu("it no longer answers", Restart),
        175 => OfGpu("its memory system stopped", Restart),
        64 => OfGpu("a failing row of its memory cannot be replaced", Check),
        79 => OfGpu("it is gone from the PCIe bus", Check),
        92 => OfGpu("its memory corrects many errors", Check),
        173 | 181 => OfGpu("its link to the CPU failed", Check),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_that_fails_leaves_the_gpu_well() {
        for code in [13, 31, 43] {
            assert!(is_fault(code) && is_of_a_program(code), "{code}");
        }
        for code in [79, 999] {
            assert!(is_fault(code) && !is_of_a_program(code), "{code}");
        }
    }

    /// A program that is killed while the GPU works for it is no error.
    #[test]
    fn what_the_driver_only_notes_is_no_fault() {
        assert!(!is_fault(45));
        assert!(!is_fault(0));
        for code in 0..=255 {
            assert!(gpu_error(code).is_none() || is_fault(code), "{code}");
        }
        assert_eq!(gpu_error(999), None, "one the driver has no number for");
        assert!(is_fault(999));
    }
}
