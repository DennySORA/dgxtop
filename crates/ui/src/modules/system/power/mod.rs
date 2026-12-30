//! The machine's power (D-187): at the left what each part draws and how the
//! voltages stand, over the last seconds with every sample there was or over
//! the recorded time chosen; at the right, of the same time, the peaks or
//! the energy, and how near each part came to its limit. A click on a bar of
//! the last seconds keeps them and tells what that poll read.

mod fast;
mod limits;
mod poll;
mod recorded;

use dgxtop_core::event::power::{Limit, Trace};
use dgxtop_core::view::{system_plot_columns, system_side_columns};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;

use self::recorded::Recorded;
use super::events::{kind_color, utc_ns};
use super::facts::{Fact, Facts};
use super::flow::{Part, draw_panes};
use super::readings::Drawn;
use super::strips::Heads;
use super::time_row;
use crate::format::{clean, format_local_datetime, format_local_second, gpu_number};
use crate::modules::Show;
use crate::scene::{Canvas, Hit};
use crate::state::PowerInspection;
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{Choice, RowCursor, Tail, draw_empty_panel, write_between};

/// The key of the samples.
const INSPECT_KEYS: &[&str] = &["p inspect"];

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) -> Vec<Tail> {
    let mut rows = RowCursor::new(area);
    let inspected = show.ui.power.as_ref();
    let is_recorded = show.ui.history.is_picked && inspected.is_none();
    let kept = inspected.filter(|inspected| inspected.event.is_some());
    if let Some(row) = rows.next_row()
        && !kept.is_some_and(|kept| draw_kept(canvas, row, kept, show))
    {
        let last = Choice {
            text: "last 30s".to_owned(),
            chosen: !is_recorded,
            color: None,
            badge: None,
            hit: Hit::LastSeconds,
        };
        time_row::draw(canvas, row, Some(last), show);
    }
    let Some(body) = rows.rest() else {
        return Vec::new();
    };
    let live = show.model.power.as_deref();
    let live = live.filter(|trace| !trace.frames.is_empty());
    if let Some(inspected) = inspected {
        return draw_poll(canvas, body, inspected, show);
    }
    let side = system_side_columns(area.width);
    let side = if side == 0 { area.width } else { side };
    if is_recorded {
        let history = show.model.modules.history.as_deref();
        let recorded = history.map(|history| Recorded {
            history,
            limits: live.map_or_default(Trace::limits),
            changes: limits::Changes(&show.model.events),
            theme: show.theme,
        });
        let groups = recorded.as_ref().map_or_default(Recorded::groups);
        let drawn = Drawn::of(history.map(|history| &history.axis), area.width);
        let heads = Heads {
            now: "last",
            ..drawn.as_ref()
        };
        let limits = recorded
            .as_ref()
            .and_then(|recorded| recorded.limits(side, show));
        let words = [
            recorded.as_ref().and_then(|recorded| recorded.energy(side)),
            limits.or_else(|| limits::latest(side, show)),
        ];
        let words = words.into_iter().flatten().map(Part::Words).collect();
        return draw_panes(canvas, body, (groups, words), &heads, show);
    }
    let Some(trace) = live else {
        let why = "no fast samples yet: they need a readable power or voltage sensor";
        draw_empty_panel(canvas, body, "Power", why, show.theme);
        return Vec::new();
    };
    let recorder = recorder(trace, show.theme).map(Part::Facts);
    let words = words(trace, side, show).into_iter().chain(recorder);
    let words = words.collect();
    let columns = system_plot_columns(area.width);
    let groups = fast::groups(trace, None, columns, show.theme);
    let ticks = fast::ticks(trace, columns, show.model.utc_offset_s);
    let heads = Heads {
        now: "last",
        ticks: &ticks,
        ..Heads::of_the_system()
    };
    draw_panes(canvas, body, (groups, words), &heads, show)
}

/// ` 30 s before sudden stop #11246   2026-12-29 20:37:01 – 20:37:31`: what a
/// trouble kept has no other time to choose. Whether it is still known.
fn draw_kept(canvas: &mut Canvas<'_>, row: Rect, kept: &PowerInspection, show: &Show<'_>) -> bool {
    let theme = show.theme;
    let mut logged = show.model.events.events.iter();
    let Some(logged) = logged.find(|logged| Some(logged.number) == kept.event) else {
        return false;
    };
    let (Some(first), Some(last)) = (kept.trace.frames.first(), kept.trace.frames.last()) else {
        return false;
    };
    let seconds = (kept.trace.span_ms() + 500) / 1_000;
    let of = Style::new().fg(kind_color(logged.kind, theme));
    let said = [
        theme.aside(format!(" {seconds} s before ")),
        Span::styled(logged.kind.title(), of.add_modifier(Modifier::BOLD)),
        theme.aside(format!(" #{}", logged.number)),
    ];
    let offset = show.model.utc_offset_s;
    let until = format_local_second(utc_ns(last.at_ms), offset);
    let from = format_local_datetime(utc_ns(first.at_ms), offset);
    let time = Span::styled(format!("{from} – {until} "), theme.text_style());
    write_between(canvas, row, &said, &[time]);
    true
}

