//! The blocks of everything recorded (D-171).
//!
//! Readings come in by the second. A block whose time is over is made into
//! the next coarser level, packed, and from then on only read. With a file
//! its bytes leave the memory; a chart that needs them again says so, and
//! draws them once they are back.

use std::collections::{BTreeMap, BTreeSet};
use std::iter::successors;
use std::ops::Range;

use dgxtop_compression::{Grain, Packed, Sample, Strip, Strips, Track, pack};
use dgxtop_core::bars::{Bar, Window};
use dgxtop_core::recorded::{BlockId, Level, StoredBlock};

/// What was read last tells of a time up to three intervals before it, of a
/// minute each at most.
const LATE_S: i64 = 200;

#[derive(Debug, Default)]
pub(crate) struct Blocks {
    by_id: BTreeMap<BlockId, Block>,
    /// Those a chart waits for: only the file has them.
    wanted: BTreeSet<BlockId>,
    /// Those the file is to forget.
    gone: Vec<BlockId>,
    /// The highest number a track ever had.
    last_number: u32,
}

#[derive(Debug)]
enum Block {
    /// It is being filled.
    Open {
        strips: Strips,
        /// Since the file took it last.
        has_changed: bool,
    },
    /// Its time is over.
    Closed {
        size: usize,
        /// `None` while only the file has it.
        packed: Option<Box<Packed>>,
        is_in_file: bool,
        /// A chart drew it since the last [`Blocks::rest`].
        is_used: bool,
    },
}

impl Block {
    const fn open(strips: Strips) -> Self {
        Self::Open {
            strips,
            has_changed: true,
        }
    }

    fn closed(strips: &Strips, level: Level) -> Option<Self> {
        let packed = Packed::open(pack(strips, level.samples()), level.samples())?;
        Some(Self::Closed {
            size: packed.size(),
            packed: Some(Box::new(packed)),
            is_in_file: false,
            is_used: false,
        })
    }

    const fn is_open(&self) -> bool {
        matches!(self, Self::Open { .. })
    }
}

impl Blocks {
    /// For a new series or run: none that is gone had it.
    pub(crate) const fn new_number(&mut self) -> u32 {
        self.last_number = self.last_number.saturating_add(1);
        self.last_number
    }

    pub(crate) const fn last_number(&self) -> u32 {
        self.last_number
    }

    /// A series was `mean` in the second `second` (UTC). What comes too
    /// late for its block is left out.
    pub(crate) fn write(&mut self, track: Track, grain: Grain, second: i64, mean: f32) {
        let id = BlockId::holding(Level::Second, second);
        let block = self.by_id.entry(id);
        let block = block.or_insert_with(|| Block::open(Strips::new()));
        if let Block::Open {
            strips,
            has_changed,
        } = block
        {
            *has_changed = true;
            let strip = strips.entry(track).or_insert_with(|| Strip::new(grain));
            let sample = Sample {
                held_s: 1,
                mean,
                peak: mean,
            };
            strip.put(place_of(id, second), sample);
        }
    }

    /// Closes the blocks whose time is over at `now_s` (UTC), finest first,
    /// so that each level takes in all of the finer one before.
    pub(crate) fn close_ended(&mut self, now_s: i64) {
        for level in Level::ALL {
            let ended = self.open_ones(level).map(|(id, _)| id);
            let mut ended: Vec<BlockId> = ended.filter(|id| is_over(*id, now_s)).collect();
            ended.reverse();
            for id in ended {
                if let Some(Block::Open { strips, .. }) = self.by_id.remove(&id) {
                    self.fold(id, &strips);
                    self.lay(id, strips, now_s);
                }
            }
        }
    }

    /// The open blocks of a level, the latest first: they are its last ones.
    fn open_ones(&self, level: Level) -> impl Iterator<Item = (BlockId, &Strips)> {
        self.of_level(level).map_while(|(id, block)| match block {
            Block::Open { strips, .. } => Some((*id, strips)),
            Block::Closed { .. } => None,
        })
    }

