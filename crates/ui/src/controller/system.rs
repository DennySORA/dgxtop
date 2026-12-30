//! The System view's keys: its pages, the time their charts show, the cursor
//! in a list of troubles and the one opened from it (D-177, D-182, D-187).

use std::time::Duration;

use crossterm::event::KeyCode;
use dgxtop_core::bars::{BarSize, Stretch};
use dgxtop_core::commands::ViewKind;
use dgxtop_core::event::folds::Fold;
use dgxtop_core::event::problems::Problem;
use dgxtop_core::event::report::event_text_with_history;
use dgxtop_core::event::timeline::Window;
use dgxtop_core::event::{EventClass, EventKind, Logged};
use dgxtop_core::view::{HistoryView, ViewModel};
use ratatui::layout::Rect;

use super::steps::Step;
use super::{Controller, Seen, longer, sideways};
use crate::modules::system::events::listed;
use crate::state::{BarsBy, PowerInspection, Replay, SystemPage, SystemState};
use crate::views::Tab;

/// The row under the cursor, the trouble of it that is told of, and that
/// one's latest event.
type Found<'a> = (&'a Fold, &'a Problem, &'a Logged);

/// Charts begin with bars of which so much shows something.
const FILLED: f64 = 0.5;

/// The longest bars that what was `recorded` until now fills charts with,
/// at most those that it is told in.
fn fitting(recorded: &HistoryView) -> BarSize {
    let axis = &recorded.axis;
    let shown = i64::try_from(axis.shown()).unwrap_or(i64::MAX);
    let is_filled = |bar: BarSize| {
        let seconds = bar.step_s().unwrap_or(1).saturating_mul(shown);
        let told = seconds
            .unsigned_abs()
            .div_ceil(axis.window.step_s.unsigned_abs().max(1));
        recorded.recorded_share(usize::try_from(told).unwrap_or(usize::MAX)) >= FILLED
    };
    let mut bar = axis.bar;
    while bar != bar.finer() && !is_filled(bar) {
        bar = bar.finer();
    }
    bar
}

impl Controller {
    pub(super) fn key_on_system(&mut self, key: KeyCode, seen: &Seen<'_>) {
        if let Some(forward) = sideways(key) {
            let page = self.ui.system.page.beside(forward);
            self.show_system(page);
            return;
        }
        match self.ui.system.page {
            SystemPage::Timeline => self.timeline_key(key, seen),
            _ if self.ui.power.is_some() => self.power_key(key, seen),
            SystemPage::Load | SystemPage::Machine => self.key_on_machine(key, seen),
            SystemPage::Power => self.key_on_power(key, seen),
            SystemPage::Class(_) => self.key_on_events(key, seen),
        }
    }

    /// After a start hardly anything is recorded, and in bars of the usual
    /// size the charts would stay blank for an hour. So the view begins with
    /// those that fill them, until a size is picked or it is left (D-187).
    pub(super) fn fit_the_bars(&mut self, model: &ViewModel) {
        let is_shown = self.ui.asked.tab == Tab::System && self.ui.shows_recorded();
        let history = &mut self.ui.history;
        let usual = Stretch {
            bar: BarSize::OF_THE_MACHINE,
            until_s: None,
        };
        let is_open = history.bars_by == BarsBy::Nobody && history.charts == usual;
        if !is_shown || !is_open || model.session.view != ViewKind::System {
            return;
        }
        let recorded = model.modules.history.as_deref();
        let recorded = recorded.filter(|it| it.axis.bar == usual.bar && !it.is_partial);
        if let Some(recorded) = recorded {
            history.charts.bar = fitting(recorded);
            history.bars_by = BarsBy::System;
        }
    }

    /// The other tabs have the usual bars again.
    pub(super) fn unfit_the_bars(&mut self) {
        let history = &mut self.ui.history;
        if history.bars_by == BarsBy::System && self.ui.asked.tab != Tab::System {
            history.bars_by = BarsBy::Nobody;
            history.charts.bar = BarSize::OF_THE_MACHINE;
        }
    }

