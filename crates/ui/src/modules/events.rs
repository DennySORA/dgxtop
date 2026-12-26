//! What went wrong with the machine, on the System view (D-177): the list of
//! the events on one of its pages, and under it, or alone when opened, what
//! is known of the one under the cursor: what it means, which part the
//! traces speak for, the machine's last minutes and what the system wrote.

use dgxtop_core::event::clues::{Clue, verdict};
use dgxtop_core::event::figures::{Column as Figure, Kept, Record};
use dgxtop_core::event::{Event, EventsView, Logged};
use dgxtop_core::metric::{Metric, Unit};
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};

use super::Show;
use crate::color::Rgb;
use crate::format::{
    clean, format_local_datetime, format_local_second, format_local_short, format_value,
    truncate_to_width, wrap_words,
};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::SystemPage;
use crate::theme::ThemePalette;
use crate::widgets::{
    Chart, Column, RowCursor, Table, TableCell, Tail, Window, draw_divider, light_row, page_tails,
    say,
};

/// The keys of the list and of an opened event, the fullest first.
pub(super) const LIST_KEYS: &[&str] = &[
    "h/l/←/→ page · j/k/↑/↓ select · Enter open · t timeline · y copy",
    "h/l page · j/k select · Enter open · t timeline · y copy",
    "Enter open · t timeline · y copy",
    "t timeline",
];
pub(super) const OPENED_KEYS: &[&str] = &["Enter back · t timeline · y copy", "t timeline"];

const COLUMNS: [Column; 5] = [
    Column::left("WHEN", 11, 250),
    Column::left("WHAT", 10, 240).prefer(19),
    Column::left("OF", 8, 230).flexible(),
    Column::right("TIMES", 5, 110),
    Column::left("KEPT", 8, 100),
];
/// Below so many rows the list has them all.
const LEAST_FOR_BOTH: u16 = 11;
/// Columns before the values under a heading.
const INDENT: usize = 2;
/// The name of a figure, its lowest and highest or its last value.
const FIGURE_NAME: u16 = 22;
const FIGURE_VALUE: u16 = 24;

/// What the record shows first, the rest is in what `y` copies.
pub(super) const FIGURES: [(Metric, Kept, &str); 18] = [
    (Metric::HostPowerTotal, Kept::Highest, "power"),
    (Metric::CpuPowerPackage, Kept::Highest, "power"),
    (Metric::GpuPowerPeak, Kept::Highest, "power peak"),
    (Metric::GpuPowerJump, Kept::Highest, "power jump"),
    (Metric::GpuPowerDraw, Kept::Highest, "power"),
    (Metric::CpuUtilizationTotal, Kept::Highest, "busy"),
    (Metric::GpuUtilizationCompute, Kept::Highest, "busy"),
    (Metric::BoardVoltage, Kept::Lowest, "lowest"),
    (Metric::CpuTemperaturePackage, Kept::Highest, "temperature"),
    (Metric::SocTemperature, Kept::Highest, "temperature"),
    (Metric::GpuTemperature, Kept::Highest, "temperature"),
    (Metric::BoardTemperature, Kept::Highest, "temperature"),
    (Metric::DiskTemperature, Kept::Highest, "temperature"),
    (Metric::MemoryAvailable, Kept::Lowest, "free"),
    (Metric::GpuMemoryFbUsed, Kept::Highest, "memory"),
    (Metric::GpuClockGraphics, Kept::Highest, "clock"),
    (Metric::CpuPowerLimit, Kept::Last, "power limit"),
    (Metric::GpuPowerLimit, Kept::Last, "power limit"),
];

