//! The table of the processes that use a GPU.
//!
//! Columns (D-66): GPU, PID, USER, TYPE (compute `C`, graphics `G` or both,
//! as `nvidia-smi` prints them, D-54), CPU%, GPU util, GPU memory, CPU
//! memory (the resident set), NAME, set apart by `│` and as wide as the
//! drawn rows need. While a listed process encodes or decodes video, ENC
//! and DEC follow the GPU util: the shares of the GPU's video encoder and
//! decoder each process used (D-139); the table is as it was without them
//! while those engines rest. A tracked process's name follows a `■` in its
//! color (D-64), so the table names the colors of the memory bars and
//! charts. The selected row is marked with `▶` (not only by color): `K`
//! ends the process drawn so, `Enter` opens its history.

use dgxtop_core::canonical::GpuUsageKind;
use dgxtop_core::view::{ProcessGpuView, ProcessRowView, ProcessesView};
use ratatui::layout::Rect;

use super::Show;
use super::figures::NOT_READ;
use super::gpu::busiest_gpu;
use crate::format::{
    CellTone, NOT_AVAILABLE, clean, format_optional_bytes, format_optional_percent,
};
use crate::num::{mark, saturate_u16};
use crate::scene::{Canvas, Hit, Sky};
use crate::state::ProcessList;
use crate::theme::ThemePalette;
use crate::widgets::{
    Column, RowCursor, Table, TableCell, draw_empty_panel, draw_panel, light_row, note_on_border,
    say,
};
use std::fmt::Write as _;

/// The most rows the northern lights rise over under the table.
const SKY_ROWS: u16 = 18;

const SELECTION_MARKER: &str = "▶";
/// The keys acting on this table, at the right of its title (D-70), the
/// fullest that fits first; then `z`, which shows it alone on the Overview
/// or everything again (D-121).
const PROCESS_KEY_FORMS: [&str; 5] = [
    "j/k/↑/↓ select · Enter history · s sort · r reverse · g GPU filter · / filter · K terminate · F9 kill",
    "j/k select · Enter history · s sort · r reverse · g GPU · / filter · K end · F9 kill",
    "Enter history · s sort · r reverse · g GPU · / filter · K end · F9 kill",
    "Enter history · s sort · / filter · K end · F9 kill",
    "Enter history · K end",
];
/// A tracked process's color, before its name (D-64).
const COLOR_SWATCH: &str = "■";
/// Columns of the table, shown or not.
const COLUMN_COUNT: usize = 13;
/// `ENC` and `DEC` in [`COLUMNS`]: withdrawn while no listed process
/// encodes or decodes video (D-139), and shown only in room the other
/// columns do not want ([`table_of`]).
const VIDEO_COLUMNS: [usize; 2] = [7, 8];

/// The GPU first (D-66), then identity, type and CPU use, GPU use, the
/// memory on the CPU side and the name. Minimum widths fit one GPU's
/// values; [`table_of`] widens a column to what the rows show.
const COLUMNS: [Column; COLUMN_COUNT] = [
    Column::left("", 1, 255),
    Column::left("GPU", 3, 100).attached(),
    Column::right("PID", 7, 98),
    Column::left("USER", 4, 40),
    Column::left("TYPE", 4, 45),
    Column::right("CPU%", 5, 80),
    Column::right("GPU%", 5, 85),
    Column::right("ENC", 5, 30),
    Column::right("DEC", 5, 30),
    Column::right("GPU MEM", 8, 70),
    Column::right("CPU MEM", 8, 60),
    Column::left("", 1, 97),
    Column::left("NAME", 10, 96).flexible().attached(),
];

/// The rows it takes: enough for every GPU process, so a short list leaves
/// its rows to the GPU panel, and no filter moves the panels while it is
/// typed. Borders, header, its rule and one row per process (D-100).
pub(crate) fn rows(show: &Show<'_>) -> u16 {
    let view = show.model.modules.processes.as_deref();
    let rows = view.map_or(1, |view| saturate_u16(view.rows.len()));
    rows.max(1).saturating_add(4)
}

