//! The thread that writes down what the machine does and what goes wrong
//! with it (D-177). A drive or a journal that hangs holds nobody else up.

use std::sync::Arc;

use crossbeam_channel::{Receiver, Sender};
use dgxtop_adapters::system_log::HostLog;
use dgxtop_core::event::figures::Moment;
use dgxtop_core::event::system::EventStore;
use dgxtop_core::ports::{ControlCompletion, LogLevel, Logger};
use dgxtop_history::events::Recorder;
use dgxtop_store::events::EventFile;

const SOURCE: &str = "events";

/// Keeps what `moments` tell until nobody sends any more, in `file` or in
/// memory alone.
pub(super) fn record(
    boot: &str,
    file: Option<EventFile>,
    moments: &Receiver<Moment>,
    completions: &Sender<ControlCompletion>,
    logger: &Arc<dyn Logger>,
    mut power: super::power::Bridge,
) {
    let store = file.map(|file| Box::new(file) as Box<dyn EventStore>);
    let in_memory = || Recorder::open(boot, Box::new(HostLog), None);
    let opened = Recorder::open(boot, Box::new(HostLog), store).or_else(|error| {
        let why = format!("the events are kept until dgxtop ends: {error}");
        logger.log(LogLevel::Error, SOURCE, &why);
        in_memory()
    });
    let Ok(mut recorder) = opened else { return };
    let archive = power.recover(&mut recorder).unwrap_or_else(|error| {
        logger.log(
            LogLevel::Warn,
            SOURCE,
            &format!("reading fast records: {error}"),
        );
        None
    });
    let mut last_trouble = None;
    let tell = |recorder: &mut Recorder| {
        if let Some(events) = recorder.news() {
            let events = ControlCompletion::Events(events);
            completions.send(events).unwrap_or_default();
        }
    };
    tell(&mut recorder);
    for mut moment in moments {
        power.observe(&mut recorder, &mut moment);
        // The same trouble every few seconds is one line in the log.
        let trouble = recorder.take(moment).err().map(|error| error.to_string());
        if trouble.is_none()
            && let Some(ring) = &archive
        {
            for boot in recorder.committed_power() {
                if let Err(error) = ring.retire(&boot) {
                    logger.log(
                        LogLevel::Warn,
                        SOURCE,
                        &format!("keeping backup for {boot}: {error}"),
                    );
                }
            }
        }
        if let Some(why) = trouble.as_ref().filter(|_| trouble != last_trouble) {
            logger.log(LogLevel::Warn, SOURCE, why);
        }
        last_trouble = trouble;
        tell(&mut recorder);
    }
    if let Err(error) = recorder.close() {
        logger.log(LogLevel::Warn, SOURCE, &error.to_string());
    }
}
