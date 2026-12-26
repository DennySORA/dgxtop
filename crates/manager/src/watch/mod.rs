//! What needs the owner before they look for it: a GPU that is slowed down
//! or in trouble, a job that stopped working, and what runs full.

mod brakes;
mod filling;
mod rests;

use std::collections::BTreeMap;

use dgxtop_core::clock::NANOS_PER_SECOND;
use dgxtop_core::gpu_error::{ReportedError, is_of_a_program, reported_errors};
use dgxtop_core::identity::EntityId;
use dgxtop_core::snapshot::Snapshot;

pub(crate) use self::brakes::{Brake, BrakeCause};
pub(crate) use self::filling::{Filling, Room};
pub(crate) use self::rests::Rest;

use self::brakes::Brakes;
use self::filling::Rooms;
use self::rests::Jobs;

/// An error is told for a day.
const ERROR_HOLDS_NS: u64 = 86_400 * NANOS_PER_SECOND;

/// Looks at every state of the host.
#[derive(Debug, Default)]
pub(crate) struct Watches {
    brakes: Brakes,
    /// The last trouble of each GPU that had one, also of a GPU that is
    /// gone. A program's own fault is none: how the program ended tells it.
    errors: BTreeMap<EntityId, ReportedError>,
    jobs: Jobs,
    rooms: Rooms,
}

/// What there is to tell of now.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Watched {
    pub(crate) brakes: Vec<Brake>,
    pub(crate) errors: Vec<ReportedError>,
    pub(crate) rests: Vec<Rest>,
    pub(crate) filling: Vec<Filling>,
}

impl Watches {
    pub(crate) fn observe(&mut self, snapshot: &Snapshot, now_ns: u64) {
        self.brakes.observe(snapshot, now_ns);
        let reported = reported_errors(snapshot, now_ns);
        let reported = reported.filter(|error| !is_of_a_program(error.code));
        let by_gpu = reported.map(|error| (error.gpu.clone(), error));
        self.errors.extend(by_gpu);
        self.errors
            .retain(|_, error| now_ns.saturating_sub(error.at_ns) < ERROR_HOLDS_NS);
        self.jobs.observe(&snapshot.processes);
        self.rooms.observe(snapshot, now_ns);
    }

    pub(crate) fn told(&self) -> Watched {
        Watched {
            brakes: self.brakes.told(),
            errors: self.errors.values().cloned().collect(),
            rests: self.jobs.resting(),
            filling: self.rooms.filling(),
        }
    }
}
