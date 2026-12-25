//! The rows of a block, made of readings: what nobody reports gets none.

use std::borrow::Cow;

use dgxtop_core::view::{FanView, MetricCell};
use ratatui::style::Style;
use ratatui::text::Span;

use super::figures::glance;
use crate::format::value_text;
use crate::theme::ThemePalette;
use crate::widgets::{BlockRow, Lead};

/// A reading.
pub(crate) fn reading(
    key: impl Into<Span<'static>>,
    cell: &MetricCell,
    theme: &ThemePalette,
) -> Option<BlockRow> {
    reading_in(key, cell, theme.cell_style(cell), theme)
}

/// A reading in a style of its own.
pub(crate) fn reading_in(
    key: impl Into<Span<'static>>,
    cell: &MetricCell,
    style: Style,
    theme: &ThemePalette,
) -> Option<BlockRow> {
    cell.is_reported()
        .then(|| BlockRow::new(key, glance(cell, style, theme)))
}

/// A percentage behind its bar, both in its level color.
pub(crate) fn share(
    key: impl Into<Span<'static>>,
    cell: &MetricCell,
    theme: &ThemePalette,
) -> Option<BlockRow> {
    let row = reading_in(key, cell, theme.percent_style(cell), theme)?;
    let share = cell.value_f64().map(|percent| percent / 100.0);
    Some(row.led_by(share.map(Lead::Bar)))
}

/// `6.1 MiB of 16.0 GiB`: a reading, and the whole it is a part of where
/// both are known.
pub(crate) fn part_of(
    key: impl Into<Span<'static>>,
    part: &MetricCell,
    whole: &MetricCell,
    theme: &ThemePalette,
) -> Option<BlockRow> {
    let mut row = reading(key, part, theme)?;
    if part.value.is_some() && whole.value.is_some() {
        let whole = [theme.aside(" of "), theme.value(value_text(whole))];
        row.cells
            .iter_mut()
            .for_each(|value| value.extend(whole.clone()));
    }
    Some(row)
}

/// `45.0% · 1480 rpm` behind a fan that turns, in the level color of what is
/// asked of it (D-126).
pub(crate) fn fan(
    key: impl Into<Span<'static>>,
    fan: &FanView,
    theme: &ThemePalette,
) -> Option<BlockRow> {
    let FanView { speed, rpm, .. } = fan;
    let turns = rpm.value_f64();
    let mut value = Vec::new();
    if speed.is_reported() {
        value.extend(glance(speed, theme.fan_style(speed), theme));
    }
    if rpm.is_reported() && (turns.is_some() || value.is_empty()) {
        if !value.is_empty() {
            value.push(theme.aside(" · "));
        }
        value.extend(glance(rpm, theme.cell_style(rpm), theme));
    }
    (!value.is_empty()).then(|| BlockRow::new(key, value).led_by(turns.map(Lead::Fan)))
}

/// Words of the program itself.
pub(crate) fn words(
    key: impl Into<Span<'static>>,
    text: impl Into<Cow<'static, str>>,
    theme: &ThemePalette,
) -> BlockRow {
    BlockRow::new(key, vec![theme.value(text)])
}

/// Parts of a value with a dot between them.
pub(crate) fn dotted(
    parts: impl IntoIterator<Item = Span<'static>>,
    theme: &ThemePalette,
) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for part in parts {
        if !spans.is_empty() {
            spans.push(theme.aside(" · "));
        }
        spans.push(part);
    }
    spans
}