    /// The blocks of a level, the latest first.
    fn of_level(&self, level: Level) -> impl Iterator<Item = (&BlockId, &Block)> {
        let at = |start_s| BlockId { level, start_s };
        self.by_id.range(at(i64::MIN)..=at(i64::MAX)).rev()
    }

    /// Makes the strips of a block into the next coarser level.
    fn fold(&mut self, id: BlockId, finer: &Strips) {
        let Some(level) = id.level.coarser() else {
            return;
        };
        let coarser = BlockId::holding(level, id.start_s);
        let block = self.by_id.entry(coarser);
        let block = block.or_insert_with(|| Block::open(Strips::new()));
        let Block::Open {
            strips,
            has_changed,
        } = block
        else {
            return;
        };
        *has_changed = true;
        let first = place_of(coarser, id.start_s);
        let every = usize::try_from(level.step_s() / id.level.step_s()).unwrap_or(1);
        for (track, strip) in finer {
            let into = strips.entry(*track);
            let into = into.or_insert_with(|| Strip::new(strip.grain()));
            for (place, sample) in strip.merged(every) {
                into.put(first + place, sample);
            }
        }
    }

    /// Puts a block there: open while its time goes on, else packed.
    pub(crate) fn lay(&mut self, id: BlockId, strips: Strips, now_s: i64) {
        let block = if is_over(id, now_s) {
            Block::closed(&strips, id.level)
        } else {
            Some(Block::open(strips))
        };
        if let Some(block) = block {
            self.by_id.insert(id, block);
        }
    }

    /// What a series was in each bar of `window`.
    pub(crate) fn bars(&mut self, track: Track, window: &Window) -> Vec<Bar> {
        let mut bars = vec![Bar::default(); window.count];
        let level = Level::for_bars(window.step_s);
        // A finer block that is still open is in no coarser one yet.
        let finer = Level::ALL.into_iter().filter(|finer| *finer < level);
        for (id, strips) in finer.flat_map(|finer| self.open_ones(finer)) {
            if let Some(strip) = strips.get(&track) {
                draw(strip, id, &(id.start_s..id.end_s()), window, &mut bars);
            }
        }
        let first = BlockId::holding(level, window.start_s);
        let next = |id: &BlockId| Some(BlockId::holding(level, id.end_s()));
        for id in successors(Some(first), next).take_while(|id| id.start_s < window.end_s()) {
            self.draw_block(id, track, window, &mut bars);
        }
        bars
    }

    /// Adds what a series was in the time of the block `id`. Of the time
    /// before its first step there, of all of it where its level has nothing
    /// any more, a coarser one tells the means of longer steps.
    fn draw_block(&mut self, id: BlockId, track: Track, window: &Window, bars: &mut [Bar]) {
        let mut within = id.start_s..id.end_s();
        for level in successors(Some(id.level), |level| level.coarser()) {
            within.end -= within.end.rem_euclid(level.step_s());
            if within.is_empty() {
                return;
            }
            let id = BlockId::holding(level, id.start_s);
            match self.strip(id, track) {
                Found::Strip(strip) => {
                    draw(&strip, id, &within, window, bars);
                    let first = strip.samples().next().map(|(place, _)| start_of(id, place));
                    within.end = first.unwrap_or(within.end).min(within.end);
                }
                Found::Later => return,
                Found::Nothing => {}
            }
        }
    }

    fn strip(&mut self, id: BlockId, track: Track) -> Found {
        let strip = match self.by_id.get_mut(&id) {
            None => None,
            Some(Block::Open { strips, .. }) => strips.get(&track).cloned(),
            Some(Block::Closed {
                packed, is_used, ..
            }) => {
                *is_used = true;
                let Some(packed) = packed else {
                    self.wanted.insert(id);
                    return Found::Later;
                };
                packed.strip(track)
            }
        };
        strip.map_or(Found::Nothing, Found::Strip)
    }

    /// When the first of them begins.
    pub(crate) fn first_s(&self) -> Option<i64> {
        let first = |level| self.of_level(level).last().map(|(id, _)| id.start_s);
        Level::ALL.into_iter().filter_map(first).min()
    }

