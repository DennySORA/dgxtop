//! Tests of the history's pages.

use std::collections::BTreeSet;
use std::sync::Arc;

use dgxtop_core::bars::BarSize;
use dgxtop_core::commands::ViewKind;
use dgxtop_core::process_history::{EndCause, GpuFigure, RunMetric};
use dgxtop_core::view::{
    DiskHistory, HISTORY_PANEL_GAP, HistoryView, ProcessHistoryView, ViewModel,
};
use ratatui::style::Color;

use super::{ARROW_SCROLL_KEYS, draw, history_gpus, recorded_notes, scroll_tails};
use crate::scene::Hit;
use crate::stage::Screen;
use crate::state::UiState;
use crate::test_fixtures::{self, drawn, history_view, process_history_view, view_model};
use crate::theme::ThemePalette;
use crate::views::{Look, Tab};

fn on(tab: Tab) -> UiState {
    test_fixtures::on(tab).1
}

/// The page of the run the fixture has open.
fn on_the_run() -> UiState {
    let mut ui = on(Tab::ProcessHistory);
    ui.history.run = Some(process_history_view().runs[0].key.clone());
    ui.history.opened_from = Some(Look::default());
    ui
}

fn model_of(charts: Option<HistoryView>, runs: Option<ProcessHistoryView>) -> ViewModel {
    let mut model = view_model(ViewKind::History, 1);
    model.modules.history = charts.map(Arc::new);
    model.modules.process_history = runs.map(Arc::new);
    model
}

fn shown_runs(runs: &ProcessHistoryView, ui: &UiState, size: (u16, u16)) -> Screen {
    drawn(
        &model_of(Some(history_view()), Some(runs.clone())),
        ui,
        size,
        draw,
    )
}

/// The opened run's page `page` of `view`.
fn run_page_of(view: &ProcessHistoryView, page: usize, size: (u16, u16)) -> Screen {
    let mut ui = on_the_run();
    ui.pages[Tab::ProcessHistory as usize] = page;
    shown_runs(view, &ui, size)
}

/// Every page of `view`'s opened run.
fn run_pages_of(view: &ProcessHistoryView, size: (u16, u16)) -> Vec<Screen> {
    let below = run_page_of(view, 0, size).scene.pages.below;
    (0..=below)
        .map(|page| run_page_of(view, page, size))
        .collect()
}

/// The text colors of `needle`'s first character wherever it shows.
fn colors_of(screen: &Screen, needle: &str) -> Vec<Color> {
    let mut colors = Vec::new();
    for (y, row) in (0..).zip(screen.rows()) {
        for (at, _) in row.match_indices(needle) {
            let x = u16::try_from(row.get(..at).unwrap().chars().count()).unwrap();
            colors.push(screen[(x, y)].fg);
        }
    }
    colors
}

/// Where each of `labels` first stands in `text`; they must follow one
/// another in it.
fn assert_in_order(text: &str, labels: &[&str]) {
    let places: Vec<Option<usize>> = labels.iter().map(|label| text.find(label)).collect();
    assert!(places.iter().all(Option::is_some), "{places:?}: {text}");
    assert!(places.is_sorted(), "{places:?}: {text}");
}