pub(crate) fn draw(canvas: &mut Canvas<'_>, area: Rect, show: &Show<'_>) {
    let theme = show.theme;
    let Some(view) = show.model.modules.processes.as_deref() else {
        draw_empty_panel(canvas, area, "GPU Processes", NOT_READ, theme);
        return;
    };
    let list = &show.ui.processes;
    let title = title_text(list);
    let zoom = if show.ui.zoomed { "z back" } else { "z zoom" };
    let forms = PROCESS_KEY_FORMS.map(|keys| format!("{keys} · {zoom}"));
    let forms: Vec<&str> = forms.iter().map(String::as_str).collect();
    let inner = draw_panel(canvas, area, &title, &forms, theme);
    if inner.is_empty() {
        return;
    }
    let mut rows = RowCursor::new(inner);
    let listed = list.rows(view);
    if listed.is_empty() {
        if let Some(row) = rows.next_row() {
            say(canvas, row, &empty_text(list), theme);
        }
    } else if let Some(window) = draw_table(canvas, &mut rows, (list, &listed), theme) {
        let text = status_text(view, list, window);
        note_on_border(canvas, area, &text, theme);
    }
    if let Some(blank) = rows.rest() {
        canvas.sky(Sky {
            area: blank,
            reach: SKY_ROWS,
            load: mark(busiest_gpu(show.model)),
            ground: theme.surface,
            hues: theme.brand,
            meteors: false,
        });
    }
}

/// The table in the first of `rows`: its header and as many of the `listed`
/// processes as fit; the ones it shows.
fn draw_table(
    canvas: &mut Canvas<'_>,
    rows: &mut RowCursor,
    (list, listed): (&ProcessList, &[&ProcessRowView]),
    theme: &ThemePalette,
) -> Option<Window> {
    let header = rows.next_row()?;
    // The rule needs a row besides the header and two processes.
    let rule = (rows.remaining() >= 3).then(|| rows.next_row()).flatten();
    let selected = list.selected.as_ref();
    let at = listed.iter().position(|row| Some(&row.key) == selected);
    let window = Window::around(at, listed.len(), usize::from(rows.remaining()));
    let body = rows.take(saturate_u16(window.shown))?;
    let drawn: Vec<(&ProcessRowView, bool, [TableCell; COLUMN_COUNT])> = listed
        .iter()
        .skip(window.first)
        .take(window.shown)
        .map(|row| {
            let selected = selected == Some(&row.key);
            (*row, selected, row_cells(row, selected, list, theme))
        })
        .collect();
    let video = listed.iter().any(|row| uses_video(list, row));
    let cells: Vec<&[TableCell]> = drawn.iter().map(|(_, _, cells)| &cells[..]).collect();
    let table = table_of(&cells, video, body.width.saturating_sub(1), theme);
    table.draw_header(canvas, header, &[]);
    if let Some(rule) = rule {
        table.draw_divider(canvas, rule);
    }
    let mut lines = RowCursor::new(body);
    for (row, selected, cells) in drawn {
        let Some(rect) = lines.next_row() else { break };
        let style = selected.then(|| theme.chosen_style());
        table.draw_row(canvas, rect, &cells, style);
        if selected {
            light_row(canvas, rect, "process", theme);
        }
        canvas.hit(rect, Hit::Process(row.key.clone()));
    }
    draw_scrollbar(canvas, body, window, theme);
    Some(window)
}

/// Whether the process uses the video engines of a GPU it is listed for.
fn uses_video(list: &ProcessList, row: &ProcessRowView) -> bool {
    let busy = |share: Option<f64>| share.is_some_and(|share| share > 0.0);
    list.gpus_of(row)
        .any(|gpu| busy(gpu.encoder_percent) || busy(gpu.decoder_percent))
}

/// Which rows of the list are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window {
    first: usize,
    shown: usize,
    /// All the rows there are.
    count: usize,
}

impl Window {
    /// The `room` rows around the selected one, `at`, which stays in the
    /// middle but at both ends of the list.
    fn around(at: Option<usize>, count: usize, room: usize) -> Self {
        let first = at.map_or(0, |at| at.saturating_sub(room / 2));
        Self {
            first: first.min(count.saturating_sub(room)),
            shown: count.min(room),
            count,
        }
    }
}

