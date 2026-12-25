//! The processes dgxtop shows: what each uses of the host and of the GPUs.

use serde::{Deserialize, Serialize};

use crate::identity::{EntityId, ProcessKey};

/// How a process uses one GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuUsageKind {
    Compute,
    Graphics,
    ComputeAndGraphics,
    Unknown,
}

/// What a process uses of one GPU.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessGpuLink {
    pub gpu: EntityId,
    pub usage: GpuUsageKind,
    pub utilization_percent: Option<f64>,
    /// Of the GPU's video encoder over the driver's last sample (D-139);
    /// `None` while the driver sampled none.
    pub encoder_percent: Option<f64>,
    pub decoder_percent: Option<f64>,
    pub memory_bytes: Option<u64>,
}

/// What a process's descendants, at any depth, use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProcessDescendants {
    /// Descendants running now.
    pub processes: u64,
    /// Of one CPU, since the table before; `None` in the first table and
    /// when one left the tree unreaped.
    pub cpu_percent: Option<f64>,
    /// `None` when one's is unknown.
    pub rss_bytes: Option<u64>,
}

/// One process.
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessRow {
    pub key: ProcessKey,
    pub name: String,
    /// Its command line, cleaned and cut (D-73); empty when unknown. Never
    /// written anywhere from here.
    pub command: String,
    pub uid: Option<u32>,
    pub state: Option<char>,
    /// Of one CPU; `None` in the first table that lists it.
    pub cpu_percent: Option<f64>,
    pub rss_bytes: Option<u64>,
    pub gpus: Vec<ProcessGpuLink>,
    /// `None` where the parents are unknown.
    pub descendants: Option<ProcessDescendants>,
}

/// The processes of one reading: the ones on a GPU first, then the busiest.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ProcessTable {
    pub rows: Vec<ProcessRow>,
    /// There were more processes than the table keeps.
    pub truncated: bool,
    pub gpu_links_truncated: bool,
    /// When the processes were read, on the boot clock; 0 before that.
    pub read_ns: u64,
    /// What each GPU's process list holds in all, by the list the rows'
    /// links were joined from: also what a process without a row holds. In
    /// GPU order; a GPU whose list is empty is left out. The rows' part of
    /// it and the whole are of one moment.
    pub gpu_listed_bytes: Vec<(EntityId, u64)>,
}

impl ProcessTable {
    /// Whether a process on a GPU, or one of its GPUs, may be missing. The
    /// processes on a GPU are kept first, so one row without a GPU proves
    /// that none was left out.
    #[must_use]
    pub fn gpu_rows_incomplete(&self) -> bool {
        self.gpu_links_truncated
            || (self.truncated && self.rows.iter().all(|row| !row.gpus.is_empty()))
    }
}