/// Each GPU the History names is in its color (D-123): the picker's chips,
/// the runs' GPUs in the list, an opened run's identity line, its GPU
/// panel's title and the labels of its GPU strips; a run marked for
/// deletion keeps its GPUs in the warning color.
#[test]
fn the_history_names_each_gpu_in_its_color() {
    let theme = ThemePalette::dark();
    let runs = process_history_view();
    let draw = |ui: &UiState| shown_runs(&runs, ui, (213, 70));
    let (first, second) = (theme.gpu_color(0), theme.gpu_color(1));
    let gpu_page = draw(&on(Tab::GpuHistory));
    assert_eq!(colors_of(&gpu_page, " GPU 0 · GB10 "), vec![first]);
    assert_eq!(colors_of(&gpu_page, " GPU 1 · GB10 "), vec![second]);
    // The whole machine's temperature and power strips of each GPU.
    let machine = draw(&on(Tab::OverviewHistory));
    assert_eq!(colors_of(&machine, " GPU 0┤"), vec![first, first]);
    assert_eq!(colors_of(&machine, " GPU 1┤"), vec![second, second]);
    assert_eq!(colors_of(&machine, " GPU 0 · GB10 ").len(), 0);
    let mut listed = on(Tab::ProcessHistory);
    let list = draw(&listed);
    // The ended run on GPU 0, the training on GPU 0 and GPU 1.
    assert_eq!(colors_of(&list, "GPU 0 · GB10"), vec![first, first]);
    assert_eq!(colors_of(&list, "GPU 1 · GB10"), vec![second]);
    listed.history.marked = BTreeSet::from([runs.runs[1].key.clone()]);
    let marked = draw(&listed);
    assert_eq!(
        colors_of(&marked, "GPU 0 · GB10, GPU 1 · GB10"),
        vec![theme.warning]
    );
    assert_eq!(colors_of(&marked, "GPU 1 · GB10"), vec![theme.warning]);
    let page = draw(&on_the_run());
    // The identity line and the GPU panel's title.
    assert_eq!(colors_of(&page, "GPU 0 · GB10"), vec![first, first]);
    for label in ["util 0", "mem 0"] {
        assert_eq!(colors_of(&page, label), vec![first], "{label}");
    }
    // The run under the cursor keeps its process's swatch color too, as in
    // the process table (D-64).
    let mut standing = on(Tab::ProcessHistory);
    standing.history.stand_on(1, &runs.runs);
    let cursor = draw(&standing);
    assert_eq!(colors_of(&cursor, "■"), vec![theme.process_color(0)]);
}

/// On a tall terminal each strip's legend has its last value, mean and
/// peak, and the bars take the Overview History's level colors (D-77): the
/// run's busiest minutes red against their scale.
#[test]
fn a_tall_run_page_has_full_legends_and_level_colors() {
    let width = 213;
    let screen = run_page_of(&process_history_view(), 0, (width, 70));
    let text = screen.text();
    for entry in ["last ", "avg ", "max "] {
        assert!(text.contains(entry), "missing {entry}: {text}");
    }
    assert!(!text.contains("now "), "an ended run has no now: {text}");
    // The whole strip down to the memory's: below 50 % is green only at its
    // foot (D-87).
    let strip = screen.row_of("│util 0┤").unwrap()..screen.row_of("│ mem 0┤").unwrap();
    let theme = ThemePalette::dark();
    let colors: Vec<Color> = strip
        .flat_map(|y| (0..width / 2).map(move |x| (x, y)))
        .map(|cell| screen[cell].fg)
        .collect();
    assert!(colors.contains(&theme.level_color(1.0)), "{text}");
    let mut low = (0..30).map(|percent| theme.level_color(f64::from(percent) / 100.0));
    assert!(low.any(|low| colors.contains(&low)), "{text}");
}

/// The Process History list (D-76): the runs in the order the history
/// gives (the running ones first, D-115), in local time, with each run's
/// figures and how it ended.
#[test]
fn the_process_history_lists_the_runs_in_order() {
    let ui = on(Tab::ProcessHistory);
    let list = shown_runs(&process_history_view(), &ui, (120, 30));
    let text = list.text();
    assert!(list.row(0).contains("Process History"), "{text}");
    assert!(list.row(0).contains("Enter open"), "{text}");
    assert!(list.row(1).contains("STARTED") && list.row(1).contains("STATUS"));
    let killed = list.row_of("ComfyUI/main").unwrap();
    let training = list.row_of("acme_llm.train").unwrap();
    assert!(killed < training, "in the history's order: {text}");
    let (killed, training) = (list.row(killed), list.row(training));
    assert!(killed.contains("10-04 09:00"), "UTC+8: {killed}");
    assert!(killed.contains("SIGKILL by dgxtop"), "{killed}");
    assert!(training.contains("running"), "{training}");
    assert!(
        training.contains("GPU 0 · GB10, GPU 1 · GB10"),
        "{training}"
    );
    let mut empty = process_history_view();
    empty.runs.clear();
    empty.opened = None;
    let empty = shown_runs(&empty, &ui, (120, 30));
    assert!(empty.contains("no GPU process was seen yet"));
    let nothing = drawn(&model_of(None, None), &ui, (120, 30), draw);
    assert!(nothing.contains("no readings yet"));
}

