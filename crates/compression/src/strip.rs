//! What one series was, step by step, over the time of a block.

use std::ops::Range;

use dgxtop_core::bars::{Bar, Window};
use dgxtop_core::num::{ToF64Lossy, to_f32_lossy};

use crate::coder::{Coder, Reader, Writer};
use crate::grain::Grain;
use crate::numbers::Numbers;

/// What it was in one step.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    /// For how many seconds it was told; 0 in a gap.
    pub held_s: u16,
    pub mean: f32,
    /// Its highest second.
    pub peak: f32,
}

impl Sample {
    /// `None` when `bar` holds nothing.
    #[must_use]
    pub fn of(bar: &Bar) -> Option<Self> {
        let (mean, peak) = bar.mean().zip(bar.peak())?;
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "seconds of one step, bounded here"
        )]
        let held_s = bar.held_s.round().clamp(1.0, f64::from(u16::MAX)) as u16;
        Some(Self {
            held_s,
            mean: to_f32_lossy(mean),
            peak: to_f32_lossy(peak),
        })
    }

    /// Adds the `share` of it that lies in `bar`.
    fn hold_in(self, bar: &mut Bar, share: f64) {
        let held_s = f64::from(self.held_s) * share;
        bar.hold(held_s, f64::from(self.mean), f64::from(self.peak));
    }
}

/// See the module documentation.
#[derive(Debug, Clone, PartialEq)]
pub struct Strip {
    grain: Grain,
    /// The step of its first sample.
    first: usize,
    samples: Vec<Sample>,
}

impl Strip {
    #[must_use]
    pub const fn new(grain: Grain) -> Self {
        Self {
            grain,
            first: 0,
            samples: Vec::new(),
        }
    }

    #[must_use]
    pub const fn grain(&self) -> Grain {
        self.grain
    }

    /// Puts the sample of the step `place`. Time goes on: a step before its
    /// last one stays as it is.
    pub fn put(&mut self, place: usize, sample: Sample) {
        if sample.held_s == 0 {
            return;
        }
        if self.samples.is_empty() {
            self.first = place;
        }
        let gap = place.checked_sub(self.first + self.samples.len());
        if let Some(gap) = gap {
            self.samples
                .extend(std::iter::repeat_n(Sample::default(), gap));
            self.samples.push(sample);
        }
    }

    /// The steps that hold something, in their order.
    pub fn samples(&self) -> impl Iterator<Item = (usize, Sample)> {
        let samples = (self.first..).zip(self.samples.iter().copied());
        samples.filter(|(_, sample)| sample.held_s > 0)
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Lets the steps from `end` on go.
    pub fn truncate(&mut self, end: usize) {
        self.samples.truncate(end.saturating_sub(self.first));
        let last = self.samples.iter().rposition(|sample| sample.held_s > 0);
        self.samples.truncate(last.map_or(0, |last| last + 1));
    }

    /// The samples of steps that take `every` of its own.
    pub fn merged(&self, every: usize) -> impl Iterator<Item = (usize, Sample)> {
        let mut samples = self.samples().peekable();
        std::iter::from_fn(move || {
            let (place, _) = samples.peek()?;
            let place = place / every;
            let mut bar = Bar::default();
            while let Some((_, sample)) = samples.next_if(|(at, _)| at / every == place) {
                sample.hold_in(&mut bar, 1.0);
            }
            Some((place, Sample::of(&bar)?))
        })
    }

    /// Adds what it was to the `bars` of `window`. Its steps take `step_s`
    /// seconds each from `start_s` on (UTC); only the time `within` counts.
    pub fn draw(
        &self,
        (start_s, step_s): (i64, i64),
        within: &Range<i64>,
        window: &Window,
        bars: &mut [Bar],
    ) {
        let within = within.start.max(window.start_s)..within.end.min(window.end_s());
        for (place, sample) in self.samples() {
            let place = i64::try_from(place).unwrap_or(i64::MAX);
            let start = start_s.saturating_add(place.saturating_mul(step_s));
            let end = start.saturating_add(step_s).min(within.end);
            let mut at = start.max(within.start);
            // A step longer than a bar is spread over those it covers.
            while at < end
                && let Some(place) = window.place_of(at)
                && let Some(bar) = bars.get_mut(place)
            {
                let next = window.bar_start_s(place + 1).min(end);
                sample.hold_in(bar, (next - at).to_f64_lossy() / step_s.to_f64_lossy());
                at = next;
            }
        }
    }

    /// Packs all `steps` steps of its block.
    pub(crate) fn pack(&self, steps: usize) -> Vec<u8> {
        let (mut writer, mut told) = (Writer::new(), Told::new());
        let before = std::iter::repeat_n(Sample::default(), self.first);
        let samples = before.chain(self.samples.iter().copied());
        let after = std::iter::repeat(Sample::default());
        for sample in samples.chain(after).take(steps) {
            told.next(&mut writer, self.grain, sample);
        }
        writer.finish()
    }

    pub(crate) fn unpack(bytes: &[u8], grain: Grain, steps: usize) -> Self {
        let (mut reader, mut told) = (Reader::new(bytes), Told::new());
        let mut strip = Self::new(grain);
        for place in 0..steps {
            strip.put(place, told.next(&mut reader, grain, Sample::default()));
        }
        strip
    }
}

/// How a strip is told, sample by sample.
struct Told {
    held: Numbers,
    means: Numbers,
    /// How far the peaks lie above the means.
    rises: Numbers,
}

impl Told {
    const fn new() -> Self {
        Self {
            held: Numbers::new(),
            means: Numbers::new(),
            rises: Numbers::new(),
        }
    }

