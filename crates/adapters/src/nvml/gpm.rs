//! The chip's own counters, which the driver calls GPM: it compares two
//! samples of them.
//!
//! A sample borrows the library for as long as it is kept, and no value can
//! hold both. A stack can: a thread keeps the samples and answers when it is
//! asked.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{Builder, JoinHandle};

use nvml_wrapper::enums::gpm::GpmMetricId as Id;
use nvml_wrapper::error::NvmlError;
use nvml_wrapper::gpm::{GpmSample, gpm_metrics_get};
use nvml_wrapper::{Device, Nvml};

use super::activity::VALUES;
use super::driver::{Gpu, device};

/// Where each of [`VALUES`] comes from. An engine the chip does not have
/// tells 0 like an idle one, so of several the busiest counts.
const ORIGINS: [&[Id]; VALUES.len()] = [
    &[Id::GraphicsUtil],
    &[Id::SmUtil],
    &[Id::SmOccupancy],
    &[Id::AnyTensorUtil],
    &[Id::Fp64Util],
    &[Id::Fp32Util],
    &[Id::Fp16Util],
    &[Id::IntegerUtil],
    &[Id::DramBwUtil],
    &[Id::PcieTxPerSec],
    &[Id::PcieRxPerSec],
    &[
        Id::Nvjpg0Util,
        Id::Nvjpg1Util,
        Id::Nvjpg2Util,
        Id::Nvjpg3Util,
        Id::Nvjpg4Util,
        Id::Nvjpg5Util,
        Id::Nvjpg6Util,
        Id::Nvjpg7Util,
    ],
    &[Id::Nvofa0Util, Id::Nvofa1Util],
];

type Told = Result<f64, NvmlError>;
/// Nothing with the first sample of a GPU.
type Compared = Result<Option<[Told; VALUES.len()]>, NvmlError>;

/// The thread that keeps the last sample of each GPU.
#[derive(Debug)]
pub(super) struct Gpm {
    questions: Option<Sender<Gpu>>,
    answers: Receiver<Compared>,
    thread: Option<JoinHandle<()>>,
}

impl Gpm {
    pub(super) fn start(nvml: Arc<Nvml>) -> Option<Self> {
        let (questions, asked) = channel();
        let (answer, answers) = channel();
        let thread = Builder::new()
            .name("nvml-gpm".to_owned())
            .spawn(move || keep(&nvml, &asked, &answer))
            .ok()?;
        Some(Self {
            questions: Some(questions),
            answers,
            thread: Some(thread),
        })
    }

    /// The means since this was asked of `gpu` before; `None` when the thread
    /// is gone.
    pub(super) fn means(&self, gpu: &Gpu) -> Option<Compared> {
        self.questions.as_ref()?.send(gpu.clone()).ok()?;
        self.answers.recv().ok()
    }
}

impl Drop for Gpm {
    /// The library can only be loaded anew once the thread gave it back.
    fn drop(&mut self) {
        self.questions = None;
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap_or_default();
        }
    }
}

/// Whether this user can read the counters of `device`: some drivers keep
/// them for the administrator.
pub(super) fn is_open(device: &Device<'_>) -> bool {
    device.gpm_support().unwrap_or(false) && device.gpm_sample().is_ok()
}

fn keep(nvml: &Nvml, asked: &Receiver<Gpu>, answer: &Sender<Compared>) {
    let mut samples = HashMap::new();
    for gpu in asked {
        // A GPU that fails begins anew: what comes back counts from its own
        // start.
        let before = samples.remove(&gpu.uuid);
        let compared = device(nvml, &gpu).and_then(|device| {
            let now = device.gpm_sample()?;
            let means = before.map(|before| compare(nvml, &before, &now));
            let means = means.transpose()?;
            samples.insert(gpu.uuid, now);
            Ok(means)
        });
        if answer.send(compared).is_err() {
            return;
        }
    }
}

fn compare<'nvml>(
    nvml: &'nvml Nvml,
    before: &GpmSample<'nvml>,
    now: &GpmSample<'nvml>,
) -> Result<[Told; VALUES.len()], NvmlError> {
    let told = gpm_metrics_get(nvml, before, now, &ORIGINS.concat())?;
    let mut told = told.into_iter().map(|it| it.map(|metric| metric.value));
    Ok(ORIGINS.map(|origins| busiest(told.by_ref().take(origins.len()))))
}

fn busiest(engines: impl Iterator<Item = Told>) -> Told {
    let busier = |one, other| match (one, other) {
        (Ok(one), Ok(other)) => Ok(f64::max(one, other)),
        (Err(_), told @ Ok(_)) | (told, _) => told,
    };
    engines
        .reduce(busier)
        .unwrap_or(Err(NvmlError::NotSupported))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_busiest_engine_counts() {
        let of = |engines: Vec<Told>| busiest(engines.into_iter()).ok();
        let none = || Err(NvmlError::NotSupported);
        assert_eq!(of(vec![Ok(0.0), Ok(99.4), Ok(0.0)]), Some(99.4));
        assert_eq!(of(vec![none(), Ok(0.0)]), Some(0.0));
        assert_eq!(of(vec![Ok(3.0), none()]), Some(3.0));
        assert_eq!(of(vec![none(), none()]), None);
        assert_eq!(of(Vec::new()), None);
    }
}