/// An opened run whose charts would squeeze their strips past their legends
/// shows them on pages (D-112) under its fixed top (D-116): the same header
/// and bar sizes on every page, then a divider joined to the panel's
/// borders that says the page, what the next holds and the keys turning
/// pages. A tall panel keeps one page under a bare divider.
#[test]
fn a_runs_charts_go_on_pages_under_its_fixed_top() {
    // The title, the identity line, four rows of details, the bar sizes,
    // then the divider.
    const DIVIDER: usize = 7;
    let view = process_history_view();
    let first = run_page_of(&view, 0, (213, 34));
    let (rows, text) = (first.rows(), first.text());
    assert!(!rows[0].contains("page"), "the divider names them: {text}");
    assert!(rows[DIVIDER - 1].contains(" auto "), "{text}");
    let divider = &rows[DIVIDER];
    assert!(divider.starts_with('├') && divider.ends_with('┤'), "{text}");
    assert!(
        divider.ends_with(
            "─ page 1 of 2 · next: Power · whole GPU, Temperature · whole GPU, Disk, Network · host  j/k/↑/↓ page ┤"
        ),
        "{text}"
    );
    assert!(text.contains("folder   /home/u/code/ComfyUI"), "{text}");
    assert!(text.contains("Memory · 128 GiB ─"), "{text}");
    assert!(text.contains("Tasks ─"), "{text}");
    assert!(!text.contains("Disk ─"), "{text}");
    assert_eq!(text.matches("last ").count(), 10, "every strip: {text}");
    assert_eq!((first.scene.pages.above, first.scene.pages.below), (0, 1));
    let second = run_page_of(&view, 1, (213, 34));
    let (turned, text) = (second.rows(), second.text());
    assert_eq!(turned[..DIVIDER], rows[..DIVIDER], "the top stays: {text}");
    assert!(
        turned[DIVIDER].ends_with("─ page 2 of 2  j/k/↑/↓ page ┤"),
        "{text}"
    );
    for title in [
        "│Power · whole GPU ─",
        "Temperature · whole GPU ─",
        "Network · host ─",
    ] {
        assert!(text.contains(title), "{title}: {text}");
    }
    assert_eq!((second.scene.pages.above, second.scene.pages.below), (1, 0));
    let past = run_page_of(&view, 9, (213, 34));
    assert_eq!(past.rows(), turned, "the last page at most");
    let tall = run_page_of(&view, 0, (213, 60));
    let (divider, text) = (tall.row(7), tall.text());
    assert!(!text.contains("page 1 of"), "{text}");
    assert!(divider.starts_with("├───") && divider.ends_with("───┤"));
    assert!(divider.trim_matches(['├', '─', '┤']).is_empty(), "{text}");
    assert_eq!(tall.scene.pages.below, 0);
}

/// On a screen too short for its header a run is named in one line over its
/// charts; what the header says stands on the pages after them, and no chart
/// is out of reach.
#[test]
fn a_short_screen_shows_all_of_a_run_on_pages() {
    let view = process_history_view();
    for size in [(40, 8), (60, 18), (80, 14)] {
        let first = run_page_of(&view, 0, size);
        let text = first.text();
        assert!(first.row(1).contains("PID"), "{size:?}\n{text}");
        assert!(first.contains("CPU · "), "{size:?}\n{text}");
        let pages = first.scene.pages.below + 1;
        let shown: Vec<Screen> = (0..pages)
            .map(|page| run_page_of(&view, page, size))
            .collect();
        let bottom = shown[pages - 1].rows().pop().unwrap();
        assert!(bottom.contains(&format!("{pages} of {pages}")), "{bottom}");
        for words in ["self", "rss", "swap", "files", "tx", "started", "command"] {
            let told = shown.iter().any(|page| page.contains(words));
            assert!(told, "{words} at {size:?}");
        }
    }
}

/// Panics unless every band of a two-column `page` holds a panel at the
/// right too.
fn assert_bands_pair(page: &Screen, place: &str) {
    let panel = (page.cells.area.width - 2 - HISTORY_PANEL_GAP) / 2;
    let right = usize::from(1 + panel + HISTORY_PANEL_GAP);
    let rows: Vec<Vec<char>> = page
        .rows()
        .iter()
        .map(|row| row.chars().collect())
        .collect();
    // A band's title row: a title and its rule at the left.
    let titles = rows.iter().filter(|row| {
        let left: String = row[1..right].iter().collect();
        left.starts_with(char::is_alphanumeric) && left.contains(" ─")
    });
    for row in titles {
        assert!(row[right].is_alphanumeric(), "{place}: {}", page.text());
    }
}

