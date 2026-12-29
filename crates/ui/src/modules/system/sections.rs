//! What is told under one title of the System page (D-187): lines that wrap
//! at the panel's width, facts with their names, shares of a whole as bars.

use std::iter;

use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Span;

use super::strips::{BORDERS, split_rows};
use super::words::Told;
use crate::format::display_width;
use crate::num::saturate_u16;
use crate::scene::{Canvas, Hit};
use crate::theme::ThemePalette;
use crate::widgets::{
    Choice, Fill, Segment, draw_bar, draw_choices, draw_titled_panel, write_between, write_cut,
};

/// The columns of a fact's name: `search for`.
const FACT_NAME: usize = 12;
/// The columns of a share's name at least, and those between it, its bar and
/// its figure.
const SHARE_NAME: usize = 13;
const SHARE_GAP: u16 = 1;
/// The columns between two cells of a table.
const CELL_GAP: usize = 2;
/// A bar gets no longer: beyond it the names stand too far from their ends.
const MOST_SHARE: u16 = 48;
/// The widest panel in which a gauge reaches from side to side.
const MOST_GAUGE: usize = 80;

/// One row of a section.
#[derive(Debug, Clone)]
enum Row {
    Text(Vec<Span<'static>>),
    /// What stands at its two ends, and what a click on it does.
    Ends(Vec<Span<'static>>, Vec<Span<'static>>, Hit),
    Share(Share),
    /// One of several, after what they are.
    Choices(Span<'static>, Vec<Choice>),
}

/// A part, how much of the whole it has, 0 to 1, and that in figures.
#[derive(Debug, Clone)]
struct Share {
    name: Span<'static>,
    fraction: f64,
    color: Color,
    value: String,
    /// Its bar gets a row of its own where there is room.
    is_gauge: bool,
}

/// How a row stands to the one above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stands {
    /// It begins something: where there is room a blank row comes first.
    Apart,
    /// It goes on with it.
    Under,
    /// It is a row of a table, whose heads come again where the table goes
    /// on in another panel.
    InTable,
    /// It is the blank row between two parts, for as long as there is none
    /// between all entries.
    Gap,
}

#[derive(Debug, Clone)]
struct Line {
    row: Row,
    stands: Stands,
}

impl Line {
    fn begins(&self) -> bool {
        self.stands == Stands::Apart
    }
}

/// What is told under one title, already in lines of the panel's width.
#[derive(Debug, Clone)]
pub(super) struct Section {
    title: Vec<Span<'static>>,
    /// On its upper border, the fullest first.
    keys: Vec<String>,
    lines: Vec<Line>,
    /// Columns inside its borders.
    width: usize,
}

/// One thing of a row in a table: what it is called at the left of its
/// column, its figures at the right.
#[derive(Debug, Clone, Default)]
pub(super) struct Cell {
    pub name: Vec<Span<'static>>,
    pub figures: Vec<Span<'static>>,
}

impl Section {
    /// An empty one that takes `columns` with its borders.
    pub(super) fn new(title: Vec<Span<'static>>, columns: u16) -> Self {
        Self {
            title,
            keys: Vec::new(),
            lines: Vec::new(),
            width: usize::from(columns.saturating_sub(BORDERS)),
        }
    }

