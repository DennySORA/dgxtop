//! What the recorder kept (D-187): the last day, or the hours around a
//! trouble, every figure on one clock and under the title of what it is of.
//! Readings stay in their place on that clock, including across long
//! outages. Beside them stands what the cursor is on, who worked then, and
//! how much is recorded at all.

use std::cmp::Reverse;

use dgxtop_core::event::figures::{Kept, Record};
use dgxtop_core::event::folds::Urgency;
use dgxtop_core::event::problems::Problem;
use dgxtop_core::event::timeline::{DAY_MS, GAP_MS, HOUR_MS, Playback, Window};
use dgxtop_core::event::{EventClass, Logged};
use dgxtop_core::metric::Metric;
use dgxtop_core::view::{system_plot_columns, system_side_columns};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use super::events::{subject_of, titles_width, utc_ns};
use super::facts::{Fact, Facts};
use super::flow::{Flow, Part, draw_panes};
use super::programs;
use super::recorded::{Recorded, Shown, combine};
use super::sections::Section;
use super::snapshot;
use super::strips::Heads;
use super::time_row::{draw_times, write_end};
use crate::format::{
    clean, counted, format_bytes, format_local_clock, format_local_date, format_local_datetime,
    format_local_second, format_local_short, format_span,
};
use crate::modules::Show;
use crate::modules::history::TIME_KEYS;
use crate::modules::history::axis::ticks_between;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::state::{Replay, SPANS};
use crate::theme::Subject;
use crate::widgets::{ARROWS_TURN, Choice, RowCursor, Tail, draw_empty_panel, page_tails};

/// The key that shows all there is, and those of the cursor, the fullest
/// first.
const FIT_KEY: &str = "a fit";
const CURSOR_KEYS: &[&str] = &[
    ",/. move · Enter snapshot · r reset · Esc back",
    ",/. move · Enter snapshot",
    ",/. move",
];
const SNAPSHOT_KEY: &str = "Enter back";
/// The width a column of a full snapshot needs at least.
const SNAPSHOT_WIDTH: u16 = 66;
/// Within so long the seconds of a time tell.
const SECONDS_TELL_MS: i64 = 600_000;
/// Numbers that stand for something else: a chart of them says nothing, and
/// whoever can read them finds them in a snapshot.
const CODES: [Metric; 2] = [Metric::GpuThrottleReasons, Metric::GpuPerformanceState];

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) -> Vec<Tail> {
    let replay = &show.ui.replay;
    let mut rows = RowCursor::new(area);
    if let Some(row) = rows.next_row() {
        draw_spans(canvas, row, show);
    }
    let Some(body) = rows.rest() else {
        return Vec::new();
    };
    let loaded = replay.loaded.as_deref();
    let nothing = match loaded {
        _ if replay.unavailable => "the timeline needs an active recorder on disk".to_owned(),
        None => "reading the timeline…".to_owned(),
        Some(Playback {
            trouble: Some(why), ..
        }) => clean(why),
        Some(Playback { record: None, .. }) => {
            "nothing was recorded in this time: it stays empty while the machine or dgxtop is off"
                .to_owned()
        }
        Some(_) => String::new(),
    };
    let known = loaded.and_then(|playback| Some((playback, playback.record.as_ref()?)));
    let Some((playback, record)) = known.filter(|_| nothing.is_empty()) else {
        draw_empty_panel(canvas, body, "Timeline", &nothing, show.theme);
        return Vec::new();
    };
    if replay.inspecting() {
        return draw_snapshot(canvas, body, (record, playback.full_ms), show);
    }
    let window = playback.window;
    let offset = i64::from(show.model.utc_offset_s);
    let local = |at_ms: i64| at_ms.div_euclid(1_000) + offset;
    let plot = system_plot_columns(area.width);
    let cursor = replay.selected().and_then(|at| record.rows.get(at));
    let cursor = cursor.map_or_else(|| replay.cursor(), |(at_ms, _)| *at_ms);
    let ticks = ticks_between((local(window.from_ms), local(window.to_ms)), plot);
    let column = |at_ms| saturate_u16(position(window, at_ms, usize::from(plot)));
    let troubles = troubles(window, show);
    let marks = troubles
        .iter()
        .rev()
        .filter(|it| it.urgency() == Urgency::Grave);
    let marks: Vec<(u16, Color)> = marks
        .map(|it| (column(it.first_ms), show.theme.danger))
        .collect();
    let heads = Heads {
        now: "cursor",
        most: "reached",
        ticks: &ticks,
        marks: &marks,
        pointer: Some(column(cursor)),
        hit: Hit::Timeline,
        ..Heads::of_the_system()
    };
    let at = replay.selected();
    let value = |index: usize| record.rows.get(at?)?.1.get(index).copied().flatten();
    let shown = Shown {
        bars: &|index| bars(record, index, window, 2 * usize::from(plot)),
        now: &|index| value(index).map(f64::from),
    };
    let recorded = Recorded::of(record, |metric| !CODES.contains(&metric), shown, show.theme);
    let side = system_side_columns(area.width);
    let side = if side == 0 { area.width } else { side };
    let words = [
        moment(playback, cursor, show).map(Part::Facts),
        busiest(playback, record, side, show).map(Part::Words),
        happened(&troubles, window, side, show).map(Part::Words),
        recorded.held().map(Part::Facts),
    ];
    let words = words.into_iter().flatten().collect();
    draw_panes(canvas, body, (recorded.groups(), words), &heads, show)
}