/// Two panels a band, a run's panels pair up to the last on every page
/// (D-117): no band leaves the right half of the panel empty. Those of a run
/// without swap all fit one page of 213×41 (a panel 213×39), and so has it
/// no strip of nothing but zeros.
#[test]
fn a_runs_panels_pair_up_on_every_page() {
    let view = process_history_view();
    for size in [(213, 39), (213, 37), (213, 30), (213, 60), (160, 37)] {
        for (index, page) in run_pages_of(&view, size).iter().enumerate() {
            assert_bands_pair(page, &format!("{size:?} page {}", index + 1));
        }
    }
    let mut unswapped = view;
    let mut charts = unswapped.opened.as_mut().unwrap().charts.iter_mut();
    let swap = charts
        .find(|chart| chart.metric == RunMetric::Swap)
        .unwrap();
    swap.means = vec![Some(0.0); swap.means.len()];
    (swap.mean, swap.peak) = (Some(0.0), Some(0.0));
    let fitting = run_pages_of(&unswapped, (213, 39));
    let text = fitting[0].text();
    assert_eq!(fitting.len(), 1, "{text}");
    assert!(text.contains("child┤") && !text.contains("swap┤"), "{text}");
    assert!(text.contains("max 140 W"), "of the whole GPU: {text}");
}

/// A run whose open files dgxtop cannot read, another user's (D-77), lets
/// that strip go from its Tasks panel: no chart stands without data, and
/// the panels still pair up (D-117).
#[test]
fn a_run_without_open_files_shows_no_empty_chart() {
    let mut view = process_history_view();
    let detail = view.opened.as_mut().unwrap();
    let mut charts = detail.charts.iter_mut();
    let files = charts.find(|chart| chart.metric == RunMetric::OpenFiles);
    let files = files.unwrap();
    files.means.clear();
    (files.mean, files.peak) = (None, None);
    for size in [(213, 39), (160, 37), (120, 30)] {
        for (index, page) in run_pages_of(&view, size).iter().enumerate() {
            let place = format!("{size:?} page {}: {}", index + 1, page.text());
            assert!(!page.contains("last n/a"), "an empty chart: {place}");
            assert!(!page.contains("files┤"), "{place}");
            if size.0 >= 152 {
                assert_bands_pair(page, &place);
            }
        }
    }
}

/// The GPU panel shows each GPU the run used, in the order it first used
/// them (D-120): its utilization there, else the GPU's own (`dev`) where
/// the driver sampled no process (GB10), then its memory there. A run
/// recorded before the GPUs were kept apart shows the sums.
#[test]
fn a_runs_gpu_panel_shows_each_gpu_it_used() {
    let mut view = process_history_view();
    let gpus = vec!["GPU 1".to_owned(), "GPU 0".to_owned()];
    view.runs[0].gpus.clone_from(&gpus);
    view.runs[0].gpu_names = vec![
        "NVIDIA GeForce RTX 3060".to_owned(),
        "NVIDIA GeForce RTX 5080".to_owned(),
    ];
    let detail = view.opened.as_mut().unwrap();
    detail.info.gpus = gpus;
    let mut charts = detail.charts.iter();
    let recorded = charts.find(|chart| chart.metric == RunMetric::Gpu0Memory);
    let recorded = recorded.unwrap().means.clone();
    for chart in &mut detail.charts {
        match chart.metric.gpu_slot() {
            Some((1, GpuFigure::Utilization)) => chart.means.clear(),
            Some((1, _)) => chart.means.clone_from(&recorded),
            _ => {}
        }
    }
    let text = run_page_of(&view, 0, (213, 60)).text();
    assert_in_order(&text, &["│util 1┤", "│ mem 1┤", "│ dev 0┤", "│ mem 0┤"]);
    assert!(
        text.contains("│GPU 1 · RTX 3060, GPU 0 · RTX 5080 ─"),
        "{text}"
    );
    assert!(
        !text.contains("util 0┤"),
        "GPU 0 sampled no process: {text}"
    );
    let mut older = process_history_view();
    for chart in &mut older.opened.as_mut().unwrap().charts {
        if chart.metric.gpu_slot().is_some() {
            chart.means.clear();
        }
    }
    let text = run_page_of(&older, 0, (213, 60)).text();
    for label in ["│GPU · 120 GiB ─", "│  util┤", "│memory┤"] {
        assert!(text.contains(label), "{label}: {text}");
    }
    // A run on more than four GPUs adds the sums over all of them.
    let mut wide = process_history_view();
    wide.runs[0].gpus = (0..6).map(|gpu| format!("GPU {gpu}")).collect();
    wide.runs[0].gpu_names = vec!["NVIDIA GB10".to_owned(); 6];
    let detail = wide.opened.as_mut().unwrap();
    for chart in &mut detail.charts {
        if chart.metric.gpu_slot().is_some() {
            chart.means.clone_from(&recorded);
        }
    }
    let text = run_page_of(&wide, 0, (213, 90)).text();
    assert_in_order(&text, &["│ mem 3┤", "│util Σ┤", "│ mem Σ┤"]);
    assert!(text.contains(", GPU 3 · GB10, +2 ─"), "{text}");
}