/// The events of `page`, the latest first; none on the machine's own.
pub(crate) fn events_of(events: &EventsView, page: SystemPage) -> Vec<&Logged> {
    let events = events.events.iter();
    let kept = events.filter(|logged| match page {
        SystemPage::Machine | SystemPage::Timeline => false,
        SystemPage::Serious => logged.kind.is_serious(),
        SystemPage::Class(class) => logged.kind.class() == class,
    });
    kept.collect()
}

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let state = &show.ui.system;
    let view = &*show.model.events;
    let events = events_of(view, state.page);
    let Some(at) = state.row_in(&events) else {
        let nothing = view.trouble.clone().unwrap_or_else(|| {
            let nothing = if view.is_ready {
                "nothing of this kind went wrong as far back as the system's journal goes"
            } else {
                "reading the system's journal"
            };
            nothing.to_owned()
        });
        say(canvas, area, &nothing, theme);
        return;
    };
    let page = Details {
        logged: events[at],
        offset_s: show.model.utc_offset_s,
        width: usize::from(area.width),
        theme,
    };
    if state.is_open {
        page.draw_pages(canvas, area, show.ui.page());
        return;
    }
    let mut rows = RowCursor::new(area);
    let details = page.rows(false);
    let needed = saturate_u16(events.len()) + 1;
    let list = if area.height < LEAST_FOR_BOTH {
        area.height
    } else {
        // What the details leave blank is the list's.
        let left = area.height.saturating_sub(saturate_u16(details.len()) + 1);
        needed.min(left.max(area.height * 2 / 5))
    };
    if let Some(list) = rows.take(list) {
        draw_list(canvas, list, (&events, at), show);
    }
    let Some(divider) = rows.next_row() else {
        return;
    };
    let hidden = details.len().saturating_sub(usize::from(rows.remaining()));
    let tails: Vec<Tail> = if hidden == 0 {
        Vec::new()
    } else {
        vec![(format!("+{hidden} lines"), "Enter open")]
    };
    draw_divider(canvas, divider, &tails, theme);
    for detail in details {
        let Some(row) = rows.next_row() else { break };
        detail.draw(canvas, row, theme);
    }
}

fn draw_list(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (events, at): (&[&Logged], usize),
    show: &Show<'_>,
) {
    let theme = show.theme;
    let table = Table::new(&COLUMNS, area.width, theme);
    let mut rows = RowCursor::new(area);
    if let Some(header) = rows.next_row() {
        table.draw_header(canvas, header, &[]);
    }
    let window = Window::around(Some(at), events.len(), usize::from(rows.remaining()));
    for (index, logged) in events.iter().enumerate().skip(window.first) {
        let Some(row) = rows.next_row() else { break };
        let cells = cells(logged, show.model.utc_offset_s, theme);
        let highlight = (index == at).then(|| theme.chosen_style());
        table.draw_row(canvas, row, &cells, highlight);
        if index == at {
            light_row(canvas, row, "event", theme);
        }
        canvas.hit(row, Hit::Event(logged.number));
    }
}

fn cells(logged: &Logged, offset_s: i32, theme: &ThemePalette) -> [TableCell; COLUMNS.len()] {
    let (kind, event) = (logged.kind, &logged.event);
    let told = told(event);
    let times = if event.times > 1 {
        event.times.to_string()
    } else {
        String::new()
    };
    [
        TableCell::new(
            format_local_short(utc_ns(event.last_ms), offset_s),
            theme.label_style(),
        ),
        TableCell::new(kind.title(), Style::new().fg(kind_color(logged, theme))),
        TableCell::new(told, theme.text_style()),
        TableCell::new(times, theme.label_style()),
        TableCell::new(kind.keep().words(), theme.muted_style()),
    ]
}

/// `sdb · it does not answer`, the subject once.
fn told(event: &Event) -> String {
    let (subject, summary) = (clean(&event.subject), clean(&event.summary));
    if summary.starts_with(&subject) {
        summary
    } else {
        format!("{subject} · {summary}")
    }
}

const fn kind_color(logged: &Logged, theme: &ThemePalette) -> Color {
    if logged.kind.is_serious() {
        theme.danger
    } else {
        theme.warning
    }
}

pub(super) const fn utc_ns(at_ms: i64) -> i64 {
    at_ms.saturating_mul(1_000_000)
}