/// One trouble in the time shown.
struct Trouble<'a> {
    problem: &'a Problem,
    /// Its first and last time in it, and how often it came.
    first_ms: i64,
    last_ms: i64,
    times: u64,
}

impl Trouble<'_> {
    /// Where it stands on the clock: at its end, or what came once at its
    /// beginning.
    const fn at_ms(&self) -> i64 {
        if self.times > 1 {
            self.last_ms
        } else {
            self.first_ms
        }
    }

    const fn urgency(&self) -> Urgency {
        if self.problem.kind.is_serious() {
            Urgency::Grave
        } else {
            Urgency::Recent
        }
    }
}

/// What went wrong in `window`: what the machine did first, then what
/// programs did, of both the latest first.
fn troubles<'a>(window: Window, show: &Show<'a>) -> Vec<Trouble<'a>> {
    let view = &*show.model.events;
    let within = |logged: &&Logged| {
        let event = &logged.event;
        event.last_ms.max(event.at_ms) >= window.from_ms && event.at_ms <= window.to_ms
    };
    let found = view.problems.iter().filter_map(|problem| {
        let mut events = view.events_of(problem).filter(within).peekable();
        events.peek()?;
        let nothing = Trouble {
            problem,
            first_ms: i64::MAX,
            last_ms: i64::MIN,
            times: 0,
        };
        Some(events.fold(nothing, |found, Logged { event, .. }| Trouble {
            first_ms: found.first_ms.min(event.at_ms).max(window.from_ms),
            last_ms: found.last_ms.max(event.last_ms).min(window.to_ms),
            times: found.times + u64::from(event.times),
            ..found
        }))
    });
    let mut found: Vec<Trouble<'_>> = found.collect();
    found.sort_by_key(|it| (is_of_a_program(it), Reverse(it.at_ms())));
    found
}

fn is_of_a_program(trouble: &Trouble<'_>) -> bool {
    trouble.problem.kind.class() == EventClass::Programs
}