fn title_text(list: &ProcessList) -> String {
    let mut title = "GPU Processes".to_owned();
    let arrow = if list.ascending { "▲" } else { "▼" };
    write!(title, " · sort {} {arrow}", list.sort.label()).unwrap_or_default();
    // The filter's label is the GPU's own (`GPU 0`).
    if let Some((_, label)) = &list.gpu {
        write!(title, " · {}", clean(label)).unwrap_or_default();
    }
    if !list.filter.is_empty() {
        write!(title, " · filter \"{}\"", clean(list.filter.text())).unwrap_or_default();
    }
    title
}

fn empty_text(list: &ProcessList) -> String {
    if !list.filter.is_empty() {
        format!(
            "no processes match filter \"{}\"",
            clean(list.filter.text())
        )
    } else if let Some((_, label)) = &list.gpu {
        format!("no processes on {}", clean(label))
    } else {
        "no process is using a GPU".to_owned()
    }
}

/// A value for each of a process's GPUs: `45.0%,n/a`.
fn joined(gpus: &[&ProcessGpuView], text: impl Fn(&ProcessGpuView) -> String) -> String {
    let texts: Vec<String> = gpus.iter().map(|gpu| text(gpu)).collect();
    texts.join(",")
}

/// `C`, `G` or `C+G`: the contexts a process holds on a GPU.
const fn usage_code(usage: GpuUsageKind) -> &'static str {
    match usage {
        GpuUsageKind::Compute => "C",
        GpuUsageKind::Graphics => "G",
        GpuUsageKind::ComputeAndGraphics => "C+G",
        GpuUsageKind::Unknown => NOT_AVAILABLE,
    }
}

/// `GPU 0` → `0` inside the GPU column (its header already says GPU).
fn short_gpu_label(label: &str) -> String {
    let label = clean(label);
    label
        .strip_prefix("GPU ")
        .map_or_else(|| label.clone(), str::to_owned)
}

/// The table of `rows` in `width` columns: each column as wide as its title
/// and the widest of its cells, a process on several GPUs listing a value
/// for each. `ENC` and `DEC` show while a listed process uses the `video`
/// engines, and take only the room no other column wants (D-139): both
/// whole, every other column as wide as its rows need or as it is without
/// them, else neither. The table so never loses a column or a character to
/// them, and a share is never cut into another figure.
fn table_of<'a>(
    rows: &[&[TableCell]],
    video: bool,
    width: u16,
    theme: &'a ThemePalette,
) -> Table<'a> {
    let table = |video: bool| {
        let columns: [Column; COLUMN_COUNT] = std::array::from_fn(|index| {
            let resting = VIDEO_COLUMNS.contains(&index) && !video;
            COLUMNS[index]
                .widened(index, rows.iter().copied())
                .withdrawn(resting)
        });
        Table::ruled(&columns, width, theme)
    };
    let without = table(false);
    if !video {
        return without;
    }
    let with_video = table(true);
    let whole = VIDEO_COLUMNS
        .iter()
        .all(|column| with_video.is_whole(*column));
    if whole && with_video.keeps(&without) {
        with_video
    } else {
        without
    }
}

fn row_cells(
    row: &ProcessRowView,
    selected: bool,
    list: &ProcessList,
    theme: &ThemePalette,
) -> [TableCell; COLUMN_COUNT] {
    let gpus: Vec<&ProcessGpuView> = list.gpus_of(row).collect();
    let marker = if selected { SELECTION_MARKER } else { "" };
    let missing = theme.tone_style(CellTone::Missing);
    let numeric = |text: String| {
        let style = if text == NOT_AVAILABLE {
            missing
        } else {
            theme.text_style()
        };
        TableCell::new(text, style)
    };
    [
        TableCell::new(marker, theme.title_style()),
        gpu_cell(&gpus, theme),
        TableCell::new(row.key.pid.to_string(), theme.label_style()),
        TableCell::new(clean(&row.user), theme.label_style()),
        numeric(joined(&gpus, |gpu| usage_code(gpu.usage).to_owned())),
        numeric(format_optional_percent(row.cpu_percent)),
        numeric(joined(&gpus, |gpu| {
            format_optional_percent(gpu.utilization_percent)
        })),
        numeric(joined(&gpus, |gpu| {
            format_optional_percent(gpu.encoder_percent)
        })),
        numeric(joined(&gpus, |gpu| {
            format_optional_percent(gpu.decoder_percent)
        })),
        numeric(joined(&gpus, |gpu| format_optional_bytes(gpu.memory_bytes))),
        numeric(format_optional_bytes(row.rss_bytes)),
        swatch_cell(row, theme),
        TableCell::new(clean(&row.name), theme.text_style()),
    ]
}

