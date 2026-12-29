//! The list of a page of troubles, by the days they came last. While there
//! is room each has two rows, what it is and what is said of it, and a blank
//! one after it; in a longer list it has one, with as much of what is said
//! as the names leave room for.

use dgxtop_core::event::Logged;
use dgxtop_core::event::clues::suspects;
use dgxtop_core::event::folds::{Fold, Urgency};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::{day_of, kind_color, subject_of, titles_width, utc_ns};
use crate::format::{clean, counted, display_width, format_local_clock, format_local_date};
use crate::modules::Show;
use crate::modules::system::strips::BORDERS;
use crate::modules::system::urgency_color;
use crate::modules::system::words::Told;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::{Subject, ThemePalette};
use crate::widgets::{
    Window, draw_on_border, draw_scrollbar, draw_titled_panel, light_row, parts_width,
    split_columns, write_between,
};

/// The keys of the list, the fullest first.
const KEYS: &[&str] = &["j/k/↑/↓ select · Enter open", "Enter open", ""];
/// The columns before what is said of a trouble: a blank, its mark, a blank.
const INDENT: u16 = 3;
/// The columns between a name and what is said behind it, and those that this
/// needs at least.
const SAID_GAP: u16 = 2;
const LEAST_SAID: u16 = 16;
/// What came more often than this stands out.
const OFTEN: u64 = 100;
/// What is over within so long has one time.
const LASTING_MS: i64 = 300_000;

/// The rows a list of `count` needs at least to show all of it, with the
/// headings of its days.
pub(super) fn least_rows(count: usize) -> u16 {
    saturate_u16(count * 2) + BORDERS
}

/// How many rows a trouble takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Density {
    /// Its two rows and a blank one.
    Airy,
    /// Its two rows, a blank one only before each day.
    ByDay,
    Full,
    /// One row.
    Brief,
}

impl Density {
    const fn rows(self) -> u16 {
        match self {
            Self::Airy | Self::ByDay | Self::Full => 2,
            Self::Brief => 1,
        }
    }

    /// Whether a blank row stands before a trouble that is the first of its
    /// day or not.
    const fn is_apart(self, is_first: bool) -> bool {
        match self {
            Self::Airy => true,
            Self::ByDay => is_first,
            Self::Full | Self::Brief => false,
        }
    }
}

/// The rows in which all of `rows` stand as airy as they can.
pub(super) fn needed_rows(rows: &[&Fold], offset_s: i32) -> u16 {
    let days: Vec<i64> = rows
        .iter()
        .map(|row| day_of(told_ms(row), offset_s))
        .collect();
    let (density, entries) = laid_out(&days, u16::MAX);
    let needed = entries.iter().map(|entry| entry.rows(density));
    needed.fold(BORDERS, u16::saturating_add)
}

/// The time a row stands at: its last one, or of what came once and was over
/// soon the one at which it began.
const fn told_ms(row: &Fold) -> i64 {
    if goes_on(row) {
        row.last_ms
    } else {
        row.first_ms
    }
}

/// It came again, or lasted.
const fn goes_on(row: &Fold) -> bool {
    row.times > 1 || row.last_ms - row.first_ms >= LASTING_MS
}

/// What stands in the list: the heading of a day, a trouble or a blank row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Entry {
    Day(i64),
    Trouble(usize),
    Blank,
}

impl Entry {
    const fn rows(self, density: Density) -> u16 {
        match self {
            Self::Day(_) | Self::Blank => 1,
            Self::Trouble(_) => density.rows(),
        }
    }
}

/// Draws `rows` with the light on the one `at` the cursor.
pub(super) fn draw(
    canvas: &mut Canvas<'_>,
    area: Rect,
    (rows, at): (&[&Fold], usize),
    show: &Show<'_>,
) {
    let theme = show.theme;
    let title = Span::styled("What happened", theme.title_style());
    // Alone in its list a trouble leaves nothing to select.
    let keys = if rows.len() > 1 { KEYS } else { &KEYS[1..] };
    let inner = draw_titled_panel(canvas, area, &[title], keys, theme);
    if inner.is_empty() {
        return;
    }
    let offset = show.model.utc_offset_s;
    let days: Vec<i64> = rows
        .iter()
        .map(|row| day_of(told_ms(row), offset))
        .collect();
    let (density, entries) = laid_out(&days, inner.height);
    // The window is one of entries: they are of two heights at most.
    let shown = in_sight(&entries, at, density, inner.height);
    let is_longer = shown.shown < shown.count;
    let list = Rect {
        width: inner.width - u16::from(is_longer),
        ..inner
    };
    let today = day_of(show.model.now_ms, offset);
    let told = rows.iter().map(|row| Row::of(row, show));
    let told: Vec<Option<Row<'_>>> = told.collect();
    let columns = Columns::of(&told, list.width, theme);
    let mut y = inner.y;
    for entry in entries.iter().skip(shown.first) {
        let height = entry.rows(density);
        if y + height > inner.bottom() {
            break;
        }
        let place = Rect { y, height, ..list };
        match *entry {
            Entry::Blank => {}
            Entry::Day(day) => draw_day(canvas, place, (day, today), theme),
            Entry::Trouble(index) => {
                if let Some(row) = &told[index] {
                    row.draw(canvas, place, columns, theme);
                }
                if index == at {
                    light_row(canvas, place, "event", theme);
                }
                canvas.hit(place, Hit::Event(rows[index].number));
            }
        }
        y += height;
    }
    draw_scrollbar(canvas, inner, shown, theme);
    draw_on_border(canvas, inner, &[(comes_to(rows, show), "")], theme);
}

