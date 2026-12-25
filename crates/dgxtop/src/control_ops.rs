//! Execution of the Manager's control jobs (configuration, history read) on
//! their worker threads, shared by the composition root and the integration
//! rigs.

use dgxtop_core::clock::TimeProvider;
use dgxtop_core::ports::{
    ConfigJob, ConfigRepository, ControlCompletion, HistoryJob, OverviewReader,
};

/// Runs one configuration job: a compare-and-swap of the candidate on the
/// expected revision.
pub fn run_config_job(repository: &mut dyn ConfigRepository, job: ConfigJob) -> ControlCompletion {
    let ConfigJob::Persist {
        request_id,
        expected_revision,
        candidate,
    } = job;
    let result = repository.compare_and_swap(expected_revision, &candidate);
    ControlCompletion::Config { request_id, result }
}

/// Runs one Overview History read for a session (D-82); the answer keeps
/// the job's session and generation so a stale one is dropped.
pub fn run_history_job(
    history: &dyn OverviewReader,
    job: HistoryJob,
    clock: &dyn TimeProvider,
) -> ControlCompletion {
    let result = history.read(&job.request, job.deadline_boot_ns, &job.cancel, clock);
    ControlCompletion::History {
        request_id: job.request_id,
        session_id: job.session_id,
        session_generation: job.session_generation,
        result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::action::{PersistenceKind, PersistenceStatus};
    use dgxtop_core::config::Config;
    use dgxtop_core::errors::{ErrorCode, ErrorDetail};
    use dgxtop_core::history::SeriesInEveryBoot;
    use dgxtop_core::identity::SessionId;
    use dgxtop_core::metric::ids;
    use dgxtop_core::overview_history::{OverviewAnswer, OverviewRequest};
    use dgxtop_core::ports::{
        CancelFlag, ConfigLoadError, LoadedConfig, PersistError, PersistReceipt,
    };
    use dgxtop_core::testing::{FakeClock, metric_key};
    use uuid::Uuid;

    /// Config store holding one revision: a swap on it succeeds, any other
    /// is a conflict.
    struct RevisionStore {
        current: u32,
    }

    impl ConfigRepository for RevisionStore {
        fn load(&mut self) -> Result<LoadedConfig, ConfigLoadError> {
            unreachable!("not exercised")
        }

        fn compare_and_swap(
            &mut self,
            expected_revision: u32,
            _candidate: &Config,
        ) -> Result<PersistReceipt, PersistError> {
            if expected_revision != self.current {
                return Err(PersistError::Conflict {
                    current: self.current,
                });
            }
            self.current += 1;
            Ok(PersistReceipt {
                revision: self.current,
                sha256: String::new(),
                path: "/acme/config.json".to_owned(),
                file_bytes: 1,
            })
        }

        fn status(&self) -> PersistenceStatus {
            PersistenceStatus::healthy(PersistenceKind::Config)
        }
    }

    fn persist(expected_revision: u32) -> (Uuid, ConfigJob) {
        let request_id = Uuid::new_v4();
        let job = ConfigJob::Persist {
            request_id,
            expected_revision,
            candidate: Box::new(Config::defaults().unwrap()),
        };
        (request_id, job)
    }

    /// A swap on the current revision answers its receipt under the job's
    /// request; a stale revision answers the conflict, never a receipt.
    #[test]
    fn a_config_job_answers_the_swap_under_its_request() {
        let mut store = RevisionStore { current: 3 };
        let (request_id, job) = persist(3);
        let ControlCompletion::Config {
            request_id: answered,
            result,
        } = run_config_job(&mut store, job)
        else {
            panic!("a config job answers a config completion");
        };
        assert_eq!(answered, request_id);
        assert_eq!(result.map(|receipt| receipt.revision), Ok(4));
        let (_, stale) = persist(3);
        let ControlCompletion::Config { result, .. } = run_config_job(&mut store, stale) else {
            panic!("a config job answers a config completion");
        };
        assert_eq!(result, Err(PersistError::Conflict { current: 4 }));
    }

    /// History reader answering every read with no window, or an error once
    /// the job's deadline passed.
    struct DeadlineHistory;

    impl OverviewReader for DeadlineHistory {
        fn read(
            &self,
            _request: &OverviewRequest,
            deadline_boot_ns: u64,
            _cancel: &CancelFlag,
            clock: &dyn TimeProvider,
        ) -> Result<OverviewAnswer, ErrorDetail> {
            if clock.now_boot_ns() >= deadline_boot_ns {
                return Err(ErrorDetail::new(
                    ErrorCode::TimedOut,
                    "history deadline passed",
                ));
            }
            Ok(OverviewAnswer::Windows(Vec::new()))
        }
    }

    fn history_job(deadline_boot_ns: u64) -> HistoryJob {
        HistoryJob {
            request_id: Uuid::new_v4(),
            request: OverviewRequest::Windows {
                series: SeriesInEveryBoot::from(&metric_key("memory", ids::MEMORY_TOTAL, "system")),
                spans_ns: Vec::new(),
                at_utc_ns: 0,
            },
            session_id: SessionId::new("session-acme").unwrap(),
            session_generation: 2,
            deadline_boot_ns,
            cancel: CancelFlag::new(),
        }
    }

    /// A history read answers under the job's request, session and
    /// generation, its error included.
    #[test]
    fn a_history_job_answers_under_its_session_and_generation() {
        let clock = FakeClock::new(1_000);
        for (deadline, answered) in [(2_000, true), (1_000, false)] {
            let job = history_job(deadline);
            let request = job.request_id;
            let ControlCompletion::History {
                request_id,
                session_id,
                session_generation,
                result,
            } = run_history_job(&DeadlineHistory, job, clock.as_ref())
            else {
                panic!("a history job answers a history completion");
            };
            assert_eq!(request_id, request);
            assert_eq!(session_id.as_str(), "session-acme");
            assert_eq!(session_generation, 2);
            assert_eq!(result.is_ok(), answered);
        }
    }
}