/// One row of what is known of an event.
enum Detail {
    Text(Line<'static>),
    Bars {
        name: String,
        color: Rgb,
        /// What a full bar stands for; the highest of them where `None`.
        full: Option<f64>,
        bars: Vec<Option<f64>>,
        value: String,
    },
}

impl Detail {
    fn draw(self, canvas: &mut Canvas<'_>, row: Rect, theme: &ThemePalette) {
        match self {
            Self::Text(line) => canvas.line(row, &line),
            Self::Bars {
                name,
                color,
                full,
                bars,
                value,
            } => {
                let indent = saturate_u16(INDENT);
                let left = Rect {
                    x: row.x + indent,
                    width: FIGURE_NAME.min(row.width.saturating_sub(indent)),
                    ..row
                };
                let style = theme.gpu_style(&name, theme.label_style());
                canvas.write(left, &name, style);
                let free = row.width.saturating_sub(indent + FIGURE_NAME);
                let value_width = FIGURE_VALUE.min(free);
                let plot = Rect {
                    x: left.right(),
                    width: free - value_width,
                    ..row
                };
                if plot.width > 0 {
                    let chart = Chart::of_bars(&bars, None, color).max(full);
                    chart.draw(canvas, plot);
                }
                let right = Rect {
                    x: (plot.right() + 2).min(row.right()),
                    width: value_width.saturating_sub(2),
                    ..row
                };
                canvas.write(right, &value, theme.text_style());
            }
        }
    }
}

/// What is known of one event, in rows of a `width`.
struct Details<'a> {
    logged: &'a Logged,
    offset_s: i32,
    width: usize,
    theme: &'a ThemePalette,
}