/// The entries of troubles that came last on `days`, as airy as `height`
/// rows allow.
fn laid_out(days: &[i64], height: u16) -> (Density, Vec<Entry>) {
    let entries = |density: Density| {
        let mut entries = Vec::new();
        let mut day = None;
        for (index, of) in days.iter().enumerate() {
            let is_first = day.replace(*of) != Some(*of);
            if index > 0 && density.is_apart(is_first) {
                entries.push(Entry::Blank);
            }
            if is_first {
                entries.push(Entry::Day(*of));
            }
            entries.push(Entry::Trouble(index));
        }
        entries
    };
    let fits = |density: &Density| {
        let needed = entries(*density)
            .into_iter()
            .map(|entry| entry.rows(*density));
        needed.fold(0, u16::saturating_add) <= height
    };
    let airy = [Density::Airy, Density::ByDay, Density::Full];
    let density = airy.into_iter().find(fits);
    let density = density.unwrap_or(Density::Brief);
    (density, entries(density))
}

/// The entries that show in `height` rows: those around the trouble `at`.
fn in_sight(entries: &[Entry], at: usize, density: Density, height: u16) -> Window {
    let place = entries
        .iter()
        .position(|entry| *entry == Entry::Trouble(at));
    let needed = entries.iter().map(|entry| entry.rows(density));
    let needed = needed.fold(0, u16::saturating_add);
    let room = if needed <= height {
        entries.len()
    } else {
        usize::from(height / density.rows())
    };
    Window::around(place, entries.len(), room)
}

/// `today ─────`, `3 days ago · 12-26 ─────`
fn draw_day(canvas: &mut Canvas<'_>, row: Rect, (day, today): (i64, i64), theme: &ThemePalette) {
    let date = format_local_date(utc_ns(day * dgxtop_core::event::timeline::DAY_MS), 0);
    let (when, date) = match today - day {
        ..=0 => ("today".to_owned(), String::new()),
        1 => ("yesterday".to_owned(), String::new()),
        days => (format!("{days} days ago"), format!(" · {date}")),
    };
    let wide = saturate_u16(display_width(&when) + display_width(&date));
    let rule = "─".repeat(usize::from(row.width.saturating_sub(wide + 2)));
    let line = [
        Span::styled(when, theme.label_style().add_modifier(Modifier::BOLD)),
        Span::styled(date, theme.label_style()),
        Span::styled(format!(" {rule}"), theme.border_style()),
    ];
    canvas.line(row, &Line::from_iter(line));
}

/// `◆ NVIDIA's driver · 26 rows · 1031 times`
fn comes_to(rows: &[&Fold], show: &Show<'_>) -> String {
    let view = &show.model.events;
    let of_the_driver = |row: &&&Fold| {
        let latest = view.member(row, 0).and_then(|problem| view.latest(problem));
        latest.is_some_and(|logged| logged.event.is_of_the_driver(row.kind))
    };
    let legend = rows
        .iter()
        .find(of_the_driver)
        .map(|_| "◆ NVIDIA's driver".to_owned());
    let times: u64 = rows.iter().map(|row| row.times).sum();
    let times = usize::try_from(times).unwrap_or(usize::MAX);
    let times = (times > rows.len()).then(|| counted(times, "time"));
    let parts = [legend, Some(counted(rows.len(), "row")), times];
    parts.into_iter().flatten().collect::<Vec<_>>().join(" · ")
}

/// Where the parts of a trouble stand in all rows of a list.
#[derive(Debug, Clone, Copy)]
struct Columns {
    /// The longest title that has a name after it.
    titles: usize,
    /// Where in a row what is said of it begins, if there is room for that.
    said: Option<u16>,
}

impl Columns {
    fn of(rows: &[Option<Row<'_>>], width: u16, theme: &ThemePalette) -> Self {
        let rows = || rows.iter().flatten();
        let titles = titles_width(rows().map(|row| (row.fold.kind, row.subject)));
        let heads = rows().map(|row| parts_width(&row.head(titles, theme)));
        let ends = rows().map(|row| parts_width(&row.end(theme)));
        let said = heads.max().unwrap_or(0) + SAID_GAP;
        let taken = said + ends.max().unwrap_or(0) + 1;
        let is_enough = width.saturating_sub(taken) >= LEAST_SAID;
        Self {
            titles,
            said: is_enough.then_some(said),
        }
    }
}

/// One trouble as the list tells it.
struct Row<'a> {
    fold: &'a Fold,
    logged: &'a Logged,
    subject: &'a str,
    urgency: Urgency,
    offset_s: i32,
}