    fn key_on_machine(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Char('p') => self.show_system(SystemPage::Power),
            _ => self.key_on_any_page(key, seen),
        }
    }

    /// The last seconds are what is shorter than the finest recorded bar:
    /// the keys for a shorter time lead to them, those for a longer one or
    /// `[` away from them.
    fn key_on_power(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let is_recorded = self.ui.history.is_picked;
        let finest = BarSize::ALL[1];
        let is_finest = is_recorded && self.ui.history.charts.bar == finest;
        match (key, longer(key)) {
            (_, Some(false)) if is_finest => self.show_last_seconds(),
            (KeyCode::Char('['), _) | (_, Some(true)) if !is_recorded => {
                self.take_bar(finest, seen);
            }
            (KeyCode::Char(']'), _) | (_, Some(false)) if !is_recorded => {}
            _ => self.key_on_shown_power(key, seen),
        }
    }

    fn key_on_shown_power(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Char('p') | KeyCode::Enter => self.inspect_power(seen),
            KeyCode::Char('c') => {
                self.show_system(SystemPage::Class(EventClass::Hardware));
                let mut rows = self.listed(seen).into_iter();
                let changed = rows.find(|row| row.kind == EventKind::PowerLimit);
                self.ui.system.event = changed.map(|row| row.number);
            }
            KeyCode::Char('y') => {
                let trace = seen.model.and_then(|model| model.power.as_ref());
                self.copy(trace.map(|trace| trace.text()), "power samples", seen);
            }
            _ => self.key_on_any_page(key, seen),
        }
    }

    fn key_on_events(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Char('p') => self.inspect_power(seen),
            KeyCode::Char('[' | ']') => self.step_occurrence(key == KeyCode::Char(']'), seen),
            _ if let Some(is_longer) = longer(key) => {
                let state = &mut self.ui.system;
                state.day_width = state.day_width.step(!is_longer);
            }
            KeyCode::Enter if self.ui.system.is_open => self.close_event(),
            KeyCode::Enter => self.open_event(seen),
            KeyCode::Char('y') => self.copy_event(seen),
            _ => self.key_on_any_page(key, seen),
        }
    }

    /// What a key does on every page but the timeline.
    fn key_on_any_page(&mut self, key: KeyCode, seen: &Seen<'_>) {
        match key {
            KeyCode::Char('t') => {
                let found = self.under_the_cursor(seen);
                self.open_timeline(found);
            }
            KeyCode::Char('e') => self.export(seen),
            _ if self.ui.shows_recorded() => self.key_on_charts(key, seen),
            _ => self.step_or_fold(key, seen),
        }
    }

    /// The Power page with the seconds as they come, until another time is
    /// picked. They are of the present, and so all pages show it.
    pub(super) fn show_last_seconds(&mut self) {
        self.ui.power = None;
        self.ui.history.is_picked = false;
        self.ui.history.charts.until_s = None;
        self.ui.pages[Tab::System as usize] = 0;
    }

    pub(super) fn show_system(&mut self, page: SystemPage) {
        self.ui.power = None;
        if page == SystemPage::Timeline {
            self.open_timeline(None);
            return;
        }
        self.ui.system = SystemState {
            page,
            ..SystemState::default()
        };
        self.ui.replay = Replay::default();
        self.ui.pages[Tab::System as usize] = 0;
    }

    fn inspect_power(&mut self, seen: &Seen<'_>) {
        let live = self.ui.system.page == SystemPage::Power;
        let (source, event) = if live {
            (seen.model.and_then(|model| model.power.as_ref()), None)
        } else if let Some((.., logged)) = self.under_the_cursor(seen) {
            (logged.event.power.as_ref(), Some(logged.number))
        } else {
            self.show_system(SystemPage::Power);
            return;
        };
        let Some(trace) = source.filter(|trace| !trace.frames.is_empty()) else {
            return;
        };
        // A GPU poll can return without any new measurements. Start on
        // the last reading, keeping even those empty polls accessible.
        let index = trace
            .frames
            .iter()
            .rposition(|frame| {
                !frame.cpu.is_empty()
                    || !frame.rails.is_empty()
                    || frame.gpu.iter().any(|gpu| !gpu.samples.is_empty())
            })
            .unwrap_or(trace.frames.len() - 1);
        self.ui.power = Some(PowerInspection {
            trace: trace.clone(),
            index,
            event,
            back_page: self.ui.page(),
        });
        self.ui.pages[Tab::System as usize] = 0;
    }

    pub(super) fn pick_power(&mut self, index: usize, seen: &Seen<'_>) {
        if self.ui.power.is_none() {
            self.inspect_power(seen);
        }
        if let Some(power) = &mut self.ui.power {
            power.index = index.min(power.trace.frames.len().saturating_sub(1));
            self.ui.pages[Tab::System as usize] = 0;
        }
    }

    pub(super) fn leave_power(&mut self) {
        if let Some(snapshot) = self.ui.power.take() {
            self.ui.pages[Tab::System as usize] = snapshot.back_page;
        }
    }

    fn power_key(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let Some(power) = &mut self.ui.power else {
            return;
        };
        let frames = &power.trace.frames;
        let last = frames.len().saturating_sub(1);
        let ms = frames[power.index].at_ms;
        power.index = match key {
            KeyCode::Char(',') => power.index.saturating_sub(1),
            KeyCode::Char('.') => (power.index + 1).min(last),
            KeyCode::Char('[') => frames
                .partition_point(|f| f.at_ms <= ms.saturating_sub(1_000))
                .saturating_sub(1),
            KeyCode::Char(']') => frames
                .partition_point(|f| f.at_ms < ms.saturating_add(1_000))
                .min(last),
            KeyCode::Home => 0,
            KeyCode::End => last,
            KeyCode::Enter | KeyCode::Char('p') => return self.leave_power(),
            _ if longer(key) == Some(true) && power.event.is_none() => {
                return self.take_bar(BarSize::ALL[1], seen);
            }
            KeyCode::Char('y') => {
                let text = power.trace.text();
                return self.copy(Some(text), "power samples", seen);
            }
            KeyCode::Char('e') => return self.export(seen),
            _ => return self.go(key, seen),
        };
        self.ui.pages[Tab::System as usize] = 0;
    }

    fn open_timeline(&mut self, found: Option<Found<'_>>) {
        let back_page = self.ui.page();
        let back = if self.ui.system.is_timeline() {
            SystemState::default()
        } else {
            let mut back = self.ui.system.clone();
            if let Some((row, problem, _)) = found {
                back.event = Some(row.number);
                back.occurrence = Some(problem.number);
            }
            back
        };
        let logged = found.map(|(.., logged)| logged);
        self.ui.replay.start(logged, back, back_page);
        if let Some(reader) = &self.timeline {
            self.ui.replay.now_ms = reader.now_ms();
        }
        self.ui.system = SystemState {
            page: SystemPage::Timeline,
            ..SystemState::default()
        };
        self.ui.pages[Tab::System as usize] = 0;
    }

    pub(super) fn leave_timeline(&mut self) {
        let replay = &mut self.ui.replay;
        if replay.inspecting() {
            replay.inspect();
            self.ui.pages[Tab::System as usize] = 0;
            return;
        }
        let replay = std::mem::take(replay);
        self.ui.system = replay.back;
        self.ui.pages[Tab::System as usize] = replay.back_page;
    }

    fn timeline_key(&mut self, key: KeyCode, seen: &Seen<'_>) {
        let replay = &mut self.ui.replay;
        match key {
            KeyCode::Char('t') => return self.leave_timeline(),
            KeyCode::Char('e') => return self.export(seen),
            KeyCode::Char('r') => replay.reset(),
            KeyCode::Char('a') if !replay.inspecting() => replay.fit(),
            KeyCode::Enter => replay.inspect(),
            KeyCode::Char('[' | ']') if !replay.inspecting() => {
                replay.pan(key == KeyCode::Char(']'));
            }
            _ if let Some(is_longer) = longer(key)
                && !replay.inspecting() =>
            {
                replay.zoom(!is_longer, replay.cursor());
            }
            KeyCode::Char(',' | '.') if !replay.inspecting() => {
                replay.step(key == KeyCode::Char('.'));
                return;
            }
            _ => return self.go(key, seen),
        }
        self.ui.pages[Tab::System as usize] = 0;
    }

    pub(super) fn zoom_timeline(&mut self, plot: Rect, column: u16) {
        let replay = &mut self.ui.replay;
        let Some(playback) = &replay.loaded else {
            return;
        };
        let Window { from_ms, to_ms } = playback.window;
        let x = i64::from(column.saturating_sub(plot.x));
        let across = i64::from(plot.width.saturating_sub(1).max(1));
        let at_ms = from_ms + to_ms.saturating_sub(from_ms).saturating_mul(x) / across;
        replay.zoom(true, at_ms);
    }

    pub(crate) fn timeline_due(&self) -> Option<Duration> {
        let look = self.ui.asked;
        (look.tab == Tab::System
            && !look.live
            && self.ui.system.is_timeline()
            && !self.ui.replay.unavailable)
            .then_some(self.ui.replay.due)
    }

    pub(super) fn poll_timeline(&mut self, now: Duration) -> bool {
        if self.timeline_due().is_none_or(|due| due > now) {
            return false;
        }
        let Some(reader) = &self.timeline else {
            self.ui.replay.unavailable = true;
            return true;
        };
        self.ui.replay.poll(&**reader, now)
    }

    /// Shows `span` milliseconds of the timeline.
    pub(super) fn show_span(&mut self, span: i64) {
        self.ui.replay.show_span(span);
        self.ui.pages[Tab::System as usize] = 0;
    }

    /// Whether `step` goes along the troubles listed. `PgUp`/`PgDn` turn
    /// what is told of the one under the cursor.
    pub(super) fn steps_on_events(&self, step: Step, seen: &Seen<'_>) -> bool {
        let is_along_the_list = !matches!(step, Step::PageUp | Step::PageDown);
        let state = &self.ui.system;
        is_along_the_list
            && self.ui.power.is_none()
            && !state.is_open
            && !self.listed(seen).is_empty()
    }

    pub(super) fn step_to_event(&mut self, step: Step, seen: &Seen<'_>) {
        let rows = self.listed(seen);
        let at = self.ui.system.row_in(&rows);
        if let Some(row) = step.row(at, rows.len(), seen.scene.events()) {
            self.select_event(rows[row].number);
        }
    }

    /// Puts the cursor on the row of this number, on its latest trouble.
    fn select_event(&mut self, number: i64) {
        let state = &mut self.ui.system;
        if state.event != Some(number) {
            state.event = Some(number);
            state.occurrence = None;
            self.ui.pages[Tab::System as usize] = 0;
        }
    }

    /// `[`/`]`: the trouble before or after the one told of, where the row
    /// under the cursor holds several.
    fn step_occurrence(&mut self, later: bool, seen: &Seen<'_>) {
        let Some(view) = seen.model.map(|model| &model.events) else {
            return;
        };
        let rows = self.listed(seen);
        let state = &mut self.ui.system;
        let Some(row) = state.row_in(&rows).and_then(|at| rows.get(at)) else {
            return;
        };
        let at = state.occurrence_in(row, view);
        let next = if later {
            at.checked_sub(1)
        } else {
            Some(at + 1).filter(|next| *next < row.count())
        };
        let Some(problem) = next.and_then(|next| view.member(row, next)) else {
            return;
        };
        // The row stays the one when a new trouble comes.
        state.event = Some(row.number);
        self.show_occurrence(problem.number);
    }

    pub(super) const fn show_occurrence(&mut self, number: i64) {
        self.ui.system.occurrence = Some(number);
        self.ui.pages[Tab::System as usize] = 0;
    }

    /// The first click puts the cursor on a row, the second opens it.
    pub(super) fn click_event(&mut self, number: i64, seen: &Seen<'_>) {
        let under = self.under_the_cursor(seen);
        if under.is_some_and(|(row, ..)| row.number == number) {
            self.open_event(seen);
        } else {
            self.select_event(number);
        }
    }

    fn open_event(&mut self, seen: &Seen<'_>) {
        if let Some((row, problem, _)) = self.under_the_cursor(seen) {
            // It stays the one when a new one comes.
            self.ui.system.event = Some(row.number);
            self.ui.system.occurrence = Some(problem.number);
            self.ui.system.is_open = true;
            self.ui.pages[Tab::System as usize] = 0;
        }
    }

    pub(super) const fn close_event(&mut self) {
        self.ui.system.is_open = false;
        self.ui.pages[Tab::System as usize] = 0;
    }

    /// `y`: all that is known of the event goes to the clipboard, for a
    /// person or a program that looks for the cause.
    fn copy_event(&mut self, seen: &Seen<'_>) {
        let text = self.under_the_cursor(seen).and_then(|(.., logged)| {
            let model = seen.model?;
            Some(event_text_with_history(
                logged,
                model.utc_offset_s,
                &model.events.comparison,
            ))
        });
        self.copy(text, "event", seen);
    }

    fn listed<'a>(&self, seen: &Seen<'a>) -> Vec<&'a Fold> {
        let model = seen.model;
        model.map_or_default(|model| listed(model, self.ui.system.page))
    }

    fn under_the_cursor<'a>(&self, seen: &Seen<'a>) -> Option<Found<'a>> {
        let state = &self.ui.system;
        let rows = self.listed(seen);
        let row = *rows.get(state.row_in(&rows)?)?;
        let view = &*seen.model?.events;
        let problem = view.member(row, state.occurrence_in(row, view))?;
        Some((row, problem, view.latest(problem)?))
    }
}