    /// Those of `keys` that there is room for, the first ones first.
    pub(super) fn keys(mut self, keys: &[&str]) -> Self {
        let fewer = (1..=keys.len())
            .rev()
            .map(|count| keys[..count].join(" · "));
        self.keys = fewer.collect();
        self
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    fn add(&mut self, row: Row) {
        self.stand(row, Stands::Apart);
    }

    fn stand(&mut self, row: Row, stands: Stands) {
        self.lines.push(Line { row, stands });
    }

    pub(super) fn row(&mut self, row: Vec<Span<'static>>) {
        self.add(Row::Text(row));
    }

    /// A row that goes on with what the one above it tells of.
    pub(super) fn under(&mut self, row: Vec<Span<'static>>) {
        self.stand(Row::Text(row), Stands::Under);
    }

    /// What comes next is another part of it.
    pub(super) fn part(&mut self) {
        if !self.lines.is_empty() {
            self.stand(Row::Text(Vec::new()), Stands::Gap);
        }
    }

    /// A row that a click on leads from, `end` at its right and never cut.
    pub(super) fn link(&mut self, start: Vec<Span<'static>>, end: Vec<Span<'static>>, hit: Hit) {
        self.add(Row::Ends(start, end, hit));
    }

    /// `told` in as many lines as it needs, after `lead`, which only the
    /// first of them has.
    pub(super) fn told(&mut self, lead: Vec<Span<'static>>, told: &Told) {
        let indent = lead.iter().map(|span| display_width(&span.content)).sum();
        let mut lead = Some(lead);
        for line in told.lines(self.width.saturating_sub(indent)) {
            let stands = if lead.is_some() {
                Stands::Apart
            } else {
                Stands::Under
            };
            let blank = || vec![Span::raw(" ".repeat(indent))];
            let mut row = lead.take().unwrap_or_else(blank);
            row.extend(line);
            self.stand(Row::Text(row), stands);
        }
    }

    /// `rows` under `heads`, what is alike in them under each other. Adds
    /// nothing and says so where that needs more columns than there are.
    pub(super) fn table(&mut self, heads: Vec<Cell>, rows: Vec<Vec<Cell>>) -> bool {
        if rows.is_empty() {
            return false;
        }
        let count = rows.iter().map(Vec::len).fold(heads.len(), usize::max);
        let widths = (0..count).map(|column| {
            let cells = rows.iter().chain([&heads]);
            let cells = cells.filter_map(|row| row.get(column));
            let widths = cells.map(|cell| (width_of(&cell.name), width_of(&cell.figures)));
            widths.fold((0, 0), |most, it| (most.0.max(it.0), most.1.max(it.1)))
        });
        let widths: Vec<(usize, usize)> = widths.collect();
        let needed = widths
            .iter()
            .map(|widths| cell_width(*widths))
            .sum::<usize>();
        if needed + CELL_GAP * count.saturating_sub(1) > self.width {
            return false;
        }
        for (at, row) in iter::once(heads).chain(rows).enumerate() {
            let mut line = Vec::new();
            for (cell, (name, figures)) in row.into_iter().zip(&widths) {
                if !line.is_empty() {
                    line.push(Span::raw(" ".repeat(CELL_GAP)));
                }
                let after = cell_width((*name, *figures))
                    .saturating_sub(width_of(&cell.name) + width_of(&cell.figures));
                line.extend(cell.name);
                line.push(Span::raw(" ".repeat(after)));
                line.extend(cell.figures);
            }
            // The rows of a table stand close, whatever room there is.
            let stands = if at == 0 {
                Stands::Apart
            } else {
                Stands::InTable
            };
            self.stand(Row::Text(line), stands);
        }
        true
    }

    /// `name        value`, nothing where that is not known.
    pub(super) fn fact(&mut self, name: &str, value: &Told, theme: &ThemePalette) {
        self.fact_after(FACT_NAME, name, value, theme);
    }

    /// The same with `columns` for the name.
    pub(super) fn fact_after(
        &mut self,
        columns: usize,
        name: &str,
        value: &Told,
        theme: &ThemePalette,
    ) {
        if !value.is_empty() {
            let name = format!("{name:columns$}");
            self.told(vec![Span::styled(name, theme.label_style())], value);
        }
    }

    /// `name  ▆▆▆▆▆▆░░░░  value`, so much of the bar in this color. Bars that
    /// follow each other stand close, to be compared.
    pub(super) fn share(
        &mut self,
        name: Span<'static>,
        (fraction, color): (f64, Color),
        value: String,
    ) {
        let last = self.lines.last().map(|line| &line.row);
        let stands = if matches!(last, Some(Row::Share(_))) {
            Stands::Under
        } else {
            Stands::Apart
        };
        let share = Share {
            name,
            fraction,
            color,
            value,
            is_gauge: false,
        };
        self.stand(Row::Share(share), stands);
    }

    /// The same of what is measured against something of its own; where there
    /// is room its bar stands under the two, as wide as the panel.
    pub(super) fn gauge(
        &mut self,
        name: Span<'static>,
        (fraction, color): (f64, Color),
        value: String,
    ) {
        self.add(Row::Share(Share {
            name,
            fraction,
            color,
            value,
            is_gauge: self.width <= MOST_GAUGE,
        }));
    }

    pub(super) fn choices(&mut self, name: &str, choices: Vec<Choice>, theme: &ThemePalette) {
        let name = format!("{name:0$}", FACT_NAME - 1);
        let name = Span::styled(name, theme.label_style());
        self.add(Row::Choices(name, choices));
    }

    pub(super) fn least(&self) -> u16 {
        saturate_u16(self.lines.len()) + BORDERS
    }

    /// The rows it needs with a blank one before each thing it tells, and
    /// the bar of each gauge in a row of its own.
    pub(super) fn airy(&self) -> u16 {
        let blank = self.lines.iter().skip(1).filter(|line| line.begins());
        let bars = self.lines.iter().filter(|line| line.row.is_gauge());
        let gaps = self.lines.iter().filter(|line| line.stands == Stands::Gap);
        self.least() + saturate_u16(blank.count() + bars.count()) - saturate_u16(gaps.count())
    }

    /// What of it fills `rows` rows, and the rest of it.
    pub(super) fn split(mut self, rows: u16) -> (Self, Option<Self>) {
        let mut rest = split_rows(&mut self.lines, rows);
        if let Some(rest) = &mut rest {
            // Between two parts of it stands the end of the panel now.
            self.lines.pop_if(|line| line.stands == Stands::Gap);
            let first = rest.first().map(|line| line.stands);
            if first == Some(Stands::Gap) {
                rest.remove(0);
            } else if first == Some(Stands::InTable) {
                let mut above = self.lines.iter().rev();
                let heads = above.find(|line| line.stands != Stands::InTable);
                rest.splice(0..0, heads.cloned());
            }
        }
        let rest = rest.map(|lines| Self {
            lines,
            title: self.title.clone(),
            keys: self.keys.clone(),
            ..self
        });
        (self, rest)
    }

    /// Draws it into `area`; if it `is_airy` a blank row stands before each
    /// thing it tells, and each gauge has a row of its own.
    pub(super) fn draw(
        self,
        canvas: &mut Canvas<'_>,
        area: Rect,
        is_airy: bool,
        theme: &ThemePalette,
    ) {
        let keys: Vec<&str> = self.keys.iter().map(String::as_str).collect();
        let inner = draw_titled_panel(canvas, area, &self.title, &keys, theme);
        let shares = self.shares();
        let mut y = inner.y;
        let lines = self.lines.into_iter();
        let lines = lines.filter(|line| !is_airy || line.stands != Stands::Gap);
        for (at, line) in lines.enumerate() {
            y += u16::from(is_airy && at > 0 && line.begins());
            if y >= inner.bottom() {
                break;
            }
            let height = if is_airy && line.row.is_gauge() { 2 } else { 1 };
            let place = Rect { y, height, ..inner };
            line.row
                .draw(canvas, place.intersection(inner), shares, theme);
            y += height;
        }
    }

    /// The columns of the longest name and of the longest figure of its
    /// shares: their bars stand under each other.
    fn shares(&self) -> (u16, u16) {
        let shares = self.lines.iter().filter_map(|line| match &line.row {
            Row::Share(share) => Some((share.name.width(), display_width(&share.value))),
            Row::Text(_) | Row::Ends(..) | Row::Choices(..) => None,
        });
        let most = |most: (usize, usize), it: (usize, usize)| (most.0.max(it.0), most.1.max(it.1));
        let (name, value) = shares.fold((SHARE_NAME, 0), most);
        (
            saturate_u16(name) + SHARE_GAP,
            saturate_u16(value) + SHARE_GAP,
        )
    }
}

impl Cell {
    pub(super) fn name(name: String, style: Style) -> Self {
        Self {
            name: vec![Span::styled(name, style)],
            figures: Vec::new(),
        }
    }