impl<'a> Row<'a> {
    fn of(fold: &'a Fold, show: &Show<'a>) -> Option<Self> {
        let view = &show.model.events;
        let problem = view.member(fold, 0)?;
        Some(Self {
            fold,
            logged: view.latest(problem)?,
            subject: &problem.subject,
            urgency: fold.urgency(show.model.now_ms),
            offset_s: show.model.utc_offset_s,
        })
    }

    /// `● standstill  nvidia      ×212  16:44`, and under it what is said of
    /// it and since when it goes on, or that behind the name.
    fn draw(&self, canvas: &mut Canvas<'_>, area: Rect, columns: Columns, theme: &ThemePalette) {
        let row = Rect { height: 1, ..area };
        let mut head = self.head(columns.titles, theme);
        let said = Told::new(&self.said(), theme.label_style(), theme).line();
        if area.height < 2 {
            if let Some(at) = columns.said {
                let after = at.saturating_sub(parts_width(&head));
                head.push(Span::raw(" ".repeat(usize::from(after))));
                head.extend(said);
            }
            write_between(canvas, row, &head, &self.end(theme));
            return;
        }
        write_between(canvas, row, &head, &self.end(theme));
        let (_, under) = split_columns(
            Rect {
                y: row.y + 1,
                ..row
            },
            INDENT - 1,
        );
        let wide = parts_width(&said) + 1;
        let since = self.since(theme);
        let mut end = self.suspect(theme);
        if let (Some(suspect), Some(since)) = (&end, &since) {
            // Since when it goes on tells more than what may have caused it.
            let both = suspect.width() + 3 + since.width();
            end = end.filter(|_| usize::from(under.width.saturating_sub(wide)) >= both);
        }
        let between = (end.is_some() && since.is_some()).then(|| theme.aside(" · "));
        let end: Vec<Span<'_>> = [end, between, since].into_iter().flatten().collect();
        write_between(canvas, under, &said, &end);
    }

    /// The name stands behind the longest of the `titles` of the list.
    fn head(&self, titles: usize, theme: &ThemePalette) -> Vec<Span<'static>> {
        let kind = self.fold.kind;
        let mark = match (self.logged.event.is_of_the_driver(kind), self.urgency) {
            (true, Urgency::Past) => " ◇ ",
            (true, _) => " ◆ ",
            (false, Urgency::Past) => " ○ ",
            (false, _) => " ● ",
        };
        let bold = |color| Style::new().fg(color).add_modifier(Modifier::BOLD);
        let mut head = vec![
            Span::styled(mark, Style::new().fg(urgency_color(self.urgency, theme))),
            Span::styled(kind.title(), bold(kind_color(kind, theme))),
        ];
        head.extend(subject_of(kind, self.subject, titles, theme));
        head
    }

    /// `×212  16:44`
    fn end(&self, theme: &ThemePalette) -> Vec<Span<'static>> {
        let time = format_local_clock(utc_ns(told_ms(self.fold)), self.offset_s);
        let time = Span::styled(time, theme.label_style());
        self.times(theme).into_iter().chain([time]).collect()
    }

    /// `×212  `, which is never cut.
    fn times(&self, theme: &ThemePalette) -> Option<Span<'static>> {
        let times = self.fold.times;
        let color = if times > OFTEN {
            theme.danger
        } else {
            theme.warning
        };
        let style = Style::new().fg(color).add_modifier(Modifier::BOLD);
        (times > 1).then(|| Span::styled(format!("×{times}  "), style))
    }

    /// What happened, without what the head says already: of several equal
    /// stops what they have in common.
    fn said(&self) -> String {
        let event = &self.logged.event;
        let summary = if self.fold.count() > 1 {
            event.how()
        } else {
            &event.summary
        };
        let summary = clean(summary);
        let subject = clean(self.subject);
        let own = summary.strip_prefix(&subject);
        let said = own.and_then(|rest| rest.strip_prefix(": "));
        said.unwrap_or(&summary).to_owned()
    }

    /// The part that the traces speak for most.
    fn suspect(&self, theme: &ThemePalette) -> Option<Span<'static>> {
        let suspects = suspects(&self.logged.event.clues);
        let (part, _) = suspects.first()?;
        let style = theme.subject_style(Subject::of_suspect(*part));
        Some(Span::styled(part.words(), style))
    }

    /// `since 12-14`, or `since 16:33` where all of it was on one day.
    fn since(&self, theme: &ThemePalette) -> Option<Span<'static>> {
        let Fold {
            first_ms, last_ms, ..
        } = *self.fold;
        let day = |at_ms| day_of(at_ms, self.offset_s);
        let minute = |at_ms: i64| at_ms.div_euclid(60_000);
        if !goes_on(self.fold) || minute(first_ms) == minute(last_ms) {
            return None;
        }
        let first = utc_ns(first_ms);
        let first = if day(first_ms) == day(last_ms) {
            format_local_clock(first, self.offset_s)
        } else {
            format_local_date(first, self.offset_s)
        };
        Some(theme.aside(format!("since {first}")))
    }
}
