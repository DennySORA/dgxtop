//! What a run reads, and where each adapter works.
//!
//! Most of them read /proc and /sys and work in the thread of their reader.
//! A driver can hang or take down whoever calls it and a dead network mount
//! never returns, so NVML and the file systems have a process of their own:
//! this program, started with `--adapter-host NAME`.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use crossbeam_channel::Sender;
use dgxtop_adapters::power::GpuReader;
use dgxtop_adapters::replay::{Recording, Replay};
use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::Logger;
use dgxtop_core::reading::AdapterId;
use dgxtop_core::schedule::{Delivery, Schedule};
use dgxtop_core::snapshot::Host;
use dgxtop_core::users::UserNames;
use dgxtop_runtime::clock::BootClock;
use dgxtop_runtime::host::{this_host, user_names};
use dgxtop_runtime::readers::{POWER_HOST, Place, Readers, serve, serve_power};

use crate::cli::Cli;
use crate::failure::Failure;

/// A host and what reads it.
#[derive(Debug)]
pub struct Sources {
    pub host: Host,
    /// By whom its processes are named.
    pub users: UserNames,
    places: Vec<(AdapterId, Place)>,
}

impl Sources {
    /// This host, or the recording the command line names.
    pub fn of(cli: &Cli, clock: &Arc<dyn TimeProvider>) -> Result<Self, Failure> {
        let recorded = |file| Self::recorded(file, clock);
        cli.replay
            .as_deref()
            .map_or_else(|| Self::here(clock), recorded)
    }

    pub fn here(clock: &Arc<dyn TimeProvider>) -> Result<Self, Failure> {
        let place = |adapter| {
            let place = if has_own_process(adapter) {
                Place::Child
            } else {
                Place::Here(dgxtop_adapters::live(adapter, Arc::clone(clock))?)
            };
            Some((adapter, place))
        };
        Ok(Self {
            host: this_host()?,
            users: user_names(),
            places: AdapterId::LIVE.into_iter().filter_map(place).collect(),
        })
    }

    fn recorded(file: &Path, clock: &Arc<dyn TimeProvider>) -> Result<Self, Failure> {
        let recording = Recording::read(file)
            .map_err(|error| Failure::invalid(format!("--replay {}: {error}", file.display())))?;
        Ok(Self {
            host: recording.host(),
            // The users of this host are not the recorded one's.
            users: UserNames::default(),
            places: vec![(
                AdapterId::Replay,
                Place::Here(Box::new(Replay::new(recording, Arc::clone(clock)))),
            )],
        })
    }

    pub fn adapters(&self) -> Vec<AdapterId> {
        self.places.iter().map(|(adapter, _)| *adapter).collect()
    }

    /// Reads it from now on as `schedule` says.
    pub fn read(
        self,
        schedule: &Arc<Schedule>,
        deliveries: Sender<Delivery>,
        clock: &Arc<dyn TimeProvider>,
        logger: &Arc<dyn Logger>,
    ) -> std::io::Result<Readers> {
        Readers::start(
            self.places,
            Arc::clone(schedule),
            deliveries,
            Arc::clone(clock),
            Arc::clone(logger),
        )
    }
}

const fn has_own_process(adapter: AdapterId) -> bool {
    matches!(adapter, AdapterId::Nvml | AdapterId::Filesystem)
}

/// `--adapter-host NAME`: the process of one adapter, which its reader
/// started.
pub fn serve_one(name: &str) -> Result<ExitCode, Failure> {
    if name == POWER_HOST {
        let mut reader = None;
        return Ok(serve_power(|| {
            reader
                .get_or_insert_with(|| GpuReader::new(Arc::new(BootClock)))
                .read()
        }));
    }
    let adapter = AdapterId::LIVE.into_iter().find(|id| id.name() == name);
    let adapter = adapter.filter(|adapter| has_own_process(*adapter));
    let adapter = adapter.ok_or_else(|| {
        Failure::invalid("--adapter-host is how dgxtop starts its own child processes")
    })?;
    Ok(serve(adapter, |adapter| {
        dgxtop_adapters::live(adapter, Arc::new(BootClock))
    }))
}
