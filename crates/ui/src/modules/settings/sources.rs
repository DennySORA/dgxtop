//! Where the readings come from (D-91): each reader with what it reads, the
//! process it runs in, whether it answers and, where it does not, why and
//! what happens next.

use dgxtop_core::reading::AdapterId;
use dgxtop_core::view::{ReaderState, ReaderStatus};
use ratatui::layout::Rect;
use ratatui::style::Style;

use super::Show;
use crate::format::{clean, counted, format_age, format_countdown_ms};
use crate::num::saturate_u16;
use crate::scene::{Canvas, Meteors, Sky};
use crate::theme::ThemePalette;
use crate::widgets::{Column, RowCursor, Table, TableCell, draw_panel, say};

const SOURCE: Column = Column::left("SOURCE", 10, 100);
const STATE: Column = Column::left("STATE", 10, 99);
const PROCESS: Column = Column::right("PROCESS", 7, 50);
const LAST_ANSWER: Column = Column::right("LAST ANSWER", 11, 90);
/// Gives way where what is wrong needs its room.
const READS: Column = Column::left("READS", 20, 40).prefer(52);
const DETAIL: Column = Column::left("DETAIL", 10, 95).flexible();

/// Rows of the panel that are no source: its borders, the header of the
/// table and the line under that.
const FRAME_ROWS: usize = 4;
/// The most rows the northern lights rise over.
const SKY_ROWS: u16 = 12;
const NANOS_PER_MILLI: u64 = 1_000_000;

/// The rows it takes: one for each source, or one that says there is none.
pub(super) fn rows(readers: &[ReaderStatus]) -> u16 {
    saturate_u16(readers.len().max(1) + FRAME_ROWS)
}

pub(super) fn draw(canvas: &mut Canvas<'_>, area: Rect, readers: &[ReaderStatus], show: &Show<'_>) {
    let theme = show.theme;
    let inner = draw_panel(canvas, area, "Data sources", &[], theme);
    let mut rows = RowCursor::new(inner);
    if readers.is_empty() {
        if let Some(row) = rows.next_row() {
            say(canvas, row, "no source has answered yet", theme);
        }
    } else {
        draw_table(canvas, &mut rows, readers, show);
    }
    if let Some(blank) = rows.rest() {
        canvas.sky(Sky {
            area: blank,
            reach: SKY_ROWS,
            load: 0.0,
            ground: theme.surface,
            hues: theme.brand,
            meteors: Meteors::Rare,
        });
    }
}

fn draw_table(
    canvas: &mut Canvas<'_>,
    rows: &mut RowCursor,
    readers: &[ReaderStatus],
    show: &Show<'_>,
) {
    let theme = show.theme;
    let now_ns = show.model.generated_boot_ns;
    let mut next_row = || rows.next_row().map(indented);
    let (Some(header), Some(divider)) = (next_row(), next_row()) else {
        return;
    };
    let cells: Vec<[TableCell; 6]> = readers
        .iter()
        .map(|reader| cells(reader, now_ns, theme))
        .collect();
    let widened = |column: Column, index| {
        let rows = cells.iter().map(<[TableCell; 6]>::as_slice);
        column.widened(index, rows)
    };
    // A column that has nothing to say now leaves its room to the others.
    let in_process = readers.iter().all(|reader| reader.pid.is_none());
    let all_well = readers.iter().all(|reader| !reader.state.is_unwell());
    let columns = [
        SOURCE,
        widened(STATE, 1),
        PROCESS.withdrawn(in_process),
        LAST_ANSWER,
        READS,
        widened(DETAIL, 5).withdrawn(all_well),
    ];
    let table = Table::ruled(&columns, header.width, theme);
    table.draw_header(canvas, header, &[]);
    table.draw_divider(canvas, divider);
    for cells in &cells {
        let Some(row) = next_row() else { break };
        table.draw_row(canvas, row, cells, None);
    }
}

/// `row` without its first column, so the table stands under the headings
/// of the form.
const fn indented(row: Rect) -> Rect {
    Rect {
        x: row.x + 1,
        width: row.width.saturating_sub(1),
        ..row
    }
}

fn cells(reader: &ReaderStatus, now_ns: u64, theme: &ThemePalette) -> [TableCell; 6] {
    let color = match reader.state {
        ReaderState::Off | ReaderState::Starting => theme.text_dim,
        ReaderState::Healthy => theme.success,
        ReaderState::Failing | ReaderState::Restarting => theme.warning,
        ReaderState::Stuck => theme.danger,
    };
    // One without a process of its own reads inside this program.
    let process = reader.pid.map_or_else(
        || TableCell::new("dgxtop", theme.muted_style()),
        |pid| TableCell::new(pid.to_string(), theme.label_style()),
    );
    [
        TableCell::new(reader.adapter.name(), theme.text_style()),
        TableCell::new(
            format!("● {}", reader.state.label()),
            Style::new().fg(color),
        ),
        process,
        TableCell::new(last_answer(reader, now_ns), theme.label_style()),
        TableCell::new(reads(reader.adapter), theme.label_style()),
        TableCell::new(trouble(reader, now_ns), Style::new().fg(theme.warning)),
    ]
}