/// The marked runs carry a mark and the warning color (D-108).
#[test]
fn marked_runs_carry_a_mark() {
    let view = process_history_view();
    let mut ui = on(Tab::ProcessHistory);
    ui.history.marked = BTreeSet::from([view.runs[0].key.clone()]);
    let list = shown_runs(&view, &ui, (120, 10));
    let marked = list.row(list.row_of("ComfyUI/main").unwrap());
    assert!(marked.starts_with("│✓"), "{marked}");
    let other = list.row(list.row_of("acme_llm.train").unwrap());
    assert!(!other.contains('✓'), "{other}");
    let warning = ThemePalette::dark().warning;
    assert_eq!(colors_of(&list, "ComfyUI/main"), vec![warning]);
}

/// The keys at the right of the title: the fullest set that fits the
/// width, down to the deletion and Enter (D-108).
#[test]
fn the_title_keys_fit_the_width() {
    let view = process_history_view();
    // Tall enough for an opened run's charts on one page.
    let title_row = |ui: &UiState, width: u16| shown_runs(&view, ui, (width, 80)).row(0);
    let list = on(Tab::ProcessHistory);
    for (width, keys) in [
        (
            120,
            "j/k/↑/↓ select · g/G top/end · Space mark · a all · d delete · / filter · Enter open",
        ),
        (
            90,
            "g top · Space mark · a all · d delete · / filter · Enter open",
        ),
        (70, "Space mark · d delete · / filter · Enter open"),
        (60, "Space mark · d delete · Enter open"),
    ] {
        let row = title_row(&list, width);
        assert!(row.contains(keys), "{width}: {row}");
    }
    assert!(!title_row(&list, 50).contains("delete"), "no room for any");
    let run = on_the_run();
    for (width, keys) in [
        (
            120,
            "h/l/←/→ bar · Enter back · e command · y copy · d delete",
        ),
        (
            85,
            "h/l/←/→ bar · Enter back · e command · y copy · d delete",
        ),
        (82, "h/l bar · Enter back · e command · y copy · d delete"),
        (75, "h/l bar · Enter back · y copy · d delete"),
        (60, "Enter back · d delete"),
    ] {
        let row = title_row(&run, width);
        assert!(row.contains(keys), "{width}: {row}");
    }
    assert!(!title_row(&run, 46).contains("delete"), "no room for any");
    // Its charts on pages: the divider names the keys turning them, the
    // title the same keys as on one page; no key switches the run (D-116).
    let paged = run_page_of(&view, 0, (213, 37)).row(0);
    assert!(
        paged.ends_with(" h/l/←/→ bar · Enter back · e command · y copy · d delete ╮"),
        "{paged}"
    );
    assert!(!paged.contains("next") && !paged.contains("page"));
}

