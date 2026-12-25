use std::collections::HashMap;
use std::sync::Mutex;

use dgxtop_core::process_table::GpuUsageKind;
use dgxtop_core::reading::{Answer, Quality, Sample, SampleKind};
use dgxtop_core::testing::FakeClock;

use super::processes::{Listed, Sampled};
use super::*;
use crate::files::tests::Tree;

const RTX: &str = "GPU-rtx";
const OTHER: &str = "GPU-other";

/// A driver that answers what a test wants. What it was not told, it cannot
/// do.
#[derive(Debug, Clone)]
struct Fake(Arc<Mutex<Told>>);

#[derive(Debug)]
struct Told {
    uuids: Vec<&'static str>,
    description: Description,
    answers: HashMap<Call, Vec<Raw>>,
    compute: Result<Vec<Listed>, Missing>,
    graphics: Result<Vec<Listed>, Missing>,
    samples: Vec<Sampled>,
    fallen_off: Option<&'static str>,
    /// It gives no list of its GPUs.
    is_silent: bool,
    is_lost: bool,
    /// Why it does not open.
    absent: Option<&'static str>,
    /// What it was asked.
    calls: Vec<Call>,
    sampled_since: Vec<u64>,
}

impl Fake {
    fn new(uuids: &[&'static str]) -> Self {
        Self(Arc::new(Mutex::new(Told {
            uuids: uuids.to_vec(),
            description: Description::default(),
            answers: HashMap::new(),
            compute: Ok(Vec::new()),
            graphics: Err(Missing::Unsupported),
            samples: Vec::new(),
            fallen_off: None,
            is_silent: false,
            is_lost: false,
            absent: None,
            calls: Vec::new(),
            sampled_since: Vec::new(),
        })))
    }

    fn change<T>(&self, change: impl FnOnce(&mut Told) -> T) -> T {
        change(&mut self.0.lock().unwrap())
    }

    fn answers(&self, call: Call, answers: &[Raw]) {
        self.change(|told| told.answers.insert(call, answers.to_vec()));
    }

    /// The calls since the last time.
    fn calls(&self) -> Vec<Call> {
        self.change(|told| std::mem::take(&mut told.calls))
    }
}

impl Driver for Fake {
    fn gpus(&self) -> Result<Vec<Gpu>, Missing> {
        self.change(|told| {
            if told.is_silent {
                return Err(Missing::TimedOut);
            }
            let uuids = told.uuids.iter().copied().map(str::to_owned);
            let gpus = (0..).zip(uuids).map(|(index, uuid)| Gpu { index, uuid });
            Ok(gpus.collect())
        })
    }

    fn describe(&self, _gpu: &Gpu, _gpus: &[Gpu]) -> Result<Description, Missing> {
        self.change(|told| Ok(told.description.clone()))
    }

    fn ask(&self, gpu: &Gpu, calls: &[Call]) -> Result<Vec<Vec<Raw>>, Missing> {
        self.change(|told| {
            if told.fallen_off == Some(gpu.uuid.as_str()) {
                return Err(Missing::Removed);
            }
            told.calls.extend(calls);
            let cannot = vec![Err(Missing::Unsupported); 8];
            let answers = calls.iter().map(|call| told.answers.get(call));
            Ok(answers.map(|it| it.unwrap_or(&cannot).clone()).collect())
        })
    }

    fn compute_processes(&self, _gpu: &Gpu) -> Result<Vec<Listed>, Missing> {
        self.change(|told| told.compute.clone())
    }

    fn graphics_processes(&self, _gpu: &Gpu) -> Result<Vec<Listed>, Missing> {
        self.change(|told| told.graphics.clone())
    }

    fn samples(&self, _gpu: &Gpu, since_us: u64) -> Result<Vec<Sampled>, Missing> {
        self.change(|told| {
            told.sampled_since.push(since_us);
            Ok(told.samples.clone())
        })
    }