const fn reads(adapter: AdapterId) -> &'static str {
    match adapter {
        AdapterId::Procfs => "CPU, memory, disks and processes, from the kernel",
        AdapterId::Hwmon => "temperature and power of the CPU, heat of the drives",
        AdapterId::Thermal => "the thermal zones of the kernel",
        AdapterId::Powercap => "the energy the CPU has used",
        AdapterId::Nvml => "the GPUs, through NVIDIA's driver",
        AdapterId::Network => "the network interfaces",
        AdapterId::Filesystem => "the room on the mounted filesystems",
        AdapterId::Replay => "a recording",
    }
}

/// How long ago it answered last, `never` before the first time.
fn last_answer(reader: &ReaderStatus, now_ns: u64) -> String {
    reader.last_answer_ns.map_or_else(
        || "never".to_owned(),
        |answer| format_age(now_ns.saturating_sub(answer) / NANOS_PER_MILLI),
    )
}

/// `starts again in 7s · 3 answers missed · the driver did not answer`:
/// what is wrong with a reader that does not answer as it should.
fn trouble(reader: &ReaderStatus, now_ns: u64) -> String {
    if !reader.state.is_unwell() {
        return String::new();
    }
    let left = reader.restarts_at_ns.and_then(|at| at.checked_sub(now_ns));
    let restart = left.filter(|left| *left > 0).map(|left| {
        let left = format_countdown_ms(left.div_ceil(NANOS_PER_MILLI));
        format!("starts again in {left}")
    });
    let missed = usize::try_from(reader.missed).unwrap_or(usize::MAX);
    let missed = (missed > 0).then(|| format!("{} missed", counted(missed, "answer")));
    let why = reader.detail.as_deref().map(clean);
    let parts: Vec<String> = [restart, missed, why].into_iter().flatten().collect();
    parts.join(" · ")
}

#[cfg(test)]
mod tests {
    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::view::SettingsView;

    use super::*;
    use crate::state::UiState;
    use crate::test_fixtures;

    const SECOND: u64 = 1_000_000_000;

    /// What is wrong is told in full, in the owner's pane too; while nothing
    /// is, no column stands for it.
    #[test]
    fn a_row_tells_how_a_reader_does() {
        let table = |readers: Vec<ReaderStatus>| {
            let mut model = test_fixtures::view_model(ViewKind::Settings, 1);
            model.modules.settings = Some(SettingsView { readers }.into());
            test_fixtures::drawn(
                &model,
                &UiState::default(),
                (136, 8),
                |canvas, area, show| {
                    let view = show.model.modules.settings.as_deref().unwrap();
                    draw(canvas, area, &view.readers, show);
                },
            )
        };
        let screen = table(test_fixtures::reader_statuses());
        for (name, told) in [
            (
                "nvml",
                "● broke, starts again soon │    5000 │       never │ starts again in 7s · ",
            ),
            (
                "procfs",
                "● healthy                  │  dgxtop │      3s ago │",
            ),
        ] {
            let row = screen.row(screen.row_of(name).unwrap());
            assert!(row.contains(told), "{row}");
        }
        assert!(screen.contains("3 answers missed · the driver did not answer"));
        let well = table(vec![ReaderStatus::starting(AdapterId::Nvml)]);
        assert!(well.contains("the GPUs, through NVIDIA's driver"));
        assert!(!well.contains("PROCESS") && !well.contains("DETAIL"));
    }

    #[test]
    fn the_last_answer_is_an_age_or_never() {
        let now = 100 * SECOND;
        for (answer, expected) in [
            (None, "never"),
            (Some(97 * SECOND), "3s ago"),
            (Some(now), "<1s ago"),
            // One stamped after the frame's clock is not a negative age.
            (Some(now + SECOND), "<1s ago"),
        ] {
            let reader = ReaderStatus {
                last_answer_ns: answer,
                ..ReaderStatus::starting(AdapterId::Procfs)
            };
            assert_eq!(last_answer(&reader, now), expected);
        }
    }

    #[test]
    fn a_reader_that_broke_counts_down_to_its_next_start() {
        let now = 100 * SECOND;
        let broke = |restarts_at_ns| ReaderStatus {
            restarts_at_ns,
            ..test_fixtures::reader_statuses()[0].clone()
        };
        let why = "3 answers missed · the driver did not answer";
        for (restart, expected) in [
            (None, why.to_owned()),
            (Some(107 * SECOND), format!("starts again in 7s · {why}")),
            // Part of a second left still shows a second, never 0s.
            (Some(now + 1), format!("starts again in 1s · {why}")),
            (Some(now), why.to_owned()),
        ] {
            assert_eq!(trouble(&broke(restart), now), expected);
        }
        // What went wrong before it answered again is over.
        let healthy = ReaderStatus {
            state: ReaderState::Healthy,
            ..broke(Some(107 * SECOND))
        };
        assert_eq!(trouble(&healthy, now), "");
    }
}