/// The GPU History of a host of two GPUs: the bar-size row's picker marks
/// the GPU its panels show, each chip a target, and the frame tells the
/// bands above and below (D-107, D-148).
#[test]
fn the_gpu_history_shows_the_gpu_picked_from_the_band_scrolled_to() {
    let history = history_view();
    let gpus = history_gpus(&history);
    let mut ui = on(Tab::GpuHistory);
    ui.pick_gpu(Some(gpus[1].entity_id.clone()));
    ui.pages[Tab::GpuHistory as usize] = 1;
    // Rows for two of the GPU's four panels.
    let screen = drawn(&model_of(Some(history), None), &ui, (116, 10), draw);
    let (rows, text) = (screen.rows(), screen.text());
    assert!(rows[0].contains("↑/↓ GPU"), "{text}");
    let choices = " GPU Overview  GPU 0 · GB10  GPU 1 · GB10 ";
    assert!(rows[1].contains(choices), "{text}");
    assert!(!rows[1].contains("panel"), "{text}");
    // Its panels scroll: a divider says what is above and below (D-116).
    assert!(rows[2].starts_with('├') && rows[2].ends_with('┤'), "{text}");
    assert!(rows[2].contains("─ 1 panel above · "), "{text}");
    assert!(
        rows[2].ends_with(" below  PgUp/PgDn/^U/^D scroll ┤"),
        "{text}"
    );
    assert!(!text.contains("GPU utilization"), "scrolled past: {text}");
    for title in ["GPU memory ─", "GPU temperature ─"] {
        assert!(text.contains(title), "{title}: {text}");
    }
    // Nothing of the whole machine is on a GPU's page (D-148).
    for machine in ["CPU utilization", "Memory used", "Disk", "Network"] {
        assert!(!text.contains(machine), "{machine}: {text}");
    }
    for gpu in gpus {
        assert!(screen.area_of(&Hit::Gpu(gpu.entity_id)).is_some());
    }
    assert_eq!(screen.scene.pages.above, 1);
    assert!(screen.scene.pages.below > 0, "{text}");
}

/// Until a GPU is picked the page shows all of them side by side (D-173),
/// and once the picked one is gone the first; a host of one GPU has nothing
/// to pick, and one without a GPU says so. A narrow page names in its title
/// what it shows.
#[test]
fn the_gpu_history_shows_every_gpu_until_one_is_picked() {
    let history = history_view();
    let gpus = history_gpus(&history);
    let sized = |history: &HistoryView, picked: Option<&str>, size| {
        let mut ui = on(Tab::GpuHistory);
        ui.pick_gpu(picked.map(Into::into));
        drawn(&model_of(Some(history.clone()), None), &ui, size, draw)
    };
    let page = |history: &HistoryView, picked| sized(history, picked, (120, 40));
    let lit = |screen: &Screen| {
        let mut lights = screen.scene.lights.iter();
        lights
            .find(|light| light.of == "gpu")
            .map(|light| light.area)
    };
    let screen = page(&history, None);
    assert_eq!(lit(&screen), screen.area_of(&Hit::EveryGpu));
    let memories = ["80G┤", "64G┤"].map(|scale| screen.contains(scale));
    assert_eq!(memories, [true; 2], "{}", screen.text());
    let screen = page(&history, Some("gpu:gone"));
    let first = Hit::Gpu(gpus[0].entity_id.clone());
    assert_eq!(lit(&screen), screen.area_of(&first));
    assert!(screen.contains("80G┤") && !screen.contains("64G┤"));
    let second = gpus[1].entity_id.as_str();
    for (picked, title) in [
        (None, "GPU History · GPU Overview ─"),
        (Some(second), "GPU History · GPU 1 · GB10 ─"),
    ] {
        let narrow = sized(&history, picked, (80, 22));
        assert!(narrow.row(0).contains(title), "{}", narrow.row(0));
        assert!(!page(&history, picked).row(0).contains(title));
    }
    let mut one = history;
    one.charts
        .retain(|chart| chart.series.entity != gpus[0].entity_id);
    let screen = page(&one, None);
    assert!(screen.contains("64G┤"), "GPU 1's memory");
    assert_eq!(colors_of(&screen, " GPU 1 · GB10 "), Vec::<Color>::new());
    assert!(!screen.row(0).contains("GPU ╮"), "{}", screen.row(0));
    one.charts
        .retain(|chart| chart.series.entity != gpus[1].entity_id);
    assert!(page(&one, None).contains("no GPU to chart"));
}