    fn next(&mut self, coder: &mut impl Coder, grain: Grain, sample: Sample) -> Sample {
        let held = self.held.next(coder, i64::from(sample.held_s));
        let Some(held_s) = u16::try_from(held).ok().filter(|held_s| *held_s > 0) else {
            return Sample::default();
        };
        let number_of = |value: f32| grain.number_of(f64::from(value));
        let value_of = |number: i64| to_f32_lossy(grain.value_of(number));
        let (mean, peak) = (number_of(sample.mean), number_of(sample.peak));
        let mean = self.means.next(coder, mean);
        let rise = self.rises.next(coder, peak.wrapping_sub(mean));
        Sample {
            held_s,
            mean: value_of(mean),
            peak: value_of(mean.wrapping_add(rise)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(held_s: u16, mean: f32, peak: f32) -> Sample {
        Sample { held_s, mean, peak }
    }

    fn strip(samples: &[(usize, Sample)]) -> Strip {
        let mut strip = Strip::new(Grain::Tenths);
        for (place, sample) in samples {
            strip.put(*place, *sample);
        }
        strip
    }

    #[test]
    fn a_strip_comes_back_as_it_was_packed() {
        let one = |mean| sample(1, mean, mean);
        for samples in [
            vec![(0, one(12.5))],
            vec![(3, one(0.0)), (4, one(-7.3)), (9, one(99.9))],
            vec![(7, sample(60, 41.5, 80.0)), (239, sample(3, 0.1, 0.0))],
        ] {
            let strip = strip(&samples);
            let bytes = strip.pack(240);
            assert_eq!(Strip::unpack(&bytes, Grain::Tenths, 240), strip);
            assert!(strip.samples().eq(samples));
        }
        assert_eq!(strip(&[]).pack(900), [0_u8; 0]);
        assert!(Strip::unpack(&[], Grain::Tenths, 900).is_empty());
    }

    #[test]
    fn time_only_goes_on() {
        let mut held = strip(&[(5, sample(1, 1.0, 1.0)), (5, sample(1, 2.0, 2.0))]);
        held.put(2, sample(1, 3.0, 3.0));
        held.put(9, Sample::default());
        assert!(held.samples().eq([(5, sample(1, 1.0, 1.0))]));
        held.put(8, sample(1, 4.0, 4.0));
        held.truncate(8);
        assert!(held.samples().eq([(5, sample(1, 1.0, 1.0))]));
        held.put(6, sample(1, 5.0, 5.0));
        assert_eq!(held.samples().count(), 2, "nothing is left of the gap");
        held.truncate(5);
        assert!(held.is_empty());
        held.put(1, sample(1, 6.0, 6.0));
        assert_eq!(held.samples().next().unwrap().0, 1);
    }

    /// Sixty seconds make a minute: its mean over the time that was told,
    /// its highest second.
    #[test]
    fn steps_merge_into_longer_ones() {
        let seconds = (30..120).map(|at: u16| {
            let mean = if at == 70 { 90.0 } else { f32::from(at / 60) };
            (usize::from(at), sample(1, mean, mean))
        });
        let seconds = strip(&seconds.collect::<Vec<_>>());
        let minutes: Vec<_> = seconds.merged(60).collect();
        assert_eq!(minutes[0], (0, sample(30, 0.0, 0.0)));
        assert_eq!(minutes[1], (1, sample(60, (59.0 + 90.0) / 60.0, 90.0)));
        assert_eq!(minutes.len(), 2);
    }

    #[test]
    fn samples_fall_into_the_bars_of_their_time() {
        let minutes = [
            (0, sample(60, 10.0, 20.0)),
            (1, sample(30, 40.0, 70.0)),
            (3, sample(60, 5.0, 5.0)),
        ];
        let minutes = strip(&minutes);
        let drawn = |window: Window, within: Range<i64>| {
            let mut bars = vec![Bar::default(); window.count];
            minutes.draw((600, 60), &within, &window, &mut bars);
            let bars = bars.iter().map(|bar| (bar.held_s, bar.mean(), bar.peak()));
            bars.collect::<Vec<_>>()
        };
        let gap = (0.0, None, None);
        let window = |start_s, step_s, count| Window {
            start_s,
            step_s,
            count,
        };
        // Two minutes a bar, the first bar before them.
        assert_eq!(
            drawn(window(480, 120, 3), 0..10_000),
            [
                gap,
                (90.0, Some(20.0), Some(70.0)),
                (60.0, Some(5.0), Some(5.0))
            ]
        );
        // Only until 11:00: half of the second minute.
        assert_eq!(
            drawn(window(600, 120, 1), 0..690),
            [(75.0, Some((600.0 + 15.0 * 40.0) / 75.0), Some(70.0))]
        );
        // Finer bars than it has: each is the mean of its minute.
        assert_eq!(
            drawn(window(640, 15, 4), 0..10_000),
            [
                (15.0, Some(10.0), Some(20.0)),
                (5.0 + 5.0, Some((50.0 + 200.0) / 10.0), Some(70.0)),
                (7.5, Some(40.0), Some(70.0)),
                (7.5, Some(40.0), Some(70.0)),
            ]
        );
    }
}
