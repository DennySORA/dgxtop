//! How busy a GPU was between two readings.
//!
//! Asked for it, the driver tells the last sixth of a second alone: of a
//! load that comes and goes, one look a second catches the one or the other.
//! It also keeps a sample of every fifth of a second, each the mean of the
//! time since the one before it, so nothing is missed (D-168).

use dgxtop_core::metric::Scalar;
use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::reading::{Missing, Moment, Reading, Readings, Sample};

use super::REFUSAL_HOLDS_NS;
use super::driver::{Driver, Gpu};

/// How far back the first reading looks.
const FIRST_WINDOW_US: u64 = 1_000_000;

/// What of a GPU works.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Part {
    Cores,
    Memory,
}

/// How much of the time since the sample before it a part worked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Worked {
    /// On the driver's own clock.
    pub(super) at_us: u64,
    pub(super) percent: u32,
}

/// The samples of one GPU, as far as they were told.
#[derive(Debug, Default)]
pub(super) struct Busy {
    /// Of the newest one, on the driver's own clock.
    at_us: u64,
    /// When they were asked for.
    read_ns: u64,
    refused_until_ns: u64,
    is_idle: bool,
}

impl Busy {
    /// Tells what was sampled since the reading before, in place of the
    /// driver's own figures at `places`: of the cores and of the memory.
    /// While the cores rest nothing works in the memory for them.
    pub(super) fn tell(
        &mut self,
        driver: &dyn Driver,
        gpu: &Gpu,
        places: [u32; 2],
        readings: &mut Readings,
    ) {
        self.is_idle = false;
        let now_ns = readings.at_ns;
        if now_ns < self.refused_until_ns {
            return;
        }
        let (sampled_us, since_ns) = (self.at_us, self.read_ns);
        let sampled = |part| -> Result<Vec<Worked>, Missing> {
            let mut samples = driver.worked(gpu, part, sampled_us)?;
            samples.sort_unstable_by_key(|sample| sample.at_us);
            if let (0, Some(newest)) = (sampled_us, samples.last().copied()) {
                samples.retain(|sample| newest.at_us - sample.at_us < FIRST_WINDOW_US);
            }
            Ok(samples)
        };
        let cores = match sampled(Part::Cores) {
            Ok(cores) => cores,
            Err(why) => {
                if why == Missing::Unsupported {
                    self.refused_until_ns = now_ns.saturating_add(REFUSAL_HOLDS_NS);
                }
                return;
            }
        };
        let Some(newest) = cores.last() else {
            return;
        };
        (self.at_us, self.read_ns) = (newest.at_us, now_ns);
        self.is_idle = cores.iter().all(|sample| sample.percent == 0);
        let [of_cores, of_memory] = places;
        put(&cores, of_cores, since_ns, readings);
        if !self.is_idle {
            put(
                &sampled(Part::Memory).unwrap_or_default(),
                of_memory,
                since_ns,
                readings,
            );
        }
    }

    /// Whether the cores did nothing at all since the reading before.
    pub(super) const fn is_idle(&self) -> bool {
        self.is_idle
    }

    /// The driver's time up to which that is known.
    pub(super) const fn at_us(&self) -> u64 {
        self.at_us
    }
}

/// Puts the mean of `samples` in place of what `readings` hold for `place`,
/// and each of them at its own moment since the reading of `since_ns`.
fn put(samples: &[Worked], place: u32, since_ns: u64, readings: &mut Readings) {
    let (Some(first), Some(newest)) = (samples.first(), samples.last()) else {
        return;
    };
    let mut told = readings.values.iter_mut();
    let Some(told) = told.find(|reading| reading.source == place) else {
        return;
    };
    let sum: u64 = samples.iter().map(|sample| u64::from(sample.percent)).sum();
    let mean = sum.to_f64_lossy() / samples.len().to_f64_lossy();
    told.sample = Ok(Sample::Level(Scalar::Real(mean)));
    // The two clocks differ by an unknown time that is less than a sample's:
    // spread evenly, none of them is lost and their mean stays right. Of a
    // long pause the driver knows the end only.
    let elapsed_ns = readings.at_ns.saturating_sub(since_ns);
    let is_same = samples.iter().all(|sample| sample.percent == first.percent);
    let covers_ns = (newest.at_us - first.at_us).saturating_mul(1_000);
    if since_ns == 0 || is_same || covers_ns < elapsed_ns / 2 {
        return;
    }
    let count = samples.len() as u64;
    let moments = (1..).zip(samples).map(|(number, sample)| Moment {
        at_ns: since_ns + elapsed_ns / count * number,
        values: vec![Reading {
            source: place,
            sample: Ok(Sample::Level(Scalar::Whole(sample.percent.into()))),
        }],
    });
    readings.earlier.extend(moments);
}

#[cfg(test)]
mod tests {
    use super::*;
    use dgxtop_core::clock::{NANOS_PER_MILLI, NANOS_PER_SECOND};
    use dgxtop_core::reading::ReadGroup;

    const SECOND: u64 = NANOS_PER_SECOND;

    fn worked(percent: &[u32]) -> Vec<Worked> {
        let samples = (1..).zip(percent).map(|(number, percent)| Worked {
            at_us: 5_000_000 + number * 200_000,
            percent: *percent,
        });
        samples.collect()
    }

    /// The value and the moments that `percent`, read at 10 s, give after a
    /// reading at `since_ns`.
    fn told(percent: &[u32], since_ns: u64) -> (Result<Sample, Missing>, Vec<(u64, u64)>) {
        let mut readings = Readings::new(ReadGroup::Gpu, 10 * SECOND);
        readings.level(3, Ok(Scalar::Whole(97)));
        put(&worked(percent), 3, since_ns, &mut readings);
        let moments = readings.earlier.iter().map(|moment| {
            let Ok(Sample::Level(level)) = moment.values[0].sample else {
                panic!("a level, not {:?}", moment.values);
            };
            (moment.at_ns / NANOS_PER_MILLI, level.whole().unwrap())
        });
        (readings.values[0].sample, moments.collect())
    }

    #[test]
    fn a_reading_is_the_mean_of_all_there_was() {
        let mean = |mean| Ok(Sample::Level(Scalar::Real(mean)));
        let moments = vec![
            (9_200, 100),
            (9_400, 100),
            (9_600, 0),
            (9_800, 0),
            (10_000, 90),
        ];
        assert_eq!(
            told(&[100, 100, 0, 0, 90], 9 * SECOND),
            (mean(58.0), moments)
        );
        // One more came in than usual: it is as long as the others.
        let (value, moments) = told(&[60, 0, 0, 0, 0, 0], 9 * SECOND);
        assert_eq!(value, mean(10.0));
        assert_eq!((moments.len(), moments[0]), (6, (9_166, 60)));
        assert_eq!(told(&[7, 7, 7], 9 * SECOND), (mean(7.0), vec![]));
        assert_eq!(told(&[0, 8], 0), (mean(4.0), vec![]), "the first reading");
        // The samples end the minute that was missed; what was before them
        // nobody knows.
        assert_eq!(told(&[0, 8], SECOND), (mean(4.0), vec![]));
        assert_eq!(
            told(&[], 9 * SECOND),
            (Ok(Sample::Level(Scalar::Whole(97))), vec![])
        );
    }
}