    /// Whether a chart waits for something of the file.
    pub(crate) fn is_waiting(&self) -> bool {
        !self.wanted.is_empty()
    }

    /// The blocks that charts wait for.
    pub(crate) fn take_wanted(&mut self) -> BTreeSet<BlockId> {
        std::mem::take(&mut self.wanted)
    }

    /// What the file holds of a block. One it does not have, or that cannot
    /// be read, is gone: a coarser level tells its time.
    pub(crate) fn take_back(&mut self, id: BlockId, bytes: Option<Vec<u8>>) {
        let back = bytes.and_then(|bytes| Packed::open(bytes, id.level.samples()));
        if let Some(Block::Closed { packed, .. }) = self.by_id.get_mut(&id) {
            *packed = back.map(Box::new);
            if packed.is_none() {
                self.remove(id);
            }
        }
    }

    /// Lets the bytes go that the file has and no chart drew since the last
    /// time.
    pub(crate) fn rest(&mut self) {
        for block in self.by_id.values_mut() {
            if let Block::Closed {
                packed,
                is_in_file,
                is_used,
                ..
            } = block
                && !std::mem::take(is_used)
                && *is_in_file
            {
                *packed = None;
            }
        }
    }

    /// Keeps the closed blocks of each level within its `budget` of bytes:
    /// the oldest ones go.
    pub(crate) fn prune(&mut self, budget: impl Fn(Level) -> usize) {
        for level in Level::ALL {
            let (mut room, mut over) = (budget(level), Vec::new());
            for (id, block) in self.of_level(level) {
                if let Block::Closed { size, .. } = block {
                    match room.checked_sub(*size) {
                        Some(left) if over.is_empty() => room = left,
                        _ => over.push(*id),
                    }
                }
            }
            for id in over {
                self.remove(id);
            }
        }
    }

    fn remove(&mut self, id: BlockId) {
        // Of an open one the file may hold what it was a minute ago.
        if self.by_id.remove(&id).is_some() {
            self.gone.push(id);
        }
    }

    /// Lets go what lies after `now_s`: that time comes, or comes again. A
    /// closed block that holds the present goes whole, so it is filled anew;
    /// the next coarser level knows what it was.
    pub(crate) fn forget_after(&mut self, now_s: i64) {
        let ahead = self.by_id.extract_if(.., |id, block| {
            id.start_s > now_s || (id.end_s() > now_s && !block.is_open())
        });
        self.gone.extend(ahead.map(|(id, _)| id));
        for (id, block) in &mut self.by_id {
            if let Block::Open { strips, .. } = block {
                for strip in strips.values_mut() {
                    strip.truncate(place_of(*id, now_s));
                }
            }
        }
    }

    /// What the file does not hold yet, and the blocks it is to forget. The
    /// next call gives what changed after this one, unless
    /// [`Self::not_saved`] says that nothing was written.
    pub(crate) fn unsaved(&mut self) -> (Vec<StoredBlock>, Vec<BlockId>) {
        let mut unsaved = Vec::new();
        for (id, block) in &mut self.by_id {
            let packed = match block {
                Block::Open {
                    strips,
                    has_changed,
                } => std::mem::take(has_changed).then(|| pack(strips, id.level.samples())),
                Block::Closed {
                    packed: Some(packed),
                    is_in_file: false,
                    ..
                } => Some(packed.bytes().to_vec()),
                Block::Closed { .. } => None,
            };
            unsaved.extend(packed.map(|packed| StoredBlock {
                id: *id,
                is_open: block.is_open(),
                packed,
            }));
        }
        (unsaved, std::mem::take(&mut self.gone))
    }

    /// The file has these.
    pub(crate) fn saved(&mut self, blocks: &[StoredBlock]) {
        for stored in blocks {
            if let Some(Block::Closed { is_in_file, .. }) = self.by_id.get_mut(&stored.id) {
                *is_in_file = true;
            }
        }
    }

    /// The file took none of them, and still holds the ones that are `gone`.
    pub(crate) fn not_saved(&mut self, blocks: &[StoredBlock], gone: Vec<BlockId>) {
        self.gone.extend(gone);
        for stored in blocks {
            if let Some(Block::Open { has_changed, .. }) = self.by_id.get_mut(&stored.id) {
                *has_changed = true;
            }
        }
    }

