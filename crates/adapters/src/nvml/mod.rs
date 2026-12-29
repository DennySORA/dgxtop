//! The NVIDIA GPUs, asked through the library of their driver.
//!
//! Some answers take the driver a microsecond and others milliseconds, so
//! each group asks only for its own values, one call for as many as it has.
//! What never changes and what a GPU cannot do is asked once in a while and
//! told from memory in between.

mod activity;
mod busy;
mod driver;
mod errors;
mod gpm;
mod processes;
mod questions;
mod software;
pub use driver::power::GpuReader;

use std::fmt;
use std::sync::Arc;

use dgxtop_core::clock::{NANOS_PER_SECOND, TimeProvider};
use dgxtop_core::entity::{self, Entity, EntityKind, SCOPE_GPU, attributes};
use dgxtop_core::identity::{EntityId, Pid, Scope, Series};
use dgxtop_core::metric::{Metric, Scalar};
use dgxtop_core::reading::{
    Adapter, Catalog, GpuProcess, GpuProcessList, Missing, ReadGroup, Readings, Source,
};
use dgxtop_core::text::sanitize_display;

use self::activity::Activity;
use self::busy::Busy;
use self::driver::{Call, Description, Driver, Gpu, NO_GPU, Raw};
use self::questions::{QUESTIONS, Question};
use crate::files::Root;
use crate::told::next_place;

/// How long "I cannot do that" holds: a driver that starts up says it too.
const REFUSAL_HOLDS_NS: u64 = 60 * NANOS_PER_SECOND;
/// How long something fixed holds.
const FACT_HOLDS_NS: u64 = 600 * NANOS_PER_SECOND;
const MAX_FANS: u32 = 16;
const MAX_ATTRIBUTE_BYTES: usize = 256;

type Open = Box<dyn Fn() -> Result<Box<dyn Driver>, String> + Send>;

/// Reads the GPUs. The driver is opened when they are first looked for, and
/// again after it went away.
pub struct Nvml {
    root: Root,
    clock: Arc<dyn TimeProvider>,
    open: Open,
    driver: Option<Box<dyn Driver>>,
    /// `None` while something is to be looked at again.
    seen: Option<Look>,
    told: Option<Catalog>,
    gpus: Vec<KnownGpu>,
}

/// What the catalog follows from: the GPUs stay as they are described while
/// it is the same.
#[derive(Debug, PartialEq, Eq)]
struct Look {
    gpus: Vec<Gpu>,
    software: Vec<(&'static str, String)>,
}

/// A GPU and what it answered last.
#[derive(Debug)]
struct KnownGpu {
    gpu: Gpu,
    entity: EntityId,
    asked: Vec<Asked>,
    busy: Busy,
    /// Where its chip lets its own counters be read.
    activity: Option<Activity>,
    /// The place of the first of [`errors::VALUES`].
    errors: u32,
    /// The place of what its processes hold together.
    process_memory: u32,
    /// Of the newest sample of its processes, on the driver's clock.
    sampled_us: u64,
}

#[derive(Debug)]
struct Asked {
    question: Question,
    /// The place of its first value; the others follow.
    place: u32,
    answers: Vec<Raw>,
    holds_until_ns: u64,
}

impl fmt::Debug for Nvml {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut debug = formatter.debug_struct("Nvml");
        debug.field("gpus", &self.gpus).finish_non_exhaustive()
    }
}

impl Asked {
    fn take(&mut self, answers: Vec<Raw>, now_ns: u64) {
        let is_refusal =
            |raw: &Raw| matches!(raw, Err(Missing::Unsupported | Missing::PermissionDenied));
        let holds_ns = if answers.iter().all(is_refusal) {
            REFUSAL_HOLDS_NS
        } else if self.question.is_fixed && answers.iter().all(|it| it.is_ok() || is_refusal(it)) {
            FACT_HOLDS_NS
        } else {
            0
        };
        self.holds_until_ns = now_ns.saturating_add(holds_ns);
        self.answers = answers;
    }

    /// `gone` says why the GPU answers nothing at all.
    fn tell(&self, gone: Option<Missing>, readings: &mut Readings) {
        let values = (self.place..).zip(self.question.values);
        for ((place, value), raw) in values.zip(&self.answers) {
            let raw = gone.map_or(*raw, Err);
            readings.level(place, raw.and_then(|raw| value.level(raw)));
        }
    }
}

