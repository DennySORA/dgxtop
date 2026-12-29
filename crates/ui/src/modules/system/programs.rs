//! Who worked at a time (D-187): a program a row, and under each other what
//! each used of the CPUs, of the RAM and of the GPUs.

use ratatui::style::Style;
use ratatui::text::Span;

use super::sections::{Cell, Section};
use super::words::Told;
use crate::format::{clean, display_width, truncate_middle};
use crate::theme::{Subject, ThemePalette};

/// Between two things that a line tells.
const BETWEEN: &str = " · ";
/// A name is cut to no fewer columns: one shorter names nothing.
const LEAST_NAME: usize = 10;

/// What a line of the recorder tells: `blender 42 · CPU 209 % · RAM 4.2 GiB
/// · GPU 0 20 % 3.7 GiB`.
#[derive(Debug, Default, PartialEq, Eq)]
struct Program<'a> {
    name: &'a str,
    pid: &'a str,
    cpu: &'a str,
    ram: &'a str,
    /// Each with its name, its load and its memory.
    gpus: Vec<(&'a str, &'a str, &'a str)>,
}

impl<'a> Program<'a> {
    /// `None` of a line that tells something else.
    fn of(line: &'a str) -> Option<Self> {
        let mut told = line.split(BETWEEN);
        let (name, pid) = told.next()?.rsplit_once(' ')?;
        let mut program = Self {
            name,
            pid,
            ..Self::default()
        };
        for used in told {
            if let Some(cpu) = used.strip_prefix("CPU ") {
                program.cpu = cpu;
            } else if let Some(ram) = used.strip_prefix("RAM ") {
                program.ram = ram;
            } else {
                program.gpus.push(gpu(used)?);
            }
        }
        Some(program)
    }
}

/// `GPU 0`, `20 %` and `3.7 GiB` of `GPU 0 20 % 3.7 GiB`; either of the two
/// figures may be missing.
fn gpu(used: &str) -> Option<(&str, &str, &str)> {
    let number = used.strip_prefix("GPU ")?;
    let end = number.find(' ').unwrap_or(number.len()) + "GPU ".len();
    let (name, figures) = used.split_at_checked(end)?;
    let figures = figures.trim_start();
    let (load, memory) = match figures.find('%') {
        Some(sign) => figures.split_at_checked(sign + 1)?,
        None => ("", figures),
    };
    Some((name, load, memory.trim_start()))
}

/// Puts `programs` into `section`: as a table with the columns there is room
/// for, or where there is none as the lines they are.
pub(super) fn tell(section: &mut Section, programs: &[String], theme: &ThemePalette) {
    let lines: Vec<String> = programs.iter().map(|line| clean(line)).collect();
    let known: Option<Vec<Program<'_>>> = lines.iter().map(|line| Program::of(line)).collect();
    let known = known.unwrap_or_default();
    let longest = known.iter().map(|program| display_width(program.name));
    let longest = longest.max().unwrap_or(0);
    let columns = |name, has_pid| Columns {
        name,
        has_pid,
        has_cpu: known.iter().any(|program| !program.cpu.is_empty()),
        has_ram: known.iter().any(|program| !program.ram.is_empty()),
    };
    let narrower = (LEAST_NAME..longest).rev().map(|name| columns(name, false));
    let mut layouts = [columns(longest, true), columns(longest, false)]
        .into_iter()
        .chain(narrower);
    let is_table = layouts.any(|columns| {
        let rows = known.iter().map(|it| columns.cells(it, theme));
        section.table(columns.heads(theme), rows.collect())
    });
    if !is_table {
        for line in &lines {
            section.told(Vec::new(), &Told::new(line, theme.text_style(), theme));
        }
    }
}

/// The columns of a table before those of the GPUs, whose cells say
/// themselves what they are of.
#[derive(Debug, Clone, Copy)]
struct Columns {
    /// The most columns that a name takes.
    name: usize,
    has_pid: bool,
    has_cpu: bool,
    has_ram: bool,
}

impl Columns {
    fn heads(self, theme: &ThemePalette) -> Vec<Cell> {
        let head = |name, subject| Cell::figures(name, theme.subject_style(subject));
        self.row([
            Cell::default(),
            Cell::figures("pid", theme.muted_style()),
            head("CPU", Subject::Cpu),
            head("RAM", Subject::Memory),
        ])
    }