    /// Goes on with what the file holds.
    pub(crate) fn restore(
        &mut self,
        last_number: u32,
        open: Vec<StoredBlock>,
        closed: Vec<(BlockId, usize)>,
    ) {
        self.last_number = last_number;
        let closed = closed.into_iter().map(|(id, size)| {
            let block = Block::Closed {
                size,
                packed: None,
                is_in_file: true,
                is_used: false,
            };
            (id, block)
        });
        self.by_id = closed.collect();
        for stored in open {
            if let Some(packed) = Packed::open(stored.packed, stored.id.level.samples()) {
                let block = Block::open(packed.strips());
                self.by_id.insert(stored.id, block);
            }
        }
    }
}

enum Found {
    Strip(Strip),
    /// Its block is on its way back from the file.
    Later,
    Nothing,
}

fn draw(strip: &Strip, id: BlockId, within: &Range<i64>, window: &Window, bars: &mut [Bar]) {
    strip.draw((id.start_s, id.level.step_s()), within, window, bars);
}

/// When the step `place` of a block begins, UTC seconds.
fn start_of(id: BlockId, place: usize) -> i64 {
    let place = i64::try_from(place).unwrap_or(i64::MAX);
    let since_start = place.saturating_mul(id.level.step_s());
    id.start_s.saturating_add(since_start)
}

/// The step of a block that holds `utc_s`; past its end where that lies
/// after it.
pub(crate) fn place_of(id: BlockId, utc_s: i64) -> usize {
    let place = utc_s
        .saturating_sub(id.start_s)
        .div_euclid(id.level.step_s());
    usize::try_from(place).unwrap_or(0).min(id.level.samples())
}