/// `0,1`: the number of each GPU the process uses, in the GPU's color
/// (D-123), the commas in gray, which no GPU's color is near.
fn gpu_cell(gpus: &[&ProcessGpuView], theme: &ThemePalette) -> TableCell {
    let parts = gpus.iter().enumerate().flat_map(|(position, gpu)| {
        let separator = (position > 0).then(|| (",".to_owned(), None));
        let number = (
            short_gpu_label(&gpu.gpu_label),
            theme.gpu_label_color(&gpu.gpu_label),
        );
        separator.into_iter().chain([number])
    });
    TableCell::of_parts(parts, theme.label_style())
}

/// `■` in the process's color when it is tracked, kept on the selected
/// row, else nothing.
fn swatch_cell(row: &ProcessRowView, theme: &ThemePalette) -> TableCell {
    row.color_slot.map_or_else(
        || TableCell::new("", theme.text_style()),
        |slot| TableCell::colored(COLOR_SWATCH, theme.process_color(slot)),
    )
}

/// What the table's `window` does not show: that the list goes on or was
/// cut, and that the selected process is gone.
fn status_text(view: &ProcessesView, list: &ProcessList, window: Window) -> String {
    let Window {
        first,
        shown,
        count,
    } = window;
    let mut parts = Vec::new();
    if count > shown {
        parts.push(format!("rows {}–{} of {count}", first + 1, first + shown));
    }
    if view.truncated {
        parts.push("list truncated at the process limit".to_owned());
    }
    if let Some(key) = &list.selected
        && !view.rows.iter().any(|row| row.key == *key)
    {
        parts.push(format!("the selected pid {} has ended", key.pid));
    }
    parts.join(" · ")
}