    fn is_lost(&self) -> bool {
        self.change(|told| told.is_lost)
    }
}

fn nvml_below(root: Root, fake: &Fake, clock: Arc<FakeClock>) -> Nvml {
    let fake = fake.clone();
    let open = move || {
        let driver: Box<dyn Driver> = Box::new(fake.clone());
        let absent = fake.change(|told| {
            told.is_lost = false;
            told.absent
        });
        absent.map_or(Ok(driver), |why| Err(why.to_owned()))
    };
    Nvml::opened_by(Box::new(open), root, clock)
}

fn nvml(fake: &Fake) -> (Nvml, Arc<FakeClock>) {
    let clock = FakeClock::new(1);
    let nothing = Root::new("/nonexistent");
    (nvml_below(nothing, fake, clock.clone()), clock)
}

/// What the sources of `group` tell, by the ends of their ids.
fn told(nvml: &mut Nvml, group: ReadGroup) -> HashMap<String, Answer> {
    let readings = nvml.read(group, &[]);
    let sources = &nvml.told.as_ref().unwrap().sources;
    let mut told = HashMap::new();
    for reading in &readings.values {
        let source = &sources[usize::try_from(reading.source).unwrap()];
        assert_eq!(source.group, group);
        let answer = reading.sample.map(|sample| match sample {
            Sample::Level(level) => level,
            other => panic!("the driver tells levels, not {other:?}"),
        });
        let id = source.id.as_str().strip_prefix("nvml:GPU-").unwrap();
        assert_eq!(told.insert(id.to_owned(), answer), None, "{id} twice");
    }
    let of_group = sources.iter().filter(|source| source.group == group);
    assert_eq!(told.len(), of_group.count(), "every source tells something");
    told
}

const fn real(level: f64) -> Scalar {
    Scalar::Real(level)
}

#[test]
fn a_gpu_tells_its_values_in_the_units_of_their_metrics() {
    let fake = Fake::new(&[RTX]);
    fake.change(|told| told.description.fans = 2);
    fake.answers(Call::Utilization, &[Ok(97), Ok(40)]);
    fake.answers(Call::Power, &[Ok(301_500), Err(Missing::Failed)]);
    fake.answers(Call::ThrottleReasons, &[Ok(0x404)]);
    fake.answers(Call::Memory, &[Ok(3), Ok(5), Ok(10), Ok(2)]);
    fake.answers(Call::Fan(1), &[Ok(43)]);
    fake.answers(Call::EncoderSessions, &[Ok(1), Ok(60), Ok(2_500)]);
    let seconds = 1_000_000_000;
    let counters = [90_500, 3 * seconds, 0, 0, 0, seconds / 2, 7].map(Ok);
    fake.answers(Call::Counters, &counters);
    fake.answers(Call::PcieThroughput, &[Ok(9), Ok(8), Ok(9), Ok(8)]);
    let (mut nvml, _) = nvml(&fake);
    let catalog = nvml.discover().unwrap();
    assert!(catalog.sources.iter().all(|source| {
        source.quality == Quality::Usable
            && (source.kind == SampleKind::Measured)
                == (source.series.metric != Metric::GpuMemoryProcessAllocated)
    }));

    let now = told(&mut nvml, ReadGroup::Gpu);
    assert_eq!(now["rtx:utilization.compute"], Ok(Scalar::Whole(97)));
    assert_eq!(now["rtx:utilization.memory_busy"], Ok(Scalar::Whole(40)));
    assert_eq!(now["rtx:power.draw"], Ok(real(301.5)));
    assert_eq!(now["rtx:power.instant"], Err(Missing::Failed));
    assert_eq!(now["rtx:throttle_reasons"], Ok(Scalar::Whole(0x404)));
    assert_eq!(now["rtx:memory.framebuffer.total"], Ok(Scalar::Whole(10)));
    assert_eq!(now["rtx:temperature"], Err(Missing::Unsupported));
    let fans = told(&mut nvml, ReadGroup::GpuFans);
    assert_eq!(fans["rtx:fan.0"], Err(Missing::Unsupported));
    assert_eq!(fans["rtx:fan.1"], Ok(Scalar::Whole(43)));
    let health = told(&mut nvml, ReadGroup::GpuHealth);
    assert_eq!(health["rtx:encoder.fps"], Ok(Scalar::Whole(60)));
    assert_eq!(health["rtx:encoder.latency"], Ok(real(2.5)));
    let counters = told(&mut nvml, ReadGroup::GpuCounters);
    assert_eq!(counters["rtx:energy.total"], Ok(real(90.5)));
    assert_eq!(counters["rtx:throttle.time.power"], Ok(real(3_000.0)));
    assert_eq!(counters["rtx:throttle.time.reliability"], Ok(real(500.0)));
    assert_eq!(counters["rtx:pcie.replays"], Ok(Scalar::Whole(7)));
    let pcie = told(&mut nvml, ReadGroup::Pcie);
    assert_eq!(pcie["rtx:pcie.tx"], Err(Missing::UnitUnverified));
    assert_eq!(pcie["rtx:pcie.rx.driver"], Ok(Scalar::Whole(8)));
}

/// A GB10 has no framebuffer, no fan, and counts no traffic.
#[test]
fn a_gpu_with_the_memory_of_the_system_says_so() {
    let fake = Fake::new(&[RTX]);
    let (mut nvml, _) = nvml(&fake);
    let catalog = nvml.discover().unwrap();
    let model = catalog.entities[0].attribute(attributes::MEMORY_MODEL);
    assert_eq!(model, Some("unified"));
    assert_eq!(told(&mut nvml, ReadGroup::GpuFans).len(), 0);
    let pcie = told(&mut nvml, ReadGroup::Pcie);
    assert!(pcie.values().all(|it| *it == Err(Missing::Unsupported)));
}

#[test]
fn a_memory_nobody_could_tell_is_asked_about_again() {
    let fake = Fake::new(&[RTX]);
    fake.answers(Call::Memory, &[Err(Missing::TimedOut); 4]);
    let (mut nvml, _) = nvml(&fake);
    let model = |catalog: &Catalog| {
        let model = catalog.entities[0].attribute(attributes::MEMORY_MODEL);
        model.map(str::to_owned)
    };
    assert_eq!(model(&nvml.discover().unwrap()), None);
    assert_eq!(nvml.discover(), None);
    fake.answers(Call::Memory, &[Ok(1); 4]);
    let known = model(&nvml.discover().unwrap());
    assert_eq!(known.as_deref(), Some("framebuffer"));
    fake.calls();
    assert_eq!(nvml.discover(), None);
    assert_eq!(fake.calls(), [], "it is known now");
}

#[test]
fn a_gpu_is_described_with_clean_words() {
    let fake = Fake::new(&[RTX, OTHER]);
    fake.change(|told| {
        told.description.name = " \n".to_owned();
        told.description.attributes = vec![
            (attributes::VBIOS_VERSION, "98.03\u{1b}[31m.3B ".to_owned()),
            (attributes::BOARD_PART_NUMBER, "  ".to_owned()),
        ];
    });
    let catalog = nvml(&fake).0.discover().unwrap();
    let [first, second] = &catalog.entities[..] else {
        panic!("two GPUs, not {:?}", catalog.entities);
    };
    assert_eq!(first.id.as_str(), "gpu:GPU-rtx");
    assert_eq!(first.name, RTX, "it has no name of its own");
    assert_eq!(first.attribute(attributes::VBIOS_VERSION), Some("98.03.3B"));
    assert_eq!(first.attribute(attributes::BOARD_PART_NUMBER), None);
    assert_eq!(first.attribute(attributes::UUID), Some(RTX));
    assert_eq!(second.attribute(attributes::NVML_INDEX), Some("1"));
}

#[test]
fn what_a_gpu_cannot_do_is_asked_once_a_minute() {
    let fake = Fake::new(&[RTX]);
    fake.answers(Call::Utilization, &[Ok(1), Ok(1)]);
    fake.answers(Call::Temperature, &[Err(Missing::Failed)]);
    let (mut nvml, clock) = nvml(&fake);
    nvml.discover();
    fake.calls();
    told(&mut nvml, ReadGroup::Gpu);
    let all = fake.calls().len();
    let again = told(&mut nvml, ReadGroup::Gpu);
    assert_eq!(again["rtx:clock.sm"], Err(Missing::Unsupported));
    assert_eq!(fake.calls(), [Call::Utilization, Call::Temperature]);
    clock.advance_ms(60_000);
    told(&mut nvml, ReadGroup::Gpu);
    assert_eq!(fake.calls().len(), all);
}

/// Most of these take the driver milliseconds.
#[test]
fn what_never_changes_is_told_from_memory() {
    let fake = Fake::new(&[RTX]);
    fake.answers(Call::Cores, &[Ok(10_752)]);
    let clocks = [Ok(3_090), Err(Missing::Unsupported), Ok(1), Ok(2)];
    fake.answers(Call::MaximumClocks, &clocks);
    fake.answers(
        Call::Thresholds,
        &[Ok(95), Err(Missing::Failed), Ok(1), Ok(1)],
    );
    let (mut nvml, clock) = nvml(&fake);
    nvml.discover();
    told(&mut nvml, ReadGroup::GpuHealth);
    fake.calls();
    clock.advance_ms(120_000);
    let health = told(&mut nvml, ReadGroup::GpuHealth);
    assert_eq!(health["rtx:cores"], Ok(Scalar::Whole(10_752)));
    assert_eq!(
        health["rtx:clock.maximum.graphics"],
        Ok(Scalar::Whole(3_090))
    );
    assert_eq!(
        health["rtx:clock.maximum.memory"],
        Err(Missing::Unsupported)
    );
    let calls = fake.calls();
    assert!(!calls.contains(&Call::Cores) && !calls.contains(&Call::MaximumClocks));
    assert!(calls.contains(&Call::Thresholds), "one of them failed");
    clock.advance_ms(600_000);
    told(&mut nvml, ReadGroup::GpuHealth);
    assert!(fake.calls().contains(&Call::Cores));
}

#[test]
fn a_gpu_that_fell_off_takes_only_its_own_values() {
    let fake = Fake::new(&[RTX, OTHER]);
    fake.answers(Call::Temperature, &[Ok(50)]);
    fake.answers(Call::Cores, &[Ok(10_752)]);
    let (mut nvml, _) = nvml(&fake);
    nvml.discover();
    told(&mut nvml, ReadGroup::GpuHealth);
    fake.change(|told| told.fallen_off = Some(RTX));
    let now = told(&mut nvml, ReadGroup::Gpu);
    assert_eq!(now["rtx:temperature"], Err(Missing::Removed));
    assert_eq!(now["other:temperature"], Ok(Scalar::Whole(50)));
    let health = told(&mut nvml, ReadGroup::GpuHealth);
    assert_eq!(health["rtx:cores"], Err(Missing::Removed));
    fake.change(|told| told.uuids = vec![OTHER]);
    let left = nvml.discover().unwrap().entities;
    assert_eq!(left.len(), 1);
}

#[test]
fn a_driver_that_was_replaced_is_opened_again() {
    let fake = Fake::new(&[RTX]);
    let (mut nvml, _) = nvml(&fake);
    nvml.discover();
    fake.change(|told| told.is_lost = true);
    assert_eq!(nvml.discover(), None, "the same GPU as before");
    assert!(!fake.change(|told| told.is_lost), "it was opened anew");
    told(&mut nvml, ReadGroup::Gpu);

    fake.change(|told| {
        told.is_lost = true;
        told.absent = Some("there is no NVIDIA driver");
    });
    let catalog = nvml.discover().unwrap();
    assert_eq!(catalog.sources, []);
    assert_eq!(catalog.absent[0].why, "there is no NVIDIA driver");
    assert_eq!(nvml.read(ReadGroup::Gpu, &[]).values, []);
    assert_eq!(nvml.discover(), None);
    fake.change(|told| told.absent = None);
    assert_eq!(nvml.discover().unwrap().entities.len(), 1);
}

#[test]
fn a_driver_without_a_gpu_is_told_as_nothing() {
    let catalog = nvml(&Fake::new(&[])).0.discover().unwrap();
    assert_eq!(catalog.absent[0].what, "nvml");
    assert_eq!(catalog.absent[0].why, NO_GPU);
}

#[test]
fn a_driver_that_is_silent_for_once_keeps_its_gpus() {
    let fake = Fake::new(&[RTX]);
    fake.answers(Call::Memory, &[Ok(1); 4]);
    let (mut nvml, _) = nvml(&fake);
    nvml.discover();
    fake.change(|told| told.is_silent = true);
    assert_eq!(nvml.discover(), None);
    let now = told(&mut nvml, ReadGroup::Gpu);
    assert_eq!(now["rtx:memory.framebuffer.used"], Ok(Scalar::Whole(1)));
}

#[test]
fn a_new_toolkit_is_found() {
    let tree = Tree::new("nvml-toolkit");
    let mut nvml = nvml_below(tree.root(), &Fake::new(&[RTX]), FakeClock::new(1));
    assert!(nvml.discover().is_some());
    assert_eq!(nvml.discover(), None);
    tree.write("/opt/cuda/version.txt", "CUDA Version 11.0.228\n");
    let catalog = nvml.discover().unwrap();
    let toolkit = catalog.entities[0].attribute(attributes::CUDA_TOOLKIT);
    assert_eq!(toolkit, Some("11.0"));
}

const fn listed(pid: u32, memory_bytes: Option<u64>) -> Listed {
    Listed { pid, memory_bytes }
}

/// What the processes hold together, and their list.
fn processes(nvml: &mut Nvml) -> (Answer, Result<Vec<GpuProcess>, Missing>) {
    let held = told(nvml, ReadGroup::GpuProcess)["rtx:process.memory_allocated"];
    let mut lists = nvml.read(ReadGroup::GpuProcess, &[]).gpu_lists;
    assert_eq!(lists.len(), 1);
    assert_eq!(lists[0].gpu.as_str(), "gpu:GPU-rtx");
    (held, lists.remove(0).processes)
}

#[test]
fn a_list_the_driver_did_not_give_is_not_an_empty_one() {
    let fake = Fake::new(&[RTX]);
    let (mut nvml, _) = nvml(&fake);
    nvml.discover();
    let nobody = (Ok(Scalar::Whole(0)), Ok(Vec::new()));
    assert_eq!(processes(&mut nvml), nobody, "it cannot draw, so none does");
    assert_eq!(fake.change(|told| told.sampled_since.len()), 0);

    fake.change(|told| told.graphics = Err(Missing::TimedOut));
    let failed = (Err(Missing::TimedOut), Err(Missing::TimedOut));
    assert_eq!(processes(&mut nvml), failed);
    fake.change(|told| told.graphics = Ok(Vec::new()));
    fake.change(|told| told.compute = Err(Missing::Unsupported));
    let failed = (Err(Missing::Unsupported), Err(Missing::Unsupported));
    assert_eq!(processes(&mut nvml), failed);

    fake.change(|told| told.compute = Ok(vec![listed(7, None)]));
    let (held, list) = processes(&mut nvml);
    assert_eq!(held, Err(Missing::NoProcessMemoryVisible));
    assert_eq!(list.unwrap().len(), 1);
}

#[test]
fn each_reading_takes_the_samples_since_the_last_one() {
    let fake = Fake::new(&[RTX]);
    let sample = Sampled {
        pid: 7,
        at_us: 1_000,
        cores_percent: 94,
        encoder_percent: 0,
        decoder_percent: 0,
    };
    fake.change(|told| {
        told.compute = Ok(vec![listed(7, Some(1 << 30))]);
        told.graphics = Ok(vec![listed(7, Some(1 << 30))]);
        told.samples = vec![sample];
    });
    let (mut nvml, _) = nvml(&fake);
    nvml.discover();
    let (held, list) = processes(&mut nvml);
    assert_eq!(held, Ok(Scalar::Whole(1 << 30)));
    let list = list.unwrap();
    assert_eq!(list[0].usage, GpuUsageKind::ComputeAndGraphics);
    assert_eq!(list[0].utilization_percent, Some(94.0));
    fake.change(|told| told.samples.clear());
    let idle = processes(&mut nvml).1.unwrap();
    assert_eq!(idle[0].utilization_percent, None, "nothing seen is no 0 %");
    let since = fake.change(|told| told.sampled_since.clone());
    assert_eq!(since, [0, 1_000, 1_000, 1_000]);
}