/// The runs' filter shows in the list's title, and a filter no run holds
/// says so and how to clear it (D-113).
#[test]
fn the_run_filter_shows_in_the_list() {
    let shown = |filter: &str, runs: bool| {
        let mut ui = on(Tab::ProcessHistory);
        ui.history.filter.paste(filter);
        let mut view = process_history_view();
        if !runs {
            view.runs.clear();
            view.opened = None;
        }
        shown_runs(&view, &ui, (140, 8)).text()
    };
    let filtered = shown("comfy", true);
    assert!(filtered.contains("Process History · /comfy"), "{filtered}");
    assert!(filtered.contains("/ filter"), "{filtered}");
    assert!(!shown("", true).contains("Process History · /"));
    let none = shown("nothing", false);
    assert!(
        none.contains("no run's name or PID holds \"nothing\""),
        "{none}"
    );
    assert!(shown("", false).contains("no GPU process was seen yet"));
}

/// An opened run: identity, times, folder, program, parent, its command
/// (one line, or all of it expanded) and its charts laid out like the
/// Overview History's, as bars of the size chosen for it.
#[test]
fn an_opened_run_shows_everything_known_of_it() {
    let view = process_history_view();
    let size = (120, 30);
    let screen = run_page_of(&view, 0, size);
    let text = screen.text();
    for part in ["Process History · run", "y copy", "h/l/←/→ bar"] {
        assert!(screen.row(0).contains(part), "{part}: {text}");
    }
    for entry in [
        "ComfyUI/main │ PID 42 │ uid 1000 │ nice 0 │ GPU 0 · GB10 │ SIGKILL by dgxtop",
        "started  2026-10-04 09:00:00",
        "ended    2026-10-04 09:30:00",
        "runtime  30m",
        "parent   7 bash",
        "folder   /home/u/code/ComfyUI",
        "program  /venv/bin/python3.12",
        "cgroup   /user.slice/user-1000.slice/session-3.scope",
        "command  /venv/bin/python main.py --listen",
        " auto ",
        " 18h ",
        "auto: 1m a bar · 1h 20m shown",
        "max 2000%",
        // The local clock's axis.
        "09:30",
    ] {
        assert!(text.contains(entry), "missing {entry}: {text}");
    }
    assert!(!text.contains("--preview-method"), "one line: {text}");
    // Its charts, page by page (D-112).
    let pages = run_pages_of(&view, size);
    let pages: String = pages.iter().map(Screen::text).collect();
    for title in [
        "CPU · 20 CPUs",
        "Memory · 128 GiB",
        "GPU 0 · GB10 ─",
        "Tasks",
        "Power · whole GPU",
        "Temperature · whole GPU",
        "Disk",
        "Network · host",
    ] {
        assert!(pages.contains(title), "missing {title}: {pages}");
    }
    let mut whole = on_the_run();
    whole.history.whole_command = true;
    let expanded = shown_runs(&view, &whole, size);
    assert!(expanded.contains("--preview-method auto"));
}

/// A run that an error of its GPU ended says what that was (D-175).
#[test]
fn a_run_ended_by_its_gpu_says_what_happened() {
    for (code, expected) in [
        (31, "GPU error  its GPU code used a wrong memory address"),
        (79, "GPU error  it is gone from the PCIe bus"),
        // One that is looked up in the vendor's list.
        (999, "GPU error (Xid 999)"),
    ] {
        let mut view = process_history_view();
        let mut ended = view.runs.iter_mut().filter_map(|run| run.end.as_mut());
        ended.next().unwrap().cause = EndCause::GpuError(code);
        let text = run_page_of(&view, 0, (136, 38)).text();
        assert!(text.contains(expected), "missing {expected}: {text}");
        assert!(text.contains(&format!("(Xid {code})")), "{text}");
    }
}

/// The page is the run's that was opened, wherever the list has moved it:
/// until its charts were read the page says so, and a process nothing was
/// kept of says that.
#[test]
fn the_run_page_is_the_opened_runs() {
    let mut view = process_history_view();
    view.runs.reverse();
    let moved = run_page_of(&view, 0, (120, 30));
    assert!(moved.contains("PID 42 │"), "{}", moved.text());
    let mut ui = on_the_run();
    ui.history.run = Some(view.runs[0].key.clone());
    let reading = shown_runs(&view, &ui, (120, 30));
    assert!(reading.contains("PID 41") && reading.contains("reading this run"));
    ui.history.run = Some(test_fixtures::process_key(7, 7));
    let unknown = shown_runs(&view, &ui, (120, 30));
    assert!(unknown.contains("nothing is recorded of this run yet"));
}