/// Where the window lies in a list longer than it, on the right border of
/// `body`.
fn draw_scrollbar(canvas: &mut Canvas<'_>, body: Rect, window: Window, theme: &ThemePalette) {
    if body.is_empty() || window.count <= window.shown {
        return;
    }
    let height = usize::from(body.height);
    let start = window.first * height / window.count;
    let length = (window.shown * height / window.count).max(1);
    for (index, y) in (body.top()..body.bottom()).enumerate() {
        let (symbol, style) = if (start..start + length).contains(&index) {
            ("┃", theme.title_style())
        } else {
            ("│", theme.muted_style())
        };
        canvas
            .buffer_mut()
            .set_string(body.right() - 1, y, symbol, style);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dgxtop_core::commands::ViewKind;
    use dgxtop_core::identity::ProcessKey;

    use super::*;
    use crate::stage::Screen;
    use crate::state::UiState;
    use crate::test_fixtures::{drawn, processes_view, view_model};

    /// Position of the swatch column in [`COLUMNS`].
    const SWATCH_COLUMN: usize = 11;

    fn shown_with(view: ProcessesView, ui: &UiState, size: (u16, u16)) -> Screen {
        let mut model = view_model(ViewKind::Overview, 1);
        model.modules.processes = Some(Arc::new(view));
        drawn(&model, ui, size, draw)
    }

    fn shown(view: ProcessesView, size: (u16, u16)) -> Screen {
        shown_with(view, &UiState::default(), size)
    }

    fn selecting(key: &ProcessKey) -> UiState {
        let mut ui = UiState::default();
        ui.processes.selected = Some(key.clone());
        ui
    }

    /// The border tells what the table leaves out, and nothing while it
    /// shows everything.
    #[test]
    fn the_border_tells_only_what_the_table_leaves_out() {
        let border = |view: ProcessesView, ui: &UiState| {
            let screen = shown_with(view, ui, (120, 12));
            screen.row(11).trim_matches(['╰', '╯', '─', ' ']).to_owned()
        };
        assert_eq!(border(processes_view(3), &UiState::default()), "");
        let mut long = processes_view(412);
        assert_eq!(border(long.clone(), &UiState::default()), "rows 1–8 of 412");
        long.truncated = true;
        assert_eq!(
            border(long, &UiState::default()),
            "rows 1–8 of 412 · list truncated at the process limit"
        );
        let gone = processes_view(5).rows.pop().unwrap().key;
        assert_eq!(
            border(processes_view(3), &selecting(&gone)),
            format!("the selected pid {} has ended", gone.pid)
        );
        // One that a filter hides runs on.
        let mut ui = selecting(&processes_view(3).rows[1].key);
        ui.processes.filter.paste("python");
        assert_eq!(border(processes_view(3), &ui), "");
    }

    /// The selected process stays in sight wherever it is in the list, and
    /// a click selects the row it lands on.
    #[test]
    fn the_selected_process_stays_in_sight() {
        let view = processes_view(40);
        for index in [0, 20, 39] {
            let key = &view.rows[index].key;
            let screen = shown_with(view.clone(), &selecting(key), (120, 12));
            let area = screen.area_of(&Hit::Process(key.clone())).unwrap();
            assert!(screen.row(area.y).contains("▶ 0"), "{index}");
            assert_eq!(screen.rows().join("").matches('▶').count(), 1);
        }
    }

    /// The panels do not move while a filter is typed: the table keeps the
    /// rows of the whole list.
    #[test]
    fn a_filter_and_a_gpu_narrow_the_table_in_place() {
        let mut ui = UiState::default();
        ui.processes.filter.paste("python");
        let screen = shown_with(processes_view(9), &ui, (150, 14));
        assert!(screen.row(0).contains("filter \"python\""));
        assert!(screen.contains("python3") && !screen.contains("worker"));
        ui.processes.filter.paste("9");
        let none = shown_with(processes_view(9), &ui, (150, 14));
        assert!(none.contains("no processes match filter \"python9\""));
        let mut ui = UiState::default();
        let model = {
            let mut model = view_model(ViewKind::Overview, 1);
            model.modules.processes = Some(Arc::new(processes_view(9)));
            model
        };
        let height = |ui: &UiState| {
            rows(&Show {
                model: &model,
                ui,
                theme: ThemePalette::dark(),
            })
        };
        let whole = height(&ui);
        // The first GPU, then the second, which one process uses.
        ui.processes.next_gpu(&processes_view(9));
        ui.processes.next_gpu(&processes_view(9));
        assert_eq!(height(&ui), whole);
        let screen = shown_with(processes_view(9), &ui, (150, 14));
        assert!(screen.row(0).contains(" · GPU 1"));
        assert!(screen.contains("│ C+G  │") && !screen.contains("worker"));
    }

    /// A tracked process's name follows a swatch in its color, also on the
    /// selected row; an untracked one has none.
    #[test]
    fn a_tracked_process_names_its_color_before_its_name() {
        let theme = ThemePalette::dark();
        let mut view = processes_view(2);
        view.rows[0].color_slot = Some(1);
        let list = ProcessList::default();
        let cells = row_cells(&view.rows[0], true, &list, theme);
        assert_eq!(cells[SWATCH_COLUMN].text, COLOR_SWATCH);
        assert_eq!(cells[SWATCH_COLUMN].style.fg, Some(theme.process_color(1)));
        let untracked = row_cells(&view.rows[1], false, &list, theme);
        assert_eq!(untracked[SWATCH_COLUMN].text, "");
        let ui = selecting(&view.rows[0].key);
        let screen = shown_with(view, &ui, (120, 6));
        let swatch = (0..120)
            .find(|x| screen[(*x, 3)].symbol() == COLOR_SWATCH)
            .expect("the selected row draws its swatch");
        assert_eq!(screen[(swatch, 3)].fg, theme.process_color(1));
        assert_ne!(screen[(swatch, 3)].bg, screen[(swatch, 4)].bg, "lit");
    }

    /// Each GPU a process uses reads in its color (D-123), which the row's
    /// style does not repaint; the commas between them keep the column's.
    #[test]
    fn each_gpu_a_process_uses_reads_in_its_color() {
        let theme = ThemePalette::dark();
        let view = processes_view(3);
        let mut list = ProcessList::default();
        let cells = row_cells(&view.rows[0], true, &list, theme);
        assert_eq!(cells[1].text, "0,1");
        assert_eq!(cells[1].style, theme.label_style());
        assert_eq!(cells[1].colors(), [theme.gpu_color(0), theme.gpu_color(1)]);
        list.next_gpu(&view);
        let filtered = row_cells(&view.rows[0], false, &list, theme);
        assert_eq!(filtered[1].text, "0");
        assert_eq!(filtered[1].colors(), [theme.gpu_color(0)]);
    }

    /// The GPU leads (D-66), CPU% follows the type, the host memory is
    /// `CPU MEM`; columns are as wide as what they show and set apart by
    /// `│`, the swatch kept beside its name.
    #[test]
    fn the_table_leads_with_the_gpu_and_sets_its_columns_apart() {
        let view = processes_view(2);
        let ui = selecting(&view.rows[0].key);
        let screen = shown_with(view, &ui, (120, 6));
        let header = screen.row(1);
        let titles = [
            "GPU ", "PID", "USER", "TYPE", "CPU%", "GPU%", "GPU MEM", "CPU MEM", "NAME",
        ];
        let at: Vec<Option<usize>> = titles.iter().map(|title| header.find(title)).collect();
        assert!(at.iter().all(Option::is_some), "{header}");
        assert!(at.is_sorted(), "{header}");
        // No process encodes or decodes: no ENC or DEC column (D-139).
        assert!(!header.contains("ENC") && !header.contains("DEC"));
        assert_eq!(header.matches(" │ ").count(), 8, "{header}");
        assert!(screen.row(2).contains("─┼─"), "{}", screen.row(2));
        let first = screen.row(3);
        let bars = |line: &str| -> Vec<usize> {
            let marks = line.chars().enumerate();
            marks
                .filter(|(_, mark)| *mark == '│')
                .map(|(x, _)| x)
                .collect()
        };
        assert_eq!(bars(&header), bars(&first), "aligned:\n{header}\n{first}");
        for part in [
            "▶ 0,1 │    4242 │ 1000 │ C,C+G │ 12.5% │ ",
            " │ 45.0%,n/a │ 10.0 GiB,2.0 GiB │ ",
            " │   python3 ",
        ] {
            assert!(first.contains(part), "{part} in {first}");
        }
    }

    /// Two processes, the first encoding on its first GPU, whose decoder
    /// rests.
    fn transcoding_view() -> ProcessesView {
        let mut view = processes_view(2);
        view.rows[0].gpus[0].encoder_percent = Some(35.0);
        view.rows[0].gpus[0].decoder_percent = Some(0.0);
        view
    }

    /// While a listed process encodes or decodes video, each row shows the
    /// share of the GPU's encoder and decoder it used, after its GPU util
    /// (D-139): the driver's 0 % as 0 %, an unsampled share as `n/a`, one
    /// value per GPU.
    #[test]
    fn encoder_and_decoder_shares_show_while_an_engine_is_busy() {
        let screen = shown(transcoding_view(), (150, 7));
        let header = screen.row(1);
        let titles = ["GPU%", "ENC", "DEC", "GPU MEM"];
        let at: Vec<Option<usize>> = titles.iter().map(|title| header.find(title)).collect();
        assert!(at.iter().all(Option::is_some) && at.is_sorted(), "{header}");
        assert_eq!(header.matches(" │ ").count(), 10, "{header}");
        let first = " │ 45.0%,n/a │ 35.0%,n/a │ 0.0%,n/a │ 10.0 GiB,2.0 GiB │ ";
        assert!(screen.row(3).contains(first), "{}", screen.row(3));
        // A process the driver sampled nothing of.
        let second = " │      5.0% │       n/a │      n/a │ ";
        assert!(screen.row(4).contains(second), "{}", screen.row(4));
        // Listed for its other GPU alone, the encoding is out of the table.
        let mut ui = UiState::default();
        ui.processes.next_gpu(&transcoding_view());
        ui.processes.next_gpu(&transcoding_view());
        let other = shown_with(transcoding_view(), &ui, (150, 7));
        assert!(!other.row(1).contains("ENC"), "{}", other.row(1));
    }

    /// With the video engines at rest the table is as it was without them.
    #[test]
    fn resting_video_engines_leave_the_table_as_it_was() {
        let mut view = processes_view(2);
        view.rows[0].gpus[0].encoder_percent = Some(0.0);
        view.rows[0].gpus[0].decoder_percent = Some(0.0);
        let plain = shown(processes_view(2), (150, 7));
        assert_eq!(shown(view, (150, 7)).text(), plain.text());
    }

    /// ENC and DEC take only the room no other column wants: at every
    /// width they stand both whole beside columns as wide as without them,
    /// or the table is the one of resting engines, never a cut share.
    #[test]
    fn the_video_columns_take_only_room_no_other_column_wants() {
        let view = transcoding_view();
        let list = ProcessList::default();
        let theme = ThemePalette::dark();
        let cells = view.rows.iter();
        let cells: Vec<[TableCell; COLUMN_COUNT]> = cells
            .map(|row| row_cells(row, false, &list, theme))
            .collect();
        let cells: Vec<&[TableCell]> = cells.iter().map(|cells| &cells[..]).collect();
        let widths = |table: &Table<'_>| -> Vec<Option<u16>> {
            (0..COLUMN_COUNT).map(|at| table.width_of(at)).collect()
        };
        let (mut shown_at, mut hidden_at) = (Vec::new(), Vec::new());
        for width in 20..220_u16 {
            let table = table_of(&cells, true, width, theme);
            let without = table_of(&cells, false, width, theme);
            let shown = VIDEO_COLUMNS.map(|column| table.width_of(column).is_some());
            assert_eq!(shown[0], shown[1], "{width}: both or neither");
            assert_eq!(without.width_of(VIDEO_COLUMNS[0]), None, "{width}: at rest");
            if shown[0] {
                assert!(table.keeps(&without), "{width}: a column lost room");
                shown_at.push(width);
            } else {
                assert_eq!(widths(&table), widths(&without), "{width}");
                hidden_at.push(width);
            }
        }
        // Narrow tables keep their columns; wide ones add the two.
        let narrowest = shown_at.first().copied().expect("shown on a wide table");
        assert!(!hidden_at.is_empty() && hidden_at.iter().all(|width| *width < narrowest));
    }

    /// A gray rule sets the header apart, and every process takes one row,
    /// with no blank row between two (D-100).
    #[test]
    fn each_process_takes_one_row_with_no_blank_row_between() {
        let rows_of = |screen: &Screen| -> Vec<u16> {
            let rows = (0..10).filter(|y| screen.row(*y).contains("│ 1000 │"));
            rows.collect()
        };
        let few = shown(processes_view(3), (120, 10));
        assert_eq!(rows_of(&few), [3, 4, 5], "{}", few.text());
        let packed = shown(processes_view(6), (120, 10));
        assert_eq!(rows_of(&packed), [3, 4, 5, 6, 7, 8]);
        let more = shown(processes_view(7), (120, 10));
        assert_eq!(rows_of(&more), [3, 4, 5, 6, 7, 8]);
        assert!(
            more.row(9).ends_with(" rows 1–6 of 7 ─╯"),
            "{}",
            more.text()
        );
    }

    #[test]
    fn the_type_column_names_each_gpus_contexts() {
        let view = processes_view(2);
        let list = ProcessList::default();
        let cells = |row: usize| row_cells(&view.rows[row], false, &list, ThemePalette::dark());
        assert_eq!(cells(0)[4].text, "C,C+G");
        assert_eq!(cells(1)[4].text, "G");
        assert_eq!(usage_code(GpuUsageKind::Unknown), NOT_AVAILABLE);
    }
}
