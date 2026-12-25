//! Execution of the Manager's configuration jobs on their worker thread,
//! shared by the composition root and the integration rigs.

use dgxtop_core::ports::{ConfigJob, ConfigRepository, ControlCompletion};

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

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::action::PersistenceStatus;
    use dgxtop_core::config::Config;
    use dgxtop_core::ports::{ConfigLoadError, LoadedConfig, PersistError, PersistReceipt};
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
            PersistenceStatus::healthy()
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
}