/// The kept seconds at the left with the poll marked in them, and at the
/// right what it read and what the other parts read last before it.
fn draw_poll(
    canvas: &mut Canvas<'_>,
    area: Rect,
    inspected: &PowerInspection,
    show: &Show<'_>,
) -> Vec<Tail> {
    let (theme, offset) = (show.theme, show.model.utc_offset_s);
    let columns = system_plot_columns(area.width);
    let ticks = fast::ticks(&inspected.trace, columns, offset);
    let heads = Heads {
        now: "poll",
        ticks: &ticks,
        pointer: fast::column_of(&inspected.trace, inspected.index, columns),
        ..Heads::of_the_system()
    };
    let groups = fast::groups(&inspected.trace, Some(inspected.index), columns, theme);
    let side = system_side_columns(area.width);
    let side = if side == 0 { area.width } else { side };
    let read = poll::section(inspected, side, offset, theme);
    let words = [Some(read), poll::earlier(inspected, side, theme)];
    let words = words.into_iter().flatten().map(Part::Words).collect();
    draw_panes(canvas, area, (groups, words), &heads, show)
}

/// What the seconds in `trace` came to, and how near that is to the limits,
/// in a pane of so many `columns`.
pub(super) fn words(trace: &Trace, columns: u16, show: &Show<'_>) -> Vec<Part> {
    let parts = [
        peaks(trace, show.theme).map(Part::Facts),
        limits::of_the_trace(trace, columns, show).map(Part::Words),
    ];
    parts.into_iter().flatten().collect()
}

/// Whether `limit` holds back the part that a trace or a chart calls `name`:
/// `GPU 0`, `CPU package 0`.
fn is_of(limit: &Limit, name: &str) -> bool {
    let package = |name: &str| {
        let number = name.strip_prefix("CPU ")?;
        let number = number.strip_prefix("package ").unwrap_or(number);
        number.split(' ').next().map(str::to_owned)
    };
    let is_same_gpu = gpu_number(name).is_some_and(|it| gpu_number(&limit.name) == Some(it));
    is_same_gpu || package(name).is_some_and(|it| package(&limit.name) == Some(it))
}

/// What the part `name` is called on every page of the view: all of them
/// together, whose name is empty, are the `machine`, and the first package
/// is the `CPU`, which a trace knows as `CPU package 0`, a chart as `CPU 0`
/// and its limits as `CPU 0 PL1`.
pub(super) fn called(name: &str) -> String {
    if name.is_empty() {
        return "machine".to_owned();
    }
    let name = clean(name);
    let mut first = ["CPU package 0", "CPU 0"].into_iter();
    let after = first.find_map(|first| name.strip_prefix(first));
    let after = after.filter(|after| after.is_empty() || after.starts_with(' '));
    after.map_or_else(|| name.clone(), |after| format!("CPU{after}"))
}

/// The name of a part in its color.
fn part(name: &str, theme: &ThemePalette) -> Span<'static> {
    let name = called(name);
    let color = theme.part_color(&name);
    Span::styled(name, Style::new().fg(color))
}

/// `GPU 0  351 W · +308 W in 100 ms`, each peak in the color of how near it
/// came to the limit of its part.
fn peaks(trace: &Trace, theme: &ThemePalette) -> Option<Facts> {
    let limits = trace.limits();
    let drawn = trace.drawn().into_iter().map(|drawn| {
        let scale = fast::scale_of(&limits, drawn.name, drawn.peak);
        let peak = scale.style(drawn.peak, theme).add_modifier(Modifier::BOLD);
        let mut said = vec![Span::styled(format!("{:.0} W", drawn.peak), peak)];
        if let Some((watts, ms)) = drawn.rise {
            said.extend([
                theme.aside(" · "),
                Span::styled(format!("+{watts:.0} W"), Style::new().fg(theme.warning)),
                theme.aside(format!(" in {ms:.0} ms")),
            ]);
        }
        (drawn.readings > 0).then(|| Fact::new(part(drawn.name, theme), said))
    });
    let title = ("Peak and steepest rise", Subject::Power);
    let time = theme.aside(format!("last {} s", (trace.span_ms() + 500) / 1_000));
    let panel = Facts::of(title, drawn, theme)?;
    Some(panel.noted(Some(time), theme).keys(INSPECT_KEYS))
}

/// How closely was looked, and what could not be read.
fn recorder(trace: &Trace, theme: &ThemePalette) -> Option<Facts> {
    let span = std::time::Duration::from_millis(trace.span_ms().unsigned_abs());
    let polls = [
        theme.value(format!("{} polls", trace.frames.len())),
        theme.aside(format!(" in {:.1} s", span.as_secs_f64())),
    ];
    let issues = trace.issues().into_iter().map(|issue| {
        let issue = Span::styled(clean(issue), Style::new().fg(theme.warning));
        Some(Fact::new("not read", vec![issue]))
    });
    let standing = [theme.aside("no new reading yet, the last stands")];
    let polls = [
        Some(Fact::new("looked", polls.into())),
        Some(Fact::new("gray bars", standing.into())),
    ];
    let title = ("Fast recorder", Subject::Software);
    Facts::of(title, polls.into_iter().chain(issues), theme)
}

#[cfg(test)]
mod tests;
