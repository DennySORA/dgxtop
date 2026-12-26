//! The errors the driver reports of the GPUs, by the numbers it gives them
//! (Xid).
//!
//! It tells the last one only: what follows from an error within the same
//! moment hides it. So a thread waits for them, which costs nothing while
//! all is well.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, Builder, JoinHandle};
use std::time::Duration;

use dgxtop_core::clock::{TimeProvider, ms_to_ns, ns_to_ms};
use dgxtop_core::gpu_error::is_fault;
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{Answer, Missing};
use nvml_wrapper::bitmasks::event::EventTypes;
use nvml_wrapper::enums::event::XidError;
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::event::EventSet;
use nvml_wrapper::{Device, Nvml};

use super::driver::{Gpu, device};

/// The thread ends no later than this after it should.
const WAIT: Duration = Duration::from_secs(1);
const WAIT_MS: u32 = 1_000;
/// Errors this soon after another follow from it.
const AFTERMATH_NS: u64 = ms_to_ns(10_000);
/// The number of an error the driver has none for.
const UNNUMBERED: u16 = 999;
/// What is told of each GPU: the channel of its source and its metric.
pub(super) const VALUES: [(&str, Metric); 3] = [
    ("errors", Metric::GpuErrors),
    ("errors.code", Metric::GpuErrorCode),
    ("errors.time", Metric::GpuErrorTime),
];

/// What went wrong with one GPU since the driver was opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Trouble {
    pub(super) errors: u64,
    /// The number of the one that began the last trouble, and when that was
    /// on the boot clock; 0 before any.
    pub(super) began_with: u16,
    pub(super) began_ns: u64,
    pub(super) last_ns: u64,
}

impl Trouble {
    const fn take(&mut self, code: u16, at_ns: u64) {
        if !is_fault(code) {
            return;
        }
        let follows = self.errors > 0 && at_ns.saturating_sub(self.last_ns) < AFTERMATH_NS;
        if !follows {
            self.began_with = code;
            self.began_ns = at_ns;
        }
        self.errors += 1;
        self.last_ns = at_ns;
    }
}

/// In the order of [`VALUES`].
pub(super) fn values(trouble: Result<Trouble, Missing>) -> [Answer; VALUES.len()] {
    let of = |value: fn(Trouble) -> u64| trouble.map(|it| Scalar::Whole(value(it)));
    [
        of(|it| it.errors),
        of(|it| it.began_with.into()),
        of(|it| ns_to_ms(it.began_ns)),
    ]
}

/// Shared with the thread.
struct Watch {
    clock: Arc<dyn TimeProvider>,
    /// By the GPU's UUID.
    troubles: Mutex<HashMap<String, Trouble>>,
    is_over: AtomicBool,
}

/// The thread that waits for the errors.
pub(super) struct Errors {
    watch: Arc<Watch>,
    thread: Option<JoinHandle<()>>,
}

impl Errors {
    /// Watches the ones of `gpus` whose driver tells their errors.
    pub(super) fn start(
        nvml: Arc<Nvml>,
        gpus: Vec<Gpu>,
        clock: Arc<dyn TimeProvider>,
    ) -> Option<Self> {
        let watch = Arc::new(Watch {
            clock,
            troubles: Mutex::default(),
            is_over: AtomicBool::new(false),
        });
        let (is_ready, ready) = channel();
        let shared = Arc::clone(&watch);
        let thread = Builder::new()
            .name("nvml-errors".to_owned())
            .spawn(move || wait_for_errors(&nvml, &gpus, &shared, &is_ready))
            .ok()?;
        // None comes from a driver that has no such events: nothing is
        // watched then.
        ready.recv().unwrap_or_default();
        Some(Self {
            watch,
            thread: Some(thread),
        })
    }

    /// `None` where the driver does not tell the errors of `gpu`.
    pub(super) fn of(&self, gpu: &Gpu) -> Option<Trouble> {
        self.watch.troubles().get(&gpu.uuid).copied()
    }
}

impl Drop for Errors {
    /// The library can only be loaded anew once the thread gave it back.
    fn drop(&mut self) {
        self.watch.is_over.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap_or_default();
        }
    }
}

impl Watch {
    fn troubles(&self) -> MutexGuard<'_, HashMap<String, Trouble>> {
        self.troubles.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn wait_for_errors(nvml: &Nvml, gpus: &[Gpu], watch: &Watch, is_ready: &Sender<()>) {
    let Ok((events, troubles)) = events_of(nvml, gpus) else {
        return;
    };
    *watch.troubles() = troubles;
    is_ready.send(()).unwrap_or_default();
    while !watch.is_over.load(Ordering::Relaxed) {
        match events.wait(WAIT_MS) {
            Ok(event) => {
                let at_ns = watch.clock.now_boot_ns();
                let code = match event.event_data {
                    Some(XidError::Value(code)) => u16::try_from(code).unwrap_or(UNNUMBERED),
                    Some(XidError::Unknown) | None => UNNUMBERED,
                };
                let Some(gpu) = gpu_of(nvml, gpus, &event.device) else {
                    continue;
                };
                if let Some(trouble) = watch.troubles().get_mut(&gpu.uuid) {
                    trouble.take(code, at_ns);
                }
            }
            Err(NvmlError::Timeout) => {}
            // It would say so again at once.
            Err(_gone) => thread::sleep(WAIT),
        }
    }
}

/// The one of `gpus` that `device` is. A GPU that fell off the bus no longer
/// says which it is: it is the one that does not answer.
fn gpu_of<'a>(nvml: &Nvml, gpus: &'a [Gpu], of_event: &Device<'_>) -> Option<&'a Gpu> {
    let uuid = of_event.uuid().ok();
    let is_it = |gpu: &&Gpu| {
        let answers_no_more = || device(nvml, gpu).is_err();
        let uuid = uuid.as_deref();
        uuid.map_or_else(answers_no_more, |uuid| gpu.uuid == uuid)
    };
    gpus.iter().find(is_it)
}

/// Has the driver report the errors of those of `gpus` that can tell them.
fn events_of<'nvml>(
    nvml: &'nvml Nvml,
    gpus: &[Gpu],
) -> Result<(EventSet<'nvml>, HashMap<String, Trouble>), NvmlError> {
    let mut troubles = HashMap::new();
    let mut events = nvml.create_event_set()?;
    for gpu in gpus {
        let device = device(nvml, gpu)?;
        let tells = device.supported_event_types();
        if !tells.is_ok_and(|tells| tells.contains(EventTypes::CRITICAL_XID_ERROR)) {
            continue;
        }
        events = device
            .register_events(EventTypes::CRITICAL_XID_ERROR, events)
            .map_err(|refused| refused.error)?;
        troubles.insert(gpu.uuid.clone(), Trouble::default());
    }
    Ok((events, troubles))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_began_a_trouble_is_told_and_not_what_followed() {
        let mut trouble = Trouble::default();
        for (code, at_s, expected) in [
            // A program that was killed.
            (45, 1, [0, 0, 0]),
            (31, 2, [1, 31, 2]),
            (43, 3, [2, 31, 2]),
            (45, 4, [2, 31, 2]),
            (13, 12, [3, 31, 2]),
            (43, 30, [4, 43, 30]),
        ] {
            trouble.take(code, ms_to_ns(at_s * 1_000));
            let [errors, began_with, began_s] = expected;
            let told = [errors, began_with, began_s * 1_000];
            assert_eq!(values(Ok(trouble)), told.map(|it| Ok(Scalar::Whole(it))));
        }
    }
}
