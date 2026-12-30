//! On which days the troubles of a page came: a strip for each kind of them,
//! a bar a day, today at the right end. What stopped long ago is told apart
//! from what comes every day at one look; the day of the trouble under the
//! cursor is pointed at, and a click on another one leads to what came then.

use dgxtop_core::event::folds::Fold;
use dgxtop_core::event::timeline::DAY_MS;
use dgxtop_core::event::{EventKind, EventsView};
use dgxtop_core::num::ToF64Lossy;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use super::{day_of, kind_color};
use crate::color::Rgb;
use crate::format::display_width;
use crate::modules::Show;
use crate::modules::history::TIME_KEYS;
use crate::modules::history::axis::{Tick, ticks_between};
use crate::modules::system::flow::{Flow, Part};
use crate::modules::system::strips::{BORDERS, Columns, Group, Heads, Strip};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::DayWidth;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::Chart;

/// The columns of how often it came today and on the worst day.
const TODAY: u16 = 7;
const WORST: u16 = 7;
/// Marks a day without any.
const QUIET: &str = "·";
/// How tall a strip gets here.
const TALLEST: u16 = 3;

/// What came of one kind, by its days, the earliest first.
struct Kind {
    of: EventKind,
    times: Vec<u64>,
    /// The row of the latest that came then.
    rows: Vec<Option<i64>>,
}

/// The strips of the kinds among the rows of a page.
pub(super) struct Days {
    kinds: Vec<Kind>,
    columns: Columns,
    width: DayWidth,
    /// Today, in whole days.
    today: i64,
    /// How many of them there are, today with them.
    count: usize,
}

impl Days {
    /// Those of `rows` in a panel of so many `columns`.
    pub(super) fn of(rows: &[&Fold], columns: u16, show: &Show<'_>) -> Self {
        let mut kinds: Vec<Kind> = Vec::new();
        for row in rows {
            if kinds.iter().all(|it| it.of != row.kind) {
                kinds.push(Kind {
                    of: row.kind,
                    times: Vec::new(),
                    rows: Vec::new(),
                });
            }
        }
        let names = kinds.iter().map(|it| display_width(it.of.title()));
        let heads = Columns {
            name: saturate_u16(names.max().unwrap_or(0)) + 1,
            now: TODAY,
            most: WORST,
        };
        let width = show.ui.system.day_width;
        let mut days = Self {
            kinds,
            columns: heads,
            width,
            today: day_of(show.model.now_ms, show.model.utc_offset_s),
            count: usize::from(heads.plot(columns)) * 2 / width.bars(),
        };
        days.take(rows, &show.model.events, show.model.utc_offset_s);
        days
    }

    fn take(&mut self, rows: &[&Fold], view: &EventsView, offset_s: i32) {
        for kind in &mut self.kinds {
            kind.times = vec![0; self.count];
            kind.rows = vec![None; self.count];
        }
        for row in rows {
            let events = view
                .members(row)
                .flat_map(|problem| view.events_of(problem));
            for logged in events {
                let event = &logged.event;
                let day = day_of(event.last_ms.max(event.at_ms), offset_s);
                let kind = self.kinds.iter_mut().find(|it| it.of == row.kind);
                if let Some((at, kind)) = place(self.today, day, self.count).zip(kind) {
                    kind.times[at] += u64::from(event.times);
                    kind.rows[at].get_or_insert(row.number);
                }
            }
        }
    }

    /// The rows of its panel, at least and at most.
    pub(super) fn heights(&self) -> (u16, u16) {
        let kinds = saturate_u16(self.kinds.len());
        (kinds + BORDERS, kinds * TALLEST + BORDERS)
    }

    /// Draws them, with the day of `picked_ms` pointed at.
    pub(super) fn draw(
        &self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        picked_ms: Option<i64>,
        show: &Show<'_>,
    ) {
        let theme = show.theme;
        let picked = picked_ms.and_then(|at_ms| {
            let day = day_of(at_ms, show.model.utc_offset_s);
            place(self.today, day, self.count)
        });
        let plot = self.columns.plot(area.width);
        let heads = Heads {
            columns: self.columns,
            now: "today",
            most: "most",
            ticks: &self.ticks(plot),
            pointer: picked.map(|at| self.column(at)),
            hit: |_| Hit::Details,
            ..Heads::of_the_system()
        };
        let strips = self.kinds.iter().map(|kind| self.strip(kind, theme));
        let group = Group::of(("Each day", Subject::Cpu), strips.collect());
        let group = group.map(|group| Group {
            tallest: TALLEST,
            keys: TIME_KEYS[0],
            ..group
        });
        let parts = group.map(Part::Charts).into_iter().collect();
        Flow::new(parts, area, 1).draw(canvas, &[area], 0, &heads, theme);
    }

    fn strip(&self, kind: &Kind, theme: &ThemePalette) -> Strip {
        let color = kind_color(kind.of, theme);
        let told = |times: u64| {
            let style = if times == 0 {
                theme.muted_style()
            } else {
                theme.text_style()
            };
            Span::styled(times.to_string(), style)
        };
        let wide = self.width.bars();
        let bars = kind.times.iter().flat_map(|times| {
            let level = (*times > 0).then(|| times.to_f64_lossy());
            // A blank column keeps wide days apart.
            let ends = if wide > 2 { wide - 1 } else { wide };
            (0..wide).map(move |bar| level.filter(|_| bar < ends))
        });
        let bars: Vec<Option<f64>> = bars.collect();
        let days = kind.rows.iter().enumerate();
        let hits = days.filter_map(|(at, row)| Some((at, (*row)?)));
        let hits = hits.flat_map(|(at, row)| {
            let columns = 0..saturate_u16(wide.div_ceil(2));
            columns.map(move |more| (self.column(at) + more, Hit::Event(row)))
        });
        let name = Style::new().fg(color).add_modifier(Modifier::BOLD);
        Strip {
            name: vec![Span::styled(kind.of.title(), name)],
            now: told(kind.times.last().copied().unwrap_or(0)),
            most: told(kind.times.iter().copied().max().unwrap_or(0)),
            chart: Some(
                Chart::of_bars(&bars, None, Rgb::from(color)).mark_gaps(QUIET, theme.border),
            ),
            hits: hits.collect(),
            ..Strip::default()
        }
    }

    /// The first column of the day at `at`.
    fn column(&self, at: usize) -> u16 {
        saturate_u16(at * self.width.bars() / 2)
    }

    fn ticks(&self, plot: u16) -> Vec<Tick> {
        let second = |day: i64| day * (DAY_MS / 1_000);
        let count = i64::try_from(self.count).unwrap_or(0);
        ticks_between(
            (second(self.today + 1 - count), second(self.today + 1)),
            plot,
        )
    }
}

/// Where `day` stands among the last `count` days.
fn place(today: i64, day: i64, count: usize) -> Option<usize> {
    let ago = usize::try_from(today - day).ok()?;
    count.checked_sub(ago + 1)
}