impl KnownGpu {
    /// Adds what can be read of `gpu` to `found`.
    fn added(gpu: Gpu, description: &Description, found: &mut Catalog) -> Self {
        let entity = entity::gpu(&gpu.uuid);
        let source = |channel: &str, metric, scope: Scope, group| {
            let series = Series::new(metric, entity.clone(), scope);
            Source::new(format!("nvml:{}:{channel}", gpu.uuid), series, group).usable()
        };
        // The driver waits 20 ms to measure the traffic of each way: it is
        // only asked to where the chip does not count it.
        let has_activity = description.has_activity;
        let questions = QUESTIONS.iter().copied();
        let questions = questions.filter(|it| it.group != ReadGroup::Pcie || !has_activity);
        let fans = (0..description.fans.min(MAX_FANS)).flat_map(questions::of_fan);
        let mut asked = Vec::new();
        for question in questions.chain(fans) {
            let place = next_place(found);
            for value in question.values {
                let (channel, scope) = match question.call {
                    Call::Fan(fan) => (format!("fan.{fan}"), entity::scope_gpu_fan(fan)),
                    Call::FanTurns(fan) => (format!("fan.{fan}.rpm"), entity::scope_gpu_fan(fan)),
                    _ => (value.channel.to_owned(), value.scope.into()),
                };
                found.add(source(&channel, value.metric, scope, question.group));
            }
            asked.push(Asked {
                question,
                place,
                answers: vec![Err(Missing::Failed); question.values.len()],
                holds_until_ns: 0,
            });
        }
        let activity = has_activity.then(|| {
            let place = next_place(found);
            for (channel, metric) in activity::VALUES {
                found.add(source(
                    channel,
                    metric,
                    SCOPE_GPU.into(),
                    ReadGroup::GpuActivity,
                ));
            }
            Activity::at(place)
        });
        let errors = next_place(found);
        for (channel, metric) in errors::VALUES {
            found.add(source(channel, metric, SCOPE_GPU.into(), ReadGroup::Gpu));
        }
        let process_memory = source(
            "process.memory_allocated",
            Metric::GpuMemoryProcessAllocated,
            SCOPE_GPU.into(),
            ReadGroup::GpuProcess,
        );
        Self {
            errors,
            process_memory: found.add(process_memory.derived()),
            gpu,
            entity,
            asked,
            busy: Busy::default(),
            activity,
            sampled_us: 0,
        }
    }

    fn read(&mut self, driver: &dyn Driver, readings: &mut Readings) {
        let now_ns = readings.at_ns;
        let of_group = |it: &&mut Asked| it.question.group == readings.group;
        let mut asked: Vec<&mut Asked> = self.asked.iter_mut().filter(of_group).collect();
        let is_due = |it: &Asked| it.holds_until_ns <= now_ns;
        let due = asked.iter().filter(|it| is_due(it));
        let calls: Vec<Call> = due.map(|it| it.question.call).collect();
        let answers = driver.ask(&self.gpu, &calls);
        let gone = answers.as_ref().err().copied();
        let due = asked.iter_mut().filter(|it| is_due(it));
        for (asked, answers) in due.zip(answers.unwrap_or_default()) {
            asked.take(answers, now_ns);
        }
        for asked in asked {
            asked.tell(gone, readings);
        }
        if readings.group == ReadGroup::Gpu {
            // Why it is gone may be the last the driver told of it.
            let trouble = driver.trouble(&self.gpu).ok_or(Missing::Unsupported);
            for (place, value) in (self.errors..).zip(errors::values(trouble)) {
                readings.level(place, value);
            }
            if gone.is_none() {
                self.read_busy(driver, readings);
            }
        }
    }

    fn read_busy(&mut self, driver: &dyn Driver, readings: &mut Readings) {
        let mut asked = self.asked.iter();
        if let Some(utilization) = asked.find(|it| it.question.call == Call::Utilization) {
            let places = [utilization.place, utilization.place + 1];
            self.busy.tell(driver, &self.gpu, places, readings);
        }
    }

    /// Whether neither its cores nor what codes video worked since the
    /// reading before. The driver has no sample of a process then, and takes
    /// a millisecond or more to say so.
    fn is_idle(&self) -> bool {
        let is_video = |it: &Asked| matches!(it.question.call, Call::Encoder | Call::Decoder);
        let rests = |raw: &Raw| raw.unwrap_or(0) == 0;
        let mut asked = self.asked.iter();
        self.busy.is_idle() && asked.all(|it| !is_video(it) || it.answers.iter().all(rests))
    }

    fn read_activity(&mut self, driver: &dyn Driver, readings: &mut Readings) {
        if let Some(activity) = &mut self.activity {
            activity.tell(driver.activity(&self.gpu), readings);
        }
    }

    fn read_processes(&mut self, driver: &dyn Driver, readings: &mut Readings) {
        let (held, processes) = match self.processes(driver) {
            Ok((held, processes)) => (held, Ok(processes)),
            Err(why) => (Err(why), Err(why)),
        };
        readings.level(self.process_memory, held.map(Scalar::Whole));
        readings.gpu_lists.push(GpuProcessList {
            gpu: self.entity.clone(),
            processes,
        });
    }

    /// What the processes hold together, and the processes.
    fn processes(
        &mut self,
        driver: &dyn Driver,
    ) -> Result<(Result<u64, Missing>, Vec<GpuProcess>), Missing> {
        let compute = driver.compute_processes(&self.gpu)?;
        let graphics = match driver.graphics_processes(&self.gpu) {
            // It only computes.
            Err(Missing::Unsupported) => Vec::new(),
            listed => listed?,
        };
        let mut processes = processes::merged(&compute, &graphics);
        let held = processes::memory_held(compute.len() + graphics.len(), &processes);
        if self.is_idle() {
            self.sampled_us = self.sampled_us.max(self.busy.at_us());
        } else if !processes.is_empty() {
            // The list is right without them.
            let samples = driver.samples(&self.gpu, self.sampled_us);
            let samples = samples.unwrap_or_default();
            let newest_us = samples.iter().map(|sample| sample.at_us).max();
            self.sampled_us = self.sampled_us.max(newest_us.unwrap_or(0));
            processes::take_samples(&mut processes, &samples);
        }
        Ok((held, processes))
    }
}