impl Details<'_> {
    /// All of it, a page at a time.
    fn draw_pages(&self, canvas: &mut Canvas<'_>, area: Rect, page: usize) {
        let details = self.rows(true);
        let mut rows = RowCursor::new(area);
        let mut shown = usize::from(area.height).max(1);
        if details.len() > shown {
            let Some(divider) = rows.next_row() else {
                return;
            };
            shown = usize::from(rows.remaining()).max(1);
            let count = details.len().div_ceil(shown);
            let page = page.min(count - 1);
            let tails = page_tails((page, count), Vec::new(), "part");
            draw_divider(canvas, divider, &tails, self.theme);
            canvas.pages(page, count - 1 - page);
            self.draw_from(canvas, &mut rows, details, page * shown);
        } else {
            self.draw_from(canvas, &mut rows, details, 0);
        }
    }

    fn draw_from(
        &self,
        canvas: &mut Canvas<'_>,
        rows: &mut RowCursor,
        details: Vec<Detail>,
        first: usize,
    ) {
        for detail in details.into_iter().skip(first) {
            let Some(row) = rows.next_row() else { return };
            detail.draw(canvas, row, self.theme);
        }
    }

    /// What there is to tell; `whole`, with every value of the last moment.
    fn rows(&self, whole: bool) -> Vec<Detail> {
        let (theme, event) = (self.theme, &self.logged.event);
        let kind = self.logged.kind;
        let mut rows = vec![self.head()];
        self.text(&mut rows, &told(event), 0, theme.text_style());
        self.text(&mut rows, kind.meaning(), 0, theme.muted_style());
        if let Some(verdict) = verdict(&event.clues) {
            rows.push(Detail::Text(Line::from(vec![
                Span::styled("suspect  ", theme.label_style()),
                Span::styled(verdict, Style::new().fg(theme.warning)),
            ])));
        }
        for clue in &event.clues {
            self.text(&mut rows, &clue_text(clue), INDENT, theme.text_style());
        }
        if let Some(record) = &event.record {
            self.record(&mut rows, record);
        }
        if !event.lines.is_empty() {
            self.heading(&mut rows, "what the system wrote");
        }
        for line in &event.lines {
            self.text(&mut rows, &clean(line), INDENT, theme.text_style());
        }
        if let Some(record) = event.record.as_ref().filter(|_| whole) {
            if !record.everything.is_empty() {
                self.heading(&mut rows, "every value at the end");
            }
            for (name, value) in &record.everything {
                let told = format!("{} {value}", clean(name));
                self.text(&mut rows, &told, INDENT, theme.muted_style());
            }
        }
        rows
    }

    /// `sudden stop · 2026-12-26 12:30:21 – 12:31:08 · 3 times · kept 90 days`
    fn head(&self) -> Detail {
        let (theme, event) = (self.theme, &self.logged.event);
        let kind = self.logged.kind;
        let at = format_local_datetime(utc_ns(event.at_ms), self.offset_s);
        let mut told = format!("  #{number}  {at}", number = self.logged.number);
        if event.last_ms != event.at_ms {
            let day = |ms: i64| (ms + i64::from(self.offset_s) * 1_000).div_euclid(86_400_000);
            let last = utc_ns(event.last_ms);
            let last = if day(event.last_ms) == day(event.at_ms) {
                format_local_second(last, self.offset_s)
            } else {
                format_local_datetime(last, self.offset_s)
            };
            told = format!("{told} – {last}");
        }
        if event.times > 1 {
            told = format!("{told}  {} times", event.times);
        }
        let color = kind_color(self.logged, theme);
        Detail::Text(Line::from(vec![
            Span::styled(kind.title(), Style::new().fg(color)),
            Span::styled(told, theme.text_style()),
            Span::styled(
                format!("  kept {}", kind.keep().words()),
                theme.muted_style(),
            ),
        ]))
    }

    fn heading(&self, rows: &mut Vec<Detail>, text: &str) {
        let heading = Span::styled(text.to_owned(), self.theme.label_style());
        rows.push(Detail::Text(Line::from(heading)));
    }

    fn text(&self, rows: &mut Vec<Detail>, text: &str, indent: usize, style: Style) {
        let before = " ".repeat(indent);
        for line in wrap_words(text, self.width.saturating_sub(indent)) {
            let line = Span::styled(format!("{before}{line}"), style);
            rows.push(Detail::Text(Line::from(line)));
        }
    }

    /// The machine's last minutes, a row for each figure, and who worked.
    fn record(&self, rows: &mut Vec<Detail>, record: &Record) {
        let (Some((first_ms, _)), Some((last_ms, _))) = (record.rows.first(), record.rows.last())
        else {
            return;
        };
        let clock = |ms: i64| format_local_second(utc_ns(ms), self.offset_s);
        let title = format!(
            "the machine from {} to {}",
            clock(*first_ms),
            clock(*last_ms)
        );
        self.heading(rows, &title);
        let room = self
            .width
            .saturating_sub(INDENT + usize::from(FIGURE_NAME + FIGURE_VALUE));
        for (metric, kept, words) in FIGURES {
            let of_metric = record
                .series(metric)
                .filter(|(column, _)| column.kept == kept);
            for (column, values) in of_metric {
                rows.extend(self.figure((column, words), &values, room * 2));
            }
        }
        if !record.programs.is_empty() {
            self.heading(rows, "the busiest programs at the end");
        }
        for program in &record.programs {
            self.text(rows, &clean(program), INDENT, self.theme.text_style());
        }
    }

    fn figure(
        &self,
        (column, words): (&Figure, &str),
        values: &[(i64, f64)],
        bars: usize,
    ) -> Option<Detail> {
        let (_, last) = values.last()?;
        let figures = values.iter().map(|(_, value)| *value);
        let (word, most) = match column.kept {
            Kept::Last => ("last", *last),
            Kept::Lowest => ("lowest", figures.reduce(f64::min)?),
            Kept::Highest => ("highest", figures.reduce(f64::max)?),
        };
        let unit = column.metric.unit();
        let name = format!("{} {words}", clean(&column.part));
        let full = match unit {
            Unit::Percent => Some(100.0),
            // A rail that holds is a full bar less the headroom.
            Unit::Volts => Some(most.max(*last) * 1.1),
            _ => None,
        };
        let theme = self.theme;
        let color = theme.gpu_label_color(&column.part).unwrap_or(theme.primary);
        Some(Detail::Bars {
            name: truncate_to_width(&name, usize::from(FIGURE_NAME) - 1),
            color: Rgb::from(color),
            full,
            bars: even(values, bars, column.kept),
            value: format!("{word} {}", format_value(most, unit)),
        })
    }
}

/// `it was hot → cooling, not software`
fn clue_text(clue: &Clue) -> String {
    let parts = |speaks_for: bool| {
        let parts = clue.weighs.iter();
        let parts = parts.filter(|(_, weight)| (*weight > 0) == speaks_for);
        let words: Vec<_> = parts.map(|(part, _)| part.words()).collect();
        words.join(", ")
    };
    let (likely, unlikely) = (parts(true), parts(false));
    let mut told = clean(&clue.seen);
    if !likely.is_empty() {
        told = format!("{told} → {likely}");
    }
    if !unlikely.is_empty() {
        told = format!("{told} → less the {unlikely}");
    }
    told
}

