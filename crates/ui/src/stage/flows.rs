//! Charts on their way through time.
//!
//! The right edge of a chart stands a little behind the present, so what it
//! moves on to is always known already: the chart flows evenly from one beat
//! to the next and shows nothing that was not read. A chart that scales
//! itself glides to its new scale.

use std::time::Duration;

use dgxtop_core::num::ToF64Lossy;
use dgxtop_core::view::Trend;
use ratatui::buffer::Buffer;

use super::frame::Frame;
use super::{Change, Need, RISE, predecessor};
use crate::motion::{Spring, ease_out, progress};
use crate::num::mark;
use crate::scene::{Moment, Pace, Scene};

/// What the readings of a beat take to the screen at most, unless a quarter
/// of the time between two beats is longer.
const LATE_NS: u64 = 60_000_000;
/// With more time between two beats a chart would stand too far behind the
/// present, so it moves on at each beat instead.
const LONGEST_BEAT_NS: u64 = 2_000_000_000;
/// The bars of a chart make room for the next one within this time, so those
/// of a second flow evenly.
const ROOM_NS: u64 = 1_000_000_000;
/// Between two steps of a flowing chart; a cell shows no finer ones.
const STEP: Duration = Duration::from_millis(50);

/// How a chart stands apart from the time it shows.
#[derive(Debug, Clone, Copy)]
struct Flow {
    /// When its view opened, while it rises.
    opened: Option<Duration>,
    /// The value of a full column, as a power of two.
    scale: Spring,
    /// How many steps lay beyond its right edge when it was painted last.
    before: f64,
}

/// Every chart of the scene.
#[derive(Debug, Default)]
pub(super) struct Flows {
    charts: Vec<Flow>,
    /// So far ahead of the loop's clock is the boot clock, on which readings
    /// are told.
    ahead_ns: u64,
    painted: Option<Duration>,
}

impl Flows {
    /// The boot clock said `boot_ns` a moment before `now`.
    pub(super) fn hear(&mut self, boot_ns: u64, now: Duration) {
        // What it was heard late makes it seem behind, never ahead.
        self.ahead_ns = self.ahead_ns.max(boot_ns.saturating_sub(nanos(now)));
    }

    /// Lets the charts of `scene` go on from those `before`; in a view that
    /// just opened they rise from nothing.
    pub(super) fn aim(&mut self, before: &Scene, scene: &Scene, change: &Change) {
        let charts = std::mem::take(&mut self.charts);
        let plots = scene.plots.iter().enumerate();
        self.charts.extend(plots.map(|(index, plot)| {
            let known = predecessor(&before.plots, index, |old| plot.succeeds(old));
            let known = known.filter(|_| !change.opens);
            let scale = mark(plot.scale.log2());
            let mut flow = known.map_or_else(
                || Flow {
                    opened: (change.opens && change.moves).then_some(change.now),
                    scale: Spring::fine(scale, change.settle, change.now),
                    before: 0.0,
                },
                |index| charts[index],
            );
            if change.moves {
                flow.scale.follow(scale, change.now);
            } else {
                flow.scale.settle_on(scale);
            }
            flow
        }));
    }

    /// Paints those that changed since the last frame among the still
    /// cells, all of them on a new drawing; how soon the next frame is
    /// wanted.
    pub(super) fn paint(
        &mut self,
        scene: &Scene,
        now: Duration,
        (moves, redrawn): (bool, bool),
        still: &mut Buffer,
        frame: &mut Frame,
    ) -> Need {
        let is_due = |painted: Duration| now.saturating_sub(painted) >= STEP;
        let steps = redrawn || self.painted.is_none_or(is_due);
        if steps {
            self.painted = Some(now);
        }
        let boot_ns = nanos(now).saturating_add(self.ahead_ns);
        let mut need = Need::Rest;
        for (plot, flow) in scene.plots.iter().zip(&mut self.charts) {
            let before = if moves {
                before(plot.pace, boot_ns)
            } else {
                0.0
            };
            let shifted = before.total_cmp(&flow.before).is_ne();
            let glides = flow.opened.is_some() || flow.scale.moving();
            let opened = |opened| ease_out(progress(opened, RISE, now));
            let risen = flow.opened.map_or(1.0, opened);
            flow.opened = flow.opened.filter(|_| risen < 1.0);
            let scale = flow.scale.follow(flow.scale.target(), now);
            let arrived = !flow.scale.moving();
            if redrawn || glides || steps && shifted {
                flow.before = before;
                let moment = Moment {
                    before,
                    scale: if arrived {
                        plot.scale
                    } else {
                        f64::from(scale).exp2()
                    },
                    risen,
                };
                plot.paint(still, &moment);
                frame.outdate(plot.area);
            }
            need = need.max(if flow.opened.is_some() || !arrived {
                Need::Glide
            } else if before > 0.0 || flow.before > 0.0 {
                Need::Drift
            } else {
                Need::Rest
            });
        }
        need
    }
}

/// How many steps of its series lie beyond the right edge of a chart at
/// `boot_ns`; none for a chart that stands still.
fn before(pace: Pace, boot_ns: u64) -> f64 {
    let (until_ns, step_ns) = match pace {
        Pace::Bars { came_ns: None } => return 0.0,
        Pace::Bars { came_ns: Some(ns) } => (ns + LATE_NS + ROOM_NS, ROOM_NS),
        Pace::Flowing { end_ns, step_ns } => {
            let beat_ns = step_ns * Trend::STEPS as u64;
            if beat_ns == 0 || beat_ns > LONGEST_BEAT_NS {
                return 0.0;
            }
            (end_ns + beat_ns + step_ns.max(LATE_NS), step_ns)
        }
    };
    let left_ns = until_ns.saturating_sub(boot_ns);
    let left = left_ns.to_f64_lossy() / step_ns.to_f64_lossy();
    match pace {
        Pace::Bars { .. } => left.min(1.0),
        Pace::Flowing { .. } => left,
    }
}

fn nanos(time: Duration) -> u64 {
    u64::try_from(time.as_nanos()).unwrap_or(u64::MAX)
}