impl Nvml {
    #[must_use]
    pub fn new(root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        let of_the_events = Arc::clone(&clock);
        let open = move || driver::open(&of_the_events);
        Self::opened_by(Box::new(open), root, clock)
    }

    fn opened_by(open: Open, root: Root, clock: Arc<dyn TimeProvider>) -> Self {
        Self {
            root,
            clock,
            open,
            driver: None,
            seen: None,
            told: None,
            gpus: Vec::new(),
        }
    }

    /// The GPUs the driver has now, or why there is no driver.
    fn listed(&mut self) -> Result<Vec<Gpu>, String> {
        if let Some(driver) = &self.driver {
            let before = self.gpus.iter().map(|known| known.gpu.clone());
            // One that gives no list this time still has the same.
            let gpus = driver.gpus().unwrap_or_else(|_why| before.collect());
            if !driver.is_lost() {
                return Ok(gpus);
            }
            // It was replaced, and its library with it.
            self.driver = None;
            self.seen = None;
        }
        let driver = (self.open)()?;
        let gpus = driver.gpus().unwrap_or_default();
        self.driver = Some(driver);
        Ok(gpus)
    }

    /// The GPUs of `look` with all that can be read of them.
    fn describe(&mut self, look: Look) -> Catalog {
        let mut found = Catalog::default();
        self.gpus.clear();
        let Some(driver) = &self.driver else {
            return found;
        };
        let mut is_whole = true;
        for gpu in &look.gpus {
            let Ok(description) = driver.describe(gpu, &look.gpus) else {
                is_whole = false;
                continue;
            };
            let memory = driver.ask(gpu, &[Call::Memory]);
            let memory_model = match memory.map(|answers| answers.concat()).as_deref() {
                Ok([Ok(_), ..]) => Some("framebuffer"),
                // The memory of a GB10 is the system's.
                Ok([Err(Missing::Unsupported), ..]) => Some("unified"),
                _ => None,
            };
            is_whole &= memory_model.is_some();
            let known = KnownGpu::added(gpu.clone(), &description, &mut found);
            self.gpus.push(known);
            let part = part(gpu, description, memory_model, &look.software);
            found.entities.push(part);
        }
        self.seen = is_whole.then_some(look);
        found
    }
}

/// The GPU with all that is known of it.
fn part(
    gpu: &Gpu,
    description: Description,
    memory_model: Option<&str>,
    software: &[(&'static str, String)],
) -> Entity {
    let clean = |text: &str| {
        let text = sanitize_display(text.trim(), MAX_ATTRIBUTE_BYTES);
        Some(text).filter(|text| !text.is_empty())
    };
    let name = clean(&description.name).unwrap_or_else(|| gpu.uuid.clone());
    let mut told = description.attributes;
    told.extend(software.iter().cloned());
    told.push((attributes::UUID, gpu.uuid.clone()));
    told.push((attributes::NVML_INDEX, gpu.index.to_string()));
    told.extend(memory_model.map(|it| (attributes::MEMORY_MODEL, it.to_owned())));
    let mut part = Entity::new(entity::gpu(&gpu.uuid), EntityKind::Gpu, name);
    for (key, value) in told {
        if let Some(value) = clean(&value) {
            part = part.with(key, value);
        }
    }
    part
}

impl Adapter for Nvml {
    fn discover(&mut self) -> Option<Catalog> {
        let gpus = self.listed().and_then(|gpus| {
            let has_some = !gpus.is_empty();
            has_some.then_some(gpus).ok_or_else(|| NO_GPU.to_owned())
        });
        let found = match gpus {
            Ok(gpus) => {
                let software = software::attributes(&self.root);
                let look = Look { gpus, software };
                if self.seen.as_ref() == Some(&look) {
                    return None;
                }
                self.describe(look)
            }
            Err(why) => {
                self.gpus.clear();
                self.seen = None;
                Catalog::nothing("nvml", why)
            }
        };
        if self.told.as_ref() == Some(&found) {
            return None;
        }
        self.told = Some(found.clone());
        Some(found)
    }

    fn read(&mut self, group: ReadGroup, _processes: &[Pid]) -> Readings {
        let mut readings = Readings::new(group, self.clock.now_boot_ns());
        let Some(driver) = self.driver.as_deref() else {
            return readings;
        };
        for gpu in &mut self.gpus {
            match group {
                ReadGroup::GpuProcess => gpu.read_processes(driver, &mut readings),
                ReadGroup::GpuActivity => gpu.read_activity(driver, &mut readings),
                _ => gpu.read(driver, &mut readings),
            }
        }
        readings
    }
}

#[cfg(test)]
mod tests;