/// How much of the time shown is recorded, and why not all of it (D-51): in
/// memory only the history starts with dgxtop, on disk only the times it was
/// not running are missing, and a file that cannot be used is said so.
#[test]
fn a_partly_recorded_time_says_how_much_of_it_is_known() {
    let mut history = history_view();
    for chart in &mut history.charts {
        chart.held_s = 1_512.0;
    }
    for (disk, why) in [
        (DiskHistory::Off, "history starts with dgxtop"),
        (DiskHistory::On, "only while dgxtop runs"),
        (
            DiskHistory::Failed("locked".to_owned()),
            "disk history unavailable",
        ),
    ] {
        history.disk = disk;
        let recorded = "recorded 25m 12s of 1h";
        assert_eq!(
            recorded_notes(&history),
            [format!("{recorded} · {why}"), recorded.to_owned()]
        );
    }
    history.charts[0].held_s = 3_600.0;
    assert_eq!(recorded_notes(&history), [""; 0], "one chart is whole");
    // The last bar began 12 s ago.
    history.charts[0].held_s = 3_552.0;
    assert_eq!(recorded_notes(&history).len(), 2);
    history.axis.recorded.1 -= 48;
    assert_eq!(recorded_notes(&history), [""; 0], "all that has passed");
}

/// The title names the time while it is an earlier one.
#[test]
fn an_earlier_time_shows_in_the_title() {
    let mut history = history_view();
    let mut runs = process_history_view();
    let titles = |history: &HistoryView, runs: &ProcessHistoryView| {
        let model = model_of(Some(history.clone()), Some(runs.clone()));
        let row = |ui: &UiState| drawn(&model, ui, (120, 30), draw).row(0);
        [row(&on(Tab::GpuHistory)), row(&on_the_run())]
    };
    for title in titles(&history, &runs) {
        assert!(!title.contains(" – "), "{title}");
    }
    history.axis.recorded.1 += 60;
    let run = runs.opened.as_mut().unwrap();
    run.axis.recorded.1 += 60;
    let [charts, run] = titles(&history, &runs);
    assert!(
        charts.contains("GPU History · 01-01 01:47 – 02:47"),
        "{charts}"
    );
    assert!(run.contains("run · 10-04 08:10 – 09:30"), "{run}");
}

/// While a chart page's panels scroll its divider says what is above and
/// below the ones shown, both ways even in its short form, with the keys
/// scrolling (D-107, D-116): PgUp/PgDn on the GPU History, whose ↑/↓ pick
/// the GPU, the arrows on the Overview History (D-148); nothing while all
/// show.
#[test]
fn the_scroll_divider_tells_both_ways() {
    let tails = |above, below| scroll_tails(above, below, ARROW_SCROLL_KEYS);
    let told = |text: &str, keys| (text.to_owned(), keys);
    assert_eq!(
        tails(0, 1),
        [
            told("1 panel below", "j/k/↑/↓ scroll"),
            told("1 panel below", "j/k scroll"),
            told("1 below", "j/k scroll"),
            told("1 below", ""),
        ]
    );
    assert_eq!(tails(2, 0)[0].0, "2 panels above");
    assert_eq!(tails(1, 2)[0].0, "1 panel above · 2 panels below");
    assert_eq!(tails(1, 2)[3].0, "1 above · 2 below");
    // On the screen each page names its own keys.
    let view = process_history_view();
    for (tab, keys) in [
        (Tab::OverviewHistory, "  j/k/↑/↓ scroll ┤"),
        (Tab::GpuHistory, "  PgUp/PgDn/^U/^D scroll ┤"),
    ] {
        let divider = shown_runs(&view, &on(tab), (100, 10)).row(2);
        assert!(divider.ends_with(keys), "{divider}");
    }
}

/// A click on a bar size picks that one, on the charts' pages and on a
/// run's.
#[test]
fn every_bar_size_is_a_button() {
    let view = process_history_view();
    let charts = shown_runs(&view, &on(Tab::OverviewHistory), (213, 40));
    let run = run_page_of(&view, 0, (213, 40));
    for size in &BarSize::ALL[1..] {
        assert!(charts.area_of(&Hit::Bar(*size)).is_some(), "{size:?}");
        assert!(run.area_of(&Hit::Bar(*size)).is_some(), "{size:?}");
    }
    assert!(charts.area_of(&Hit::Bar(BarSize::Auto)).is_none());
    assert!(run.area_of(&Hit::Bar(BarSize::Auto)).is_some());
}