/// `● 12-29 20:37  sudden stop`, each where it is on the clock: a click
/// leads the cursor there.
fn happened(
    troubles: &[Trouble<'_>],
    window: Window,
    columns: u16,
    show: &Show<'_>,
) -> Option<Section> {
    let (theme, offset) = (show.theme, show.model.utc_offset_s);
    let title = Style::new().fg(theme.warning).add_modifier(Modifier::BOLD);
    let mut section = Section::new(vec![Span::styled("In this time", title)], columns);
    let day = |at_ms| format_local_date(utc_ns(at_ms), offset);
    // The date tells something only where there are two of them.
    let is_one_day = troubles
        .iter()
        .all(|it| day(it.at_ms()) == day(window.to_ms));
    let is_short = window.to_ms.saturating_sub(window.from_ms) <= HOUR_MS;
    // The names stand under each other in each of the two parts.
    let titles = |of_programs: bool| {
        let part = troubles.iter();
        let part = part.filter(|it| is_of_a_program(it) == of_programs);
        titles_width(part.map(|it| (it.problem.kind, it.problem.subject.as_str())))
    };
    let (of_the_machine, of_programs) = (titles(false), titles(true));
    for (at, trouble) in troubles.iter().enumerate() {
        let Problem { kind, subject, .. } = trouble.problem;
        // What programs did begins anew with the latest.
        let is_first_of_a_program = is_of_a_program(trouble)
            && at
                .checked_sub(1)
                .and_then(|before| troubles.get(before))
                .is_some_and(|before| !is_of_a_program(before));
        if is_first_of_a_program {
            section.under(Vec::new());
        }
        let color = super::urgency_color(trouble.urgency(), theme);
        let time = utc_ns(trouble.at_ms());
        let time = if is_short {
            format_local_second(time, offset)
        } else if is_one_day {
            format_local_clock(time, offset)
        } else {
            format_local_short(time, offset)
        };
        let mut row = vec![
            Span::styled("● ", Style::new().fg(color)),
            Span::styled(time, theme.label_style()),
            Span::styled(
                format!("  {}", kind.title()),
                Style::new().fg(color).add_modifier(Modifier::BOLD),
            ),
        ];
        let titles = if is_of_a_program(trouble) {
            of_programs
        } else {
            of_the_machine
        };
        row.extend(subject_of(*kind, subject, titles, theme));
        let often = Style::new().fg(theme.warning).add_modifier(Modifier::BOLD);
        let times = (trouble.times > 1).then(|| format!("×{}", trouble.times));
        let times = times.map(|times| Span::styled(times, often));
        section.link(
            row,
            times.into_iter().collect(),
            Hit::Moment(trouble.at_ms()),
        );
    }
    (!section.is_empty()).then_some(section)
}

/// ` 30s  2m  10m  1h  6h  12h  24h`, the one shown lit, and at the right
/// what time that is.
fn draw_spans(canvas: &mut Canvas<'_>, row: Rect, show: &Show<'_>) {
    let (theme, replay) = (show.theme, &show.ui.replay);
    let window = replay.charted();
    let span = window.to_ms.saturating_sub(window.from_ms);
    let spans = SPANS.map(|choice| Choice {
        text: format_span(choice.unsigned_abs() / 1_000),
        chosen: choice == span,
        color: None,
        badge: None,
        hit: Hit::Span(choice),
    });
    let keys = time_keys(replay);
    let rest = draw_times(canvas, row, (spans.to_vec(), &keys), theme);
    let notes = if replay.inspecting() {
        snapshot_notes(replay, show)
    } else {
        notes(replay, window, show)
    };
    let both = notes
        .iter()
        .flat_map(|note| keys.iter().map(move |keys| (Some(note), keys)));
    let mut fitting = both.chain(keys.iter().map(|keys| (None, keys)));
    fitting.find(|(note, keys)| write_end(canvas, rest, (*note, keys), theme));
}

/// The keys that move the time shown, to where there is more of it, the
/// fullest first. A snapshot is of one moment.
fn time_keys(replay: &Replay) -> Vec<String> {
    if replay.inspecting() {
        return vec![SNAPSHOT_KEY.to_owned()];
    }
    let along = match replay.has_beside() {
        (true, true) => "[/] earlier/later · ",
        (true, false) => "[ earlier · ",
        (false, true) => "] later · ",
        (false, false) => "",
    };
    let [fullest, shortest] = TIME_KEYS;
    vec![
        format!("{along}{FIT_KEY} · {fullest}"),
        format!("{along}{fullest}"),
        fullest.to_owned(),
        shortest.to_owned(),
    ]
}

/// `full snapshot · 2026-12-29 20:37:31`, the fullest first.
fn snapshot_notes(replay: &Replay, show: &Show<'_>) -> Vec<(String, Color)> {
    let taken = replay.loaded.as_ref().and_then(|it| it.full_ms);
    let notes = taken.map_or_default(|at_ms| {
        let (time, offset) = (utc_ns(at_ms), show.model.utc_offset_s);
        let second = format_local_second(time, offset);
        [
            format!("full snapshot · {}", format_local_datetime(time, offset)),
            format!("snapshot · {second}"),
            second,
        ]
    });
    let notes = notes.into_iter();
    notes.map(|note| (note, show.theme.accent)).collect()
}

/// `#11246 sudden stop · 12-29 14:37 – 02:38`, the fullest first.
fn notes(replay: &Replay, window: Window, show: &Show<'_>) -> Vec<(String, Color)> {
    let offset = show.model.utc_offset_s;
    let span = window.to_ms.saturating_sub(window.from_ms);
    let time = |at_ms| {
        if span <= SECONDS_TELL_MS {
            format_local_second(utc_ns(at_ms), offset)
        } else {
            format_local_short(utc_ns(at_ms), offset)
        }
    };
    let range = format!("{} – {}", time(window.from_ms), time(window.to_ms));
    let is_the_day = replay.incident.is_none() && span == DAY_MS;
    let color = if is_the_day {
        show.theme.text_dim
    } else {
        show.theme.warning
    };
    let incident = replay.incident.map(|incident| {
        let is_open = incident.window.to_ms > replay.now_ms;
        let open = if is_open { " · still recording" } else { "" };
        let what = format!("#{} {}", incident.number, incident.kind);
        [
            format!("{what} · {range}{open}"),
            format!("{what} · {range}"),
        ]
    });
    let notes = incident.into_iter().flatten().chain([range]);
    notes.map(|note| (note, color)).collect()
}

/// What the cursor is on, and how much is recorded of the time shown.
fn moment(playback: &Playback, cursor_ms: i64, show: &Show<'_>) -> Option<Facts> {
    let (theme, offset) = (show.theme, show.model.utc_offset_s);
    let kind = if show.ui.replay.selected().is_none() {
        "nothing recorded there"
    } else if playback.window.bucket_ms() > 1 {
        "end of its interval"
    } else {
        "one reading"
    };
    let cursor = [
        Span::styled(
            format_local_datetime(utc_ns(cursor_ms), offset),
            Style::new().fg(theme.accent),
        ),
        theme.aside(format!(" · {kind}")),
    ];
    let short = |at_ms| format_local_short(utc_ns(at_ms), offset);
    let recorded = playback.first_ms.zip(playback.last_ms);
    let recorded = recorded.map(|(first, last)| {
        let range = theme.value(format!("{} – {}", short(first), short(last)));
        Fact::new("recorded", vec![range])
    });
    let gaps = match playback.gaps {
        0 => theme.aside(" · without a gap"),
        gaps => Span::styled(
            format!(" · {}", counted(gaps, "gap")),
            Style::new().fg(theme.warning),
        ),
    };
    let samples = vec![theme.value(playback.count.to_string()), gaps];
    let file = playback.usage.map(|usage| {
        let mut file = vec![theme.value(format_bytes(usage.file_bytes))];
        if let Some(size) = usage.day_bytes {
            file.push(theme.aside(format!(" · about {} a day", format_bytes(size))));
        }
        Fact::new("events file", file)
    });
    let facts = [
        Some(Fact::new("cursor", cursor.into())),
        recorded,
        Some(Fact::new("samples", samples)),
        file,
    ];
    let title = ("At the cursor", Subject::Driver);
    Facts::of(title, facts, theme).map(|panel| panel.keys(CURSOR_KEYS))
}

/// Who worked at the last full reading of the time shown.
fn busiest(playback: &Playback, record: &Record, columns: u16, show: &Show<'_>) -> Option<Section> {
    let theme = show.theme;
    let mut title = vec![Span::styled(
        "Busiest programs",
        theme.subject_title(Subject::Software),
    )];
    if let Some(at_ms) = playback.full_ms {
        let time = format_local_short(utc_ns(at_ms), show.model.utc_offset_s);
        title.push(theme.aside(format!(" · {time}")));
    }
    let mut section = Section::new(title, columns);
    programs::tell(&mut section, &record.programs, theme);
    (!section.is_empty()).then_some(section)
}

/// Everything the last full reading before the cursor holds, over the whole
/// page.
fn draw_snapshot(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (record, full_ms): (&Record, Option<i64>),
    show: &Show<'_>,
) -> Vec<Tail> {
    let theme = show.theme;
    if full_ms.is_none() {
        let why = "no full reading in the ten minutes before the cursor";
        draw_empty_panel(canvas, area, "Full snapshot", why, theme);
        return Vec::new();
    }
    let laid_out = |beside: u16| {
        let width = area.width / beside;
        let places = (0..beside).map(|column| {
            let x = area.x + column * width;
            let is_last = column + 1 == beside;
            let width = if is_last { area.right() - x } else { width };
            Rect { x, width, ..area }
        });
        let parts = snapshot::parts(record, width, theme);
        let flow = Flow::new(parts, Rect { width, ..area }, usize::from(beside));
        (places.collect::<Vec<Rect>>(), flow)
    };
    let widest = (area.width / SNAPSHOT_WIDTH).max(1);
    let mut fewer = (2..=widest).rev().map(laid_out);
    let filled = fewer.find(|(_, flow)| flow.fills_a_page());
    let (places, flow) = filled.unwrap_or_else(|| laid_out(1));
    let count = flow.pages().max(1);
    let page = show.ui.page().min(count - 1);
    canvas.pages(page, count - 1 - page);
    flow.draw(canvas, &places, page, &Heads::of_the_system(), theme);
    page_tails((page, count), Vec::new(), "part", ARROWS_TURN)
}

/// The bars of the column at `index`. Each reading describes the interval
/// from the previous one. Over a missing interval only mark the reading
/// itself. Empty cells remain empty, including on either side of the
/// captured samples.
fn bars(record: &Record, index: usize, window: Window, count: usize) -> Vec<Option<f64>> {
    let kept = record.columns.get(index).map_or(Kept::Last, |it| it.kept);
    let mut bars = vec![None; count];
    let max_step = window.bucket_ms().saturating_add(GAP_MS);
    let mut previous = None;
    for (time, values) in &record.rows {
        let at = position(window, *time, count);
        let last = previous.replace(*time);
        let Some(value) = values.get(index).copied().flatten() else {
            continue;
        };
        let from = last
            .filter(|before| time.saturating_sub(*before) <= max_step)
            .map_or(at, |before| {
                position(window, before, count).saturating_add(1).min(at)
            });
        for bar in &mut bars[from..=at] {
            let value = f64::from(value);
            *bar = Some(bar.map_or(value, |prior| combine(prior, value, kept)));
        }
    }
    bars
}

/// The place of the time `at` among `count` even parts of `window`.
pub(super) fn position(window: Window, at: i64, count: usize) -> usize {
    let span = window.to_ms.saturating_sub(window.from_ms).max(1);
    let n = i64::try_from(count).unwrap_or(i64::MAX);
    let elapsed = at.saturating_sub(window.from_ms).clamp(0, span);
    usize::try_from(elapsed.saturating_mul(n) / span)
        .unwrap_or(0)
        .min(count.saturating_sub(1))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::event::Event;
    use dgxtop_core::event::figures::Column;
    use dgxtop_core::view::ViewModel;

    use super::*;
    use crate::stage::Screen;
    use crate::state::{SystemPage, UiState};
    use crate::test_fixtures::{EVENTS_MS, Recorder, drawn, every_page, on, playback};
    use crate::theme::ThemePalette;
    use crate::views::Tab;

    const PANE: (u16, u16) = (136, 38);

    fn page(playback: Option<Playback>) -> (ViewModel, UiState) {
        let (model, mut ui) = on(Tab::System);
        ui.system.page = SystemPage::Timeline;
        ui.replay.now_ms = EVENTS_MS + HOUR_MS;
        ui.replay.loaded = playback.map(Arc::new);
        (model, ui)
    }

    fn screen(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Screen {
        drawn(model, ui, size, crate::modules::system::draw)
    }

    /// A record of one figure of the CPU at these times.
    fn record(metric: Metric, values: &[(i64, Option<f32>)]) -> Record {
        let column = Column {
            part: "CPU".to_owned(),
            metric,
            kept: Kept::Highest,
        };
        let rows = values.iter().map(|(at, value)| (*at, vec![*value]));
        Record {
            columns: vec![column],
            rows: rows.collect(),
            ..Record::default()
        }
    }

    /// Each figure stands under the title of what it is of, with its value
    /// at the cursor and what it reached.
    #[test]
    fn the_figures_are_told_apart_by_what_they_are_of() {
        let (model, ui) = page(Some(playback(60_000)));
        let shown = screen(&model, &ui, PANE);
        let row = |text: &str| {
            let row = shown.row_of(text);
            row.unwrap_or_else(|| panic!("{text}\n{}", shown.text()))
        };
        let [power, voltage, load] = ["Power ─", "Voltage ─", "Load ─"].map(row);
        assert!((power..voltage).contains(&row("machine power")));
        assert!((power..voltage).contains(&row("GPU 0 power peak")));
        assert!((voltage..load).contains(&row("+12 V")));
        assert!(load < row("CPU busy"));
        assert!(shown.contains("+5 V  5.000 V"), "{}", shown.text());
        let head = shown.row(power);
        assert!(
            head.contains(" cursor ") && head.contains(" reached "),
            "{head}"
        );
        assert!(head.contains('▼'), "{head}");
    }

    /// What went wrong in the time shown is marked on its clock, and each of
    /// it leads there; what is in no window is not told.
    #[test]
    fn troubles_of_the_time_are_marked_and_listed() {
        let theme = ThemePalette::dark();
        let (model, ui) = page(Some(playback(60_000)));
        let shown = screen(&model, &ui, PANE);
        let head = shown.row_of("Power ─").unwrap();
        let mark = (0..PANE.0).find(|x| shown[(*x, head)].symbol() == MARK_OF_A_STOP);
        assert_eq!(shown[(mark.unwrap(), head)].fg, theme.danger);
        assert!(shown.contains("In this time"), "{}", shown.text());
        let moment = shown.area_of(&Hit::Moment(EVENTS_MS)).unwrap();
        assert!(shown.row(moment.y).contains("sudden stop"));
        assert!(!shown.contains("standstill"), "{}", shown.text());
    }

    const MARK_OF_A_STOP: &str = "●";

    /// The names of what programs did are read down one column, whatever the
    /// titles of the machine's own troubles need.
    #[test]
    fn the_names_stand_under_each_other() {
        use dgxtop_core::event::{EventKind, EventsView};
        let logged = |number, kind, subject: &str| Logged {
            number,
            kind,
            event: Event::new(EVENTS_MS - number * 1_000, subject, "it went wrong"),
        };
        let events = vec![
            logged(1, EventKind::ServiceFailure, "backup.service"),
            logged(2, EventKind::ProgramCrash, "blender"),
            logged(3, EventKind::PowerLimit, "GPU 0"),
        ];
        let (mut model, ui) = page(Some(playback(60_000)));
        model.events = Arc::new(EventsView::new(events, None, true));
        let shown = screen(&model, &ui, PANE);
        for text in ["service failed  backup ", "program crash   blender "] {
            assert!(shown.contains(text), "{text}\n{}", shown.text());
        }
    }

    /// What the machine did stands apart from what programs did, and where
    /// there is only one of the two nothing stands apart.
    #[test]
    fn the_machine_and_its_programs_stand_apart() {
        use dgxtop_core::event::{EventKind, EventsView};
        let logged = |number, kind| Logged {
            number,
            kind,
            event: Event::new(1_000 * number, format!("part{number}"), "it went wrong"),
        };
        let machine = [
            logged(1, EventKind::DriveError),
            logged(2, EventKind::SuddenStop),
        ];
        let programs = [
            logged(3, EventKind::ServiceFailure),
            logged(4, EventKind::ProgramCrash),
        ];
        let rows = |events: &[Logged]| {
            let (mut model, ui) = on(Tab::System);
            let mut events = events.to_vec();
            events.reverse();
            model.events = Arc::new(EventsView::new(events, None, true));
            let show = Show {
                model: &model,
                ui: &ui,
                theme: ThemePalette::dark(),
            };
            let window = Window {
                from_ms: 0,
                to_ms: 10_000,
            };
            let section = happened(&troubles(window, &show), window, 60, &show);
            section.map(|section| section.least())
        };
        // Two borders, a row for each and one between them.
        assert_eq!(rows(&[machine.clone(), programs.clone()].concat()), Some(7));
        assert_eq!(rows(&machine), Some(4));
        assert_eq!(rows(&programs), Some(4));
        assert_eq!(rows(&[]), None);
    }

    /// A reading fills the time since the one before it, but no time in
    /// which nothing was read.
    #[test]
    fn a_gap_stays_a_gap() {
        let at = |second: i64| second * 1_000;
        let values = [
            (at(0), Some(1.0)),
            (at(5), Some(2.0)),
            (at(40), Some(3.0)),
            (at(45), None),
        ];
        let record = record(Metric::CpuUtilizationTotal, &values);
        let window = Window {
            from_ms: 0,
            to_ms: at(50),
        };
        let bars = bars(&record, 0, window, 10);
        let nothing = None;
        assert_eq!(bars[..2], [Some(1.0), Some(2.0)]);
        assert_eq!(bars[2..8], [nothing; 6], "{bars:?}");
        assert_eq!(bars[8..], [Some(3.0), nothing]);
    }

    /// Before it is read, without a recorder and where nothing was recorded
    /// the page says which of these it is.
    #[test]
    fn a_time_without_a_record_says_why() {
        let nothing = Playback {
            record: None,
            ..playback(0)
        };
        let broken = Playback {
            trouble: Some("the events file is locked".to_owned()),
            ..playback(0)
        };
        for (loaded, why) in [
            (None, "reading the timeline"),
            (Some(nothing), "nothing was recorded in this time"),
            (Some(broken), "the events file is locked"),
        ] {
            let (model, ui) = page(loaded);
            let shown = screen(&model, &ui, PANE);
            assert!(shown.contains(why), "{why}\n{}", shown.text());
        }
        let (model, mut ui) = page(None);
        ui.replay.unavailable = true;
        let shown = screen(&model, &ui, PANE);
        assert!(
            shown.contains("needs an active recorder"),
            "{}",
            shown.text()
        );
    }

    /// Every size shows the whole of it, a full snapshot too.
    #[test]
    fn every_size_shows_the_time_and_a_snapshot() {
        for size in [(60, 20), (88, 28), PANE, (213, 41)] {
            let (model, mut ui) = page(Some(playback(60_000)));
            let told = every_page(&model, &ui, size);
            for text in ["GPU 0 power jump", "2 gaps", "156 MiB", "python  4242"] {
                assert!(told.contains(text), "{text} at {size:?}\n{told}");
            }
            ui.replay.inspect();
            assert!(ui.replay.poll(&Recorder, std::time::Duration::ZERO));
            let shown = screen(&model, &ui, size);
            let text = shown.text();
            let taken = playback(0).full_ms.unwrap();
            let taken = format_local_second(utc_ns(taken), 0);
            assert!(text.contains(&format!("{taken}  Enter back")), "{text}");
            let told = every_page(&model, &ui, size);
            assert!(told.contains("value 39  1.5"), "{told}");
        }
    }

    /// What is little stands in fewer and wider columns: none is left empty
    /// beside it.
    #[test]
    fn a_short_snapshot_reaches_from_side_to_side() {
        let (model, mut ui) = page(None);
        ui.replay.inspect();
        for programs in [0, 3] {
            let mut short = playback(0);
            let record = short.record.as_mut().unwrap();
            record.everything.retain(|name, _| name == "value 7");
            record.programs.truncate(programs);
            ui.replay.loaded = Some(Arc::new(short));
            let shown = screen(&model, &ui, (213, 41));
            assert!(shown.contains("value 7"), "{}", shown.text());
            for x in [0, 212] {
                assert_eq!(shown[(x, 9)].symbol(), "│", "{}", shown.text());
            }
        }
    }

    /// The troubles of a window are cut to it: what began before counts from
    /// its beginning.
    #[test]
    fn only_what_reaches_into_the_window_counts() {
        let (mut model, ui) = on(Tab::System);
        let event = |at_ms: i64, last_ms: i64| {
            let mut event = Event::new(at_ms, "part", "it went wrong");
            event.last_ms = last_ms;
            event
        };
        let logged = |number, event| Logged {
            number,
            kind: dgxtop_core::event::EventKind::DriveError,
            event,
        };
        let events = vec![logged(2, event(500, 900)), logged(1, event(0, 100))];
        let view = dgxtop_core::event::EventsView::new(events, None, true);
        model.events = Arc::new(view);
        let show = Show {
            model: &model,
            ui: &ui,
            theme: ThemePalette::dark(),
        };
        let within = |from_ms, to_ms| {
            let found = troubles(Window { from_ms, to_ms }, &show);
            let found = found.iter().map(|it| (it.first_ms, it.last_ms, it.times));
            found.collect::<Vec<_>>()
        };
        assert_eq!(within(600, 1_000), [(600, 900, 1)]);
        assert_eq!(within(0, 1_000), [(0, 900, 2)]);
        assert_eq!(within(200, 400), []);
    }
}