/// `values`, each of the time since the one before it, in `count` steps of
/// the same length: moments come faster while the machine works hard.
fn even(values: &[(i64, f64)], count: usize, kept: Kept) -> Vec<Option<f64>> {
    let (Some((first, _)), Some((last, _))) = (values.first(), values.last()) else {
        return Vec::new();
    };
    // One value has no length.
    let steps = i64::try_from(count.min(values.len() * 8))
        .unwrap_or(1)
        .max(1);
    let edge = |step: i64| first + (last - first) * step / steps;
    let bars = (0..steps).map(|step| {
        let (from, to) = (edge(step), edge(step + 1));
        let after = values.partition_point(|(at, _)| *at <= from);
        let until = values.partition_point(|(at, _)| *at < to);
        let of_step = values.get(after.min(until)..=until.min(values.len() - 1))?;
        let of_step = of_step.iter().map(|(_, value)| *value);
        of_step.reduce(match kept {
            Kept::Last => |_, next| next,
            Kept::Lowest => f64::min,
            Kept::Highest => f64::max,
        })
    });
    bars.collect()
}

/// `Hardware 3`
pub(super) fn page_name(page: SystemPage, events: &EventsView) -> String {
    let title = match page {
        SystemPage::Machine => return "Machine".to_owned(),
        SystemPage::Timeline => return "Timeline".to_owned(),
        SystemPage::Serious => "Serious",
        SystemPage::Class(class) => class.title(),
    };
    match events_of(events, page).len() {
        0 => title.to_owned(),
        count => format!("{title} {count}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Hit;
    use dgxtop_core::view::ViewModel;

    use crate::stage::Screen;
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, on};
    use crate::views::Tab;

    fn screen(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Screen {
        drawn(model, ui, size, crate::modules::system::draw)
    }

    #[test]
    fn moments_of_any_length_become_even_steps() {
        let values = [(0, 1.0), (10, 5.0), (12, 9.0), (20, 2.0)];
        let bars = even(&values, 10, Kept::Highest);
        assert_eq!(bars.len(), 10);
        assert_eq!(bars[0], Some(5.0), "of the time before the moment");
        assert_eq!(bars[5], Some(9.0));
        assert_eq!(bars[9], Some(2.0));
        assert_eq!(even(&[(7, 3.0)], 4, Kept::Last), [Some(3.0); 4]);
        assert_eq!(even(&[], 4, Kept::Last), []);
    }

    /// Small or large, the suspect of a sudden stop is in sight, and all of
    /// it once it is opened.
    #[test]
    fn a_sudden_stop_names_its_suspect_at_every_size() {
        for size in [(68, 24), (136, 38), (213, 41)] {
            let (model, mut ui) = on(Tab::System);
            ui.system.page = SystemPage::Serious;
            let text = screen(&model, &ui, size).text();
            assert!(text.contains("suspect  power supply"), "{size:?}\n{text}");
            assert!(text.contains("sudden stop"), "{text}");
            ui.system.is_open = true;
            let text = screen(&model, &ui, size).text();
            assert!(text.contains("suspect  power supply"), "{size:?}\n{text}");
        }
        let (model, mut ui) = on(Tab::System);
        ui.system.page = SystemPage::Serious;
        ui.system.is_open = true;
        let text = screen(&model, &ui, (213, 60)).text();
        assert!(text.contains("GPU 0 power peak"), "{text}");
        assert!(text.contains("+12 V lowest"), "{text}");
        assert!(text.contains("python 4242"), "{text}");
    }

    #[test]
    fn each_page_holds_its_own_events() {
        let (model, mut ui) = on(Tab::System);
        for page in SystemPage::ALL {
            ui.system.page = page;
            let screen = screen(&model, &ui, (160, 40));
            let hits = screen.scene.hits.iter();
            let rows = hits.filter(|(_, hit)| matches!(hit, Hit::Event(_)));
            assert_eq!(rows.count(), events_of(&model.events, page).len());
        }
    }
}