    fn cells(self, program: &Program<'_>, theme: &ThemePalette) -> Vec<Cell> {
        let figures = |text: &str| Cell::figures(text, theme.text_style());
        let name = truncate_middle(program.name, self.name);
        let mut row = self.row([
            Cell::name(name, theme.text_style()),
            Cell::figures(program.pid, theme.muted_style()),
            figures(program.cpu),
            figures(program.ram),
        ]);
        for (gpu, load, memory) in &program.gpus {
            let color = Style::new().fg(theme.part_color(gpu));
            row.push(Cell {
                name: vec![Span::styled((*gpu).to_owned(), color)],
                ..figures(load)
            });
            row.push(figures(memory));
        }
        row
    }

    /// Those of `cells` that this table has.
    fn row(self, cells: [Cell; 4]) -> Vec<Cell> {
        let has = [true, self.has_pid, self.has_cpu, self.has_ram];
        let cells = cells.into_iter().zip(has);
        cells
            .filter_map(|(cell, has)| has.then_some(cell))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;

    use super::*;
    use crate::stage::at_rest;

    const LINES: [&str; 4] = [
        "render 2333227 · CPU 98 % · RAM 0.4 GiB · GPU 1 91 % 0.3 GiB",
        "web content 42 · CPU 209 % · RAM 27.9 GiB · GPU 0 9.3 GiB",
        "a_program_with_a_long_name 7 · CPU 0 % · RAM 1.8 GiB",
        "both 9 · GPU 0 20 % 3.7 GiB · GPU 1 8 % 0.1 GiB",
    ];

    fn told(lines: &[&str], columns: u16) -> Vec<String> {
        let theme = ThemePalette::dark();
        let mut section = Section::new(vec![Span::raw("programs")], columns);
        let lines: Vec<String> = lines.iter().map(|line| (*line).to_owned()).collect();
        tell(&mut section, &lines, theme);
        let area = Rect::new(0, 0, columns, section.least());
        let screen = at_rest(area, |canvas| section.draw(canvas, area, false, theme));
        let rows = (1..area.height - 1).map(|row| screen.row(row));
        rows.map(|row| row.trim_matches('│').trim_end().to_owned())
            .collect()
    }

    /// Whatever a program lacks, the figures of the others stay in their
    /// columns.
    #[test]
    fn what_is_alike_stands_under_each_other() {
        assert_eq!(
            told(&LINES, 110),
            [
                "                                pid    CPU       RAM",
                "render                      2333227   98 %   0.4 GiB  GPU 1 91 %  0.3 GiB",
                "web content                      42  209 %  27.9 GiB  GPU 0       9.3 GiB",
                "a_program_with_a_long_name        7    0 %   1.8 GiB",
                "both                              9                   GPU 0 20 %  3.7 GiB  \
                 GPU 1 8 %  0.1 GiB",
            ]
        );
    }

    /// The number of a process says the least, then a long name is cut; with
    /// no room for a table the lines wrap.
    #[test]
    fn a_narrow_panel_leaves_out_what_says_the_least() {
        let first = &LINES[..3];
        let rows = told(first, 72);
        assert!(rows[0].ends_with("CPU       RAM"), "{rows:?}");
        assert!(
            rows[3].starts_with("a_program_with_a_long_name    0 %"),
            "{rows:?}"
        );
        let rows = told(first, 58);
        assert!(rows[1].starts_with("render "), "{rows:?}");
        assert!(
            rows[3].contains('…') && rows[3].contains("  0 %   1.8 GiB"),
            "{rows:?}"
        );
        let rows = told(first, 40);
        assert!(rows[0].starts_with("render 2333227 · CPU 98 %"), "{rows:?}");
        assert!(rows.len() > first.len(), "{rows:?}");
    }

    #[test]
    fn a_line_that_tells_something_else_stays_as_it_is() {
        assert_eq!(told(&["nothing"], 60), ["nothing"]);
        let odd = "python 42 · NPU 3 %";
        assert_eq!(told(&[odd, LINES[0]], 90), [odd, LINES[0]]);
        assert_eq!(told(&[], 60), [""; 0]);
        assert_eq!(gpu("GPU 3"), Some(("GPU 3", "", "")));
    }
}