pub(crate) const fn is_over(id: BlockId, now_s: i64) -> bool {
    id.end_s() + LATE_S <= now_s
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRACK: Track = Track { number: 7, part: 0 };
    const QUARTER: i64 = 900;
    /// The start of a block of every level.
    const START: i64 = 4_000 * 5 * 86_400;

    /// Records `value_at` of each second from `from` until `until` after
    /// the start, as the readings come, the clock a second ahead.
    fn record(blocks: &mut Blocks, (from, until): (i64, i64), value_at: impl Fn(i64) -> f32) {
        for second in from..until {
            blocks.write(TRACK, Grain::Tenths, START + second, value_at(second));
            blocks.close_ended(START + second + 1);
        }
    }

    /// The bars from `from` on: for how many seconds each was told, its mean
    /// and its peak.
    fn bars(blocks: &mut Blocks, from: i64, step_s: i64, count: usize) -> Vec<(f64, f64, f64)> {
        let window = Window {
            start_s: START + from,
            step_s,
            count,
        };
        let bars = blocks.bars(TRACK, &window);
        let told = |bar: &Bar| Some((bar.held_s, bar.mean()?, bar.peak()?));
        bars.iter()
            .map(|bar| told(bar).unwrap_or_default())
            .collect()
    }

    /// As the file has it when the next start reads it.
    fn reopened(blocks: &mut Blocks) -> (Blocks, BTreeMap<BlockId, Vec<u8>>) {
        let (stored, gone) = blocks.unsaved();
        assert_eq!(gone, []);
        blocks.saved(&stored);
        let (open, closed): (Vec<_>, Vec<_>) = stored.into_iter().partition(|block| block.is_open);
        let sizes = closed.iter().map(|block| (block.id, block.packed.len()));
        let mut again = Blocks::default();
        again.restore(blocks.last_number(), open, sizes.collect());
        let bytes = closed.into_iter().map(|block| (block.id, block.packed));
        (again, bytes.collect())
    }

    /// Bars of any size are the exact means of their seconds, whichever
    /// blocks have them: some closed, some made of closed ones, some open.
    #[test]
    fn bars_are_the_means_of_their_seconds() {
        let mut blocks = Blocks::default();
        let value = |second: i64| if second % 60 < 15 { 80.0 } else { 20.0 };
        record(&mut blocks, (30, 5 * 3_600 + 90), value);
        assert_eq!(
            bars(&mut blocks, 0, 15, 5),
            [
                (0.0, 0.0, 0.0),
                (0.0, 0.0, 0.0),
                (15.0, 20.0, 20.0),
                (15.0, 20.0, 20.0),
                (15.0, 80.0, 80.0)
            ]
        );
        let minute = (60.0, 35.0, 80.0);
        assert_eq!(bars(&mut blocks, 60, 60, 300), vec![minute; 300]);
        let last = (30.0, 50.0, 80.0);
        assert_eq!(
            bars(&mut blocks, 18_000, 60, 3),
            [minute, last, (0.0, 0.0, 0.0)]
        );
        let day = bars(&mut blocks, 0, 86_400, 1)[0];
        assert_eq!((day.0, day.2), (18_060.0, 80.0));
        let seconds = 30..18_090;
        let sum: f64 = seconds.map(|second| f64::from(value(second))).sum();
        assert!((day.1 - sum / 18_060.0).abs() < 0.001, "{day:?}");
    }

    /// Where the seconds are gone the minutes tell of their time, and where
    /// those are gone too the quarters.
    #[test]
    fn a_coarser_level_tells_what_a_finer_one_forgot() {
        let mut blocks = Blocks::default();
        record(&mut blocks, (0, 9 * 3_600), |second| {
            if second % 60 == 0 { 70.0 } else { 10.0 }
        });
        assert_eq!(
            bars(&mut blocks, 0, 1, 2),
            [(1.0, 70.0, 70.0), (1.0, 10.0, 10.0)]
        );
        blocks.prune(|level| {
            if level == Level::Second {
                0
            } else {
                usize::MAX
            }
        });
        assert_eq!(bars(&mut blocks, 0, 1, 2), vec![(1.0, 11.0, 70.0); 2]);
        assert_eq!(bars(&mut blocks, 0, 60, 2), vec![(60.0, 11.0, 70.0); 2]);
        blocks.prune(|_| 0);
        let present = bars(&mut blocks, 9 * 3_600 - 60, 1, 60);
        assert_eq!(present[0], (1.0, 70.0, 70.0), "what is open stays");
        assert_eq!(
            bars(&mut blocks, 0, 60, 1),
            [(60.0, 11.0, 70.0)],
            "of a quarter"
        );
    }

    /// A block whose seconds begin in the middle of a minute, after minutes
    /// recorded by a build that kept no seconds: the whole minutes before
    /// them show, and nothing twice.
    #[test]
    fn whole_coarser_steps_lead_to_the_first_finer_one() {
        let mut blocks = Blocks::default();
        let minutes = BlockId::holding(Level::Minute, START);
        let mut strip = Strip::new(Grain::Tenths);
        for place in 0..5 {
            let sample = Sample {
                held_s: if place == 4 { 20 } else { 60 },
                mean: 30.0,
                peak: 50.0,
            };
            strip.put(place, sample);
        }
        blocks.lay(minutes, Strips::from([(TRACK, strip)]), START + 270);
        record(&mut blocks, (270, 330), |_| 90.0);
        let (minute, second) = ((1.0, 30.0, 50.0), (1.0, 90.0, 90.0));
        assert_eq!(bars(&mut blocks, 238, 1, 2), [minute; 2]);
        assert_eq!(bars(&mut blocks, 240, 1, 30), [(0.0, 0.0, 0.0); 30]);
        assert_eq!(bars(&mut blocks, 270, 1, 60), [second; 60]);
        assert_eq!(bars(&mut blocks, 180, 60, 1), [(60.0, 30.0, 50.0)]);
    }

    /// The budget is that of each level; the oldest blocks go first, and the
    /// file is told.
    #[test]
    fn the_oldest_blocks_give_way() {
        let mut blocks = Blocks::default();
        record(&mut blocks, (0, 8 * QUARTER), |second| {
            f32::from(second % 7 == 0)
        });
        let sizes: Vec<usize> = blocks
            .by_id
            .values()
            .filter_map(|block| match block {
                Block::Closed { size, .. } => Some(*size),
                Block::Open { .. } => None,
            })
            .collect();
        assert_eq!(sizes.len(), 7, "the eighth goes on");
        blocks.prune(|_| sizes[5] + sizes[6] + 1);
        let (stored, mut gone) = blocks.unsaved();
        gone.sort_unstable();
        let of = |quarter| BlockId::holding(Level::Second, START + quarter * QUARTER);
        assert_eq!(gone, [of(0), of(1), of(2), of(3), of(4)]);
        let closed = stored.iter().filter(|block| !block.is_open);
        assert_eq!(
            closed.map(|block| block.id).collect::<Vec<_>>(),
            [of(5), of(6)]
        );
    }

    /// Only what changed goes to the file, and again when it was not
    /// written. What rests there comes back for the chart that asks for it.
    #[test]
    fn the_file_gets_the_changes_and_gives_them_back() {
        let mut blocks = Blocks::default();
        record(&mut blocks, (0, QUARTER + LATE_S), |second| {
            f32::from(second % 5 == 0)
        });
        let (first, _) = blocks.unsaved();
        assert_eq!(
            first.len(),
            3,
            "a closed quarter, the open one, and its minutes"
        );
        blocks.not_saved(&first, Vec::new());
        let (mut again, bytes) = reopened(&mut blocks);
        assert_eq!(blocks.unsaved(), (Vec::new(), Vec::new()));

        let expected = bars(&mut blocks, 0, 5, 200);
        let waiting = bars(&mut again, 0, 5, 200);
        assert_eq!(waiting[..180], vec![(0.0, 0.0, 0.0); 180]);
        assert_eq!(waiting[180..], expected[180..], "the open one is there");
        let wanted: Vec<BlockId> = again.take_wanted().into_iter().collect();
        assert_eq!(wanted, [BlockId::holding(Level::Second, START)]);
        again.take_back(wanted[0], bytes.get(&wanted[0]).cloned());
        assert_eq!(bars(&mut again, 0, 5, 200), expected);
        assert!(!again.is_waiting());

        // Drawn since the last time it stays, then it rests.
        again.rest();
        bars(&mut again, 0, 5, 1);
        assert!(!again.is_waiting());
        (0..2).for_each(|_| again.rest());
        bars(&mut again, 0, 5, 1);
        assert!(again.is_waiting());
    }

    /// Of a block that cannot be read the next coarser one tells, and it
    /// leaves the file.
    #[test]
    fn a_damaged_block_is_let_go() {
        let mut blocks = Blocks::default();
        record(&mut blocks, (0, QUARTER + LATE_S), |_| 40.0);
        for damaged in [None, Some(vec![9; 40])] {
            let (mut again, _) = reopened(&mut blocks);
            bars(&mut again, 0, 1, 1);
            let id = *again.take_wanted().first().unwrap();
            again.take_back(id, damaged);
            assert_eq!(bars(&mut again, 0, 1, 1), [(1.0, 40.0, 40.0)]);
            assert_eq!(again.unsaved().1, [id]);
            blocks.not_saved(&[], Vec::new());
            for block in blocks.by_id.values_mut() {
                match block {
                    Block::Open { has_changed, .. } => *has_changed = true,
                    Block::Closed { is_in_file, .. } => *is_in_file = false,
                }
            }
        }
    }

    /// What lies ahead of a clock that was set back goes, and that time is
    /// filled anew.
    #[test]
    fn a_time_that_comes_again_is_filled_anew() {
        let mut blocks = Blocks::default();
        record(&mut blocks, (0, 3 * QUARTER), |_| 10.0);
        blocks.forget_after(START + QUARTER + 300);
        record(&mut blocks, (QUARTER + 300, QUARTER + 420), |_| 90.0);
        let around = bars(&mut blocks, QUARTER + 180, 60, 5);
        let (old, new) = ((60.0, 10.0, 10.0), (60.0, 90.0, 90.0));
        assert_eq!(around, [old, old, new, new, (0.0, 0.0, 0.0)]);
    }
}