    pub(super) fn figures(figures: &str, style: Style) -> Self {
        Self::of(Span::styled(figures.to_owned(), style))
    }

    /// One figure alone.
    pub(super) fn of(figure: Span<'static>) -> Self {
        Self {
            name: Vec::new(),
            figures: vec![figure],
        }
    }
}

fn width_of(spans: &[Span<'_>]) -> usize {
    spans.iter().map(Span::width).sum()
}

/// The columns of a table's cell: its longest name, its longest figures and
/// a blank between these.
const fn cell_width((name, figures): (usize, usize)) -> usize {
    name + figures + if name > 0 && figures > 0 { 1 } else { 0 }
}

impl Row {
    const fn is_gauge(&self) -> bool {
        matches!(self, Self::Share(share) if share.is_gauge)
    }

    fn draw(
        self,
        canvas: &mut Canvas<'_>,
        row: Rect,
        (names, values): (u16, u16),
        theme: &ThemePalette,
    ) {
        match self {
            Self::Text(spans) => {
                write_cut(canvas, row, &spans);
            }
            Self::Ends(start, end, hit) => {
                write_between(canvas, row, &start, &end);
                canvas.hit(row, hit);
            }
            Self::Choices(name, choices) => {
                let wide = saturate_u16(name.width()).min(row.width);
                canvas.write(row, &name.content, name.style);
                let rest = Rect {
                    x: row.x + wide,
                    width: row.width - wide,
                    ..row
                };
                draw_choices(canvas, rest, "occurrence", choices, theme);
            }
            Self::Share(share) => share.draw(canvas, row, (names, values), theme),
        }
    }
}

impl Share {
    /// In one row, or in two with the bar in the second.
    fn draw(
        self,
        canvas: &mut Canvas<'_>,
        row: Rect,
        (names, values): (u16, u16),
        theme: &ThemePalette,
    ) {
        let Self {
            name,
            fraction,
            color,
            value,
            ..
        } = self;
        let filled = Fill::Shares(vec![Segment { fraction, color }]);
        let style = Style::new().fg(color);
        if row.height > 1 {
            let top = Rect { height: 1, ..row };
            write_between(canvas, top, &[name], &[Span::styled(value, style)]);
            let bar = Rect {
                y: row.y + 1,
                height: 1,
                ..row
            };
            draw_bar(canvas, bar, &filled, theme);
            return;
        }
        canvas.write(row, &name.content, name.style);
        let width = row.width.saturating_sub(names + values).min(MOST_SHARE);
        let bar = Rect {
            x: row.x + names.min(row.width),
            width,
            ..row
        };
        draw_bar(canvas, bar, &filled, theme);
        let after = bar.right() + SHARE_GAP;
        let after = Rect {
            x: after,
            width: row.right().saturating_sub(after),
            ..row
        };
        canvas.write(after, &value, style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stage::at_rest;

    /// A long value stands under itself, not under its name.
    #[test]
    fn a_fact_goes_on_under_its_value() {
        let theme = ThemePalette::dark();
        let told = |text| Told::new(text, theme.text_style(), theme);
        let mut section = Section::new(vec![Span::raw("facts")], 40);
        section.fact(
            "waiting",
            &told("chrome 63×, nvidia-smi 20×, 3 more"),
            theme,
        );
        section.fact("nothing", &told(""), theme);
        assert_eq!(section.least(), 4);
        let area = Rect::new(0, 0, 40, 4);
        let screen = at_rest(area, |canvas| section.draw(canvas, area, false, theme));
        assert!(screen.row(1).contains("waiting     chrome 63×,"));
        assert!(
            screen.row(2).contains("│            nvidia-smi") || screen.row(2).contains("3 more")
        );
        assert!(!screen.contains("nothing"), "{}", screen.text());
    }

    /// The part with the most of it has the longest bar, in its color.
    #[test]
    fn a_share_is_a_bar_in_the_color_of_its_part() {
        let theme = ThemePalette::dark();
        let mut section = Section::new(vec![Span::raw("shares")], 60);
        let color = theme.subject_style(crate::theme::Subject::Power);
        let half = (0.5, theme.subject_color(crate::theme::Subject::Power));
        section.share(Span::styled("power supply", color), half, "50%".to_owned());
        let area = Rect::new(0, 0, 60, 3);
        let screen = at_rest(area, |canvas| section.draw(canvas, area, false, theme));
        let row = screen.row(1);
        assert!(row.contains("power supply") && row.contains("50%"), "{row}");
        let filled = (0..60)
            .filter(|x| Some(screen[(*x, 1)].fg) == color.fg)
            .count();
        assert!((25..=50).contains(&filled), "{filled} of {row}");
    }

    /// One blank row stands between two parts: none where the panel ends
    /// there, and no second one where all entries stand apart.
    #[test]
    fn a_blank_row_between_two_parts_stands_once() {
        let parts = || {
            let mut section = Section::new(vec![Span::raw("suspects")], 40);
            for name in ["bar", "clue"] {
                section.part();
                for row in 1..=3 {
                    section.row(vec![Span::raw(format!("{name} {row}"))]);
                }
            }
            section
        };
        assert_eq!((parts().least(), parts().airy()), (9, 13));
        let area = Rect::new(0, 0, 40, 13);
        let theme = ThemePalette::dark();
        let shown = at_rest(area, |canvas| parts().draw(canvas, area, true, theme));
        for (row, text) in [(1, "bar 1"), (5, "bar 3"), (7, "clue 1"), (11, "clue 3")] {
            assert!(shown.row(row).contains(text), "{}", shown.text());
        }
        for rows in [5, 6] {
            let (start, rest) = parts().split(rows);
            assert_eq!((start.least(), rest.unwrap().least()), (5, 5), "{rows}");
        }
    }

    /// What is alike stands under each other, names at the left of their
    /// column and figures at the right; a table that is too wide is none.
    #[test]
    fn the_columns_of_a_table_are_aligned() {
        let theme = ThemePalette::dark();
        let style = theme.text_style();
        let name = |name: &str| Cell::name(name.to_owned(), style);
        let figures = |figures: &str| Cell::figures(figures, style);
        let heads = || vec![Cell::default(), figures("CPU")];
        let rows = || {
            vec![
                vec![name("blender"), figures("98 %"), name("GPU 0")],
                vec![name("sh"), figures("5 %")],
            ]
        };
        let titled = |columns| Section::new(vec![Span::raw("programs")], columns);
        let mut section = titled(30);
        assert!(!section.table(heads(), Vec::new()));
        assert!(section.is_empty());
        assert!(section.table(heads(), rows()));
        // A blank row between entries is none of a table's.
        assert_eq!((section.least(), section.airy()), (5, 5));
        let area = Rect::new(0, 0, 30, 5);
        let screen = at_rest(area, |canvas| section.draw(canvas, area, false, theme));
        let shown = [1, 2, 3].map(|row| screen.row(row));
        let shown = shown.each_ref().map(|row| row.trim_matches('│').trim_end());
        assert_eq!(
            shown,
            ["          CPU", "blender  98 %  GPU 0", "sh        5 %"]
        );
        assert!(!titled(19).table(heads(), rows()));
    }

    /// A table that goes on in another panel has its heads there too.
    #[test]
    fn a_table_that_goes_on_has_its_heads_again() {
        let style = Style::new();
        let mut section = Section::new(vec![Span::raw("cores")], 30);
        let rows = (0..9).map(|core| vec![Cell::name(format!("CPU {core}"), style)]);
        let heads = vec![Cell::name("core".to_owned(), style)];
        assert!(section.table(heads, rows.collect()));
        let texts = |section: &Section| {
            let lines = section.lines.iter().map(|line| match &line.row {
                Row::Text(row) => row.iter().map(|it| it.content.as_ref()).collect(),
                _ => String::new(),
            });
            let lines = lines.map(|line| line.trim_end().to_owned());
            lines.collect::<Vec<_>>()
        };
        let (start, rest) = section.split(7);
        assert_eq!(texts(&start), ["core", "CPU 0", "CPU 1", "CPU 2", "CPU 3"]);
        let (middle, rest) = rest.unwrap().split(6);
        assert_eq!(texts(&middle), ["core", "CPU 4", "CPU 5", "CPU 6"]);
        assert_eq!(texts(&rest.unwrap()), ["core", "CPU 7", "CPU 8"]);
    }

    /// Shares are there to be compared: they stand close, and their bars
    /// grow in no panel.
    #[test]
    fn shares_stand_close_whatever_room_there_is() {
        let theme = ThemePalette::dark();
        let half = (0.5, theme.warning);
        let mut section = Section::new(vec![Span::raw("suspects")], 40);
        section.share(Span::raw("GPU"), half, "50%".to_owned());
        section.share(Span::raw("CPU"), half, "50%".to_owned());
        assert_eq!((section.least(), section.airy()), (4, 4));
        // Nor does a gauge in a panel that is too wide for it.
        let mut section = Section::new(vec![Span::raw("limits")], 120);
        section.gauge(Span::raw("GPU 0"), half, "150 of 300 W".to_owned());
        assert_eq!((section.least(), section.airy()), (3, 3));
    }

    /// With room to spare a gauge is as wide as the panel, under its name
    /// and its figure, and entries stand apart; what goes on with an entry
    /// does not.
    #[test]
    fn gauges_get_a_row_of_their_own_where_there_is_room() {
        let theme = ThemePalette::dark();
        let mut section = Section::new(vec![Span::raw("limits")], 40);
        let half = (0.5, theme.warning);
        section.gauge(Span::raw("GPU 0"), half, "150 of 300 W".to_owned());
        section.under(vec![Span::raw("  was 360 W")]);
        section.gauge(Span::raw("GPU 1"), half, "50 of 100 W".to_owned());
        assert_eq!((section.least(), section.airy()), (5, 8));
        let rows = |height| {
            let area = Rect::new(0, 0, 40, height);
            let is_airy = section.airy() <= height;
            let section = section.clone();
            let screen = at_rest(area, |canvas| section.draw(canvas, area, is_airy, theme));
            (1..height - 1).map(|y| screen.row(y)).collect::<Vec<_>>()
        };
        let dense = rows(7);
        assert!(dense[0].contains("▆") && dense[0].contains("150 of 300 W"));
        assert!(dense[2].contains("GPU 1"), "{dense:?}");
        let roomy = rows(8);
        assert!(roomy[0].starts_with("│GPU 0 "), "{roomy:?}");
        assert!(roomy[0].ends_with("150 of 300 W│"), "{roomy:?}");
        assert_eq!(roomy[1].matches('▆').count(), 38, "{roomy:?}");
        assert!(roomy[2].contains("was 360 W"), "{roomy:?}");
        assert_eq!(roomy[3].trim_matches('│').trim(), "", "{roomy:?}");
        assert!(roomy[4].contains("GPU 1"), "{roomy:?}");
    }
}
