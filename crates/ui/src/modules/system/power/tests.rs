use std::sync::Arc;

use dgxtop_core::event::EventsView;
use dgxtop_core::view::{HistoryChartKind, ViewModel};

use super::*;
use crate::format::format_local_short;
use crate::stage::Screen;
use crate::state::{SystemPage, UiState};
use crate::test_fixtures::{
    EVENTS_MS, drawn, equal_stops, every_page, lowered_limit, on, samples, system_history,
};
use crate::views::Tab;

const PANE: (u16, u16) = (136, 38);
/// The polls of the invented samples.
const POLLS: usize = 300;

/// The Power page of a machine whose GPU 0 has a lower limit than before.
fn page() -> (ViewModel, UiState) {
    let (mut model, mut ui) = on(Tab::System);
    ui.system.page = SystemPage::Power;
    model.power = Some(Arc::new(samples(EVENTS_MS)));
    let changes = vec![
        lowered_limit(12, EVENTS_MS + 60_000),
        lowered_limit(11, EVENTS_MS - 3_600_000),
    ];
    model.events = Arc::new(EventsView::new(changes, None, true));
    (model, ui)
}

fn screen(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Screen {
    drawn(model, ui, size, crate::modules::system::draw)
}

/// The place of `name` in the charts, not of the words beside them.
fn place_in_the_charts(shown: &Screen, name: &str) -> (u16, u16) {
    let rows = (0..PANE.1).filter(|row| shown.row(*row).starts_with(&format!("│{name}")));
    let row = rows.min();
    (
        1,
        row.unwrap_or_else(|| panic!("no {name}:\n{}", shown.text())),
    )
}

/// The columns of a row that `color` is drawn in, right of its name.
fn columns_in(shown: &Screen, row: u16, color: ratatui::style::Color) -> usize {
    let (from, plot) = (31, system_plot_columns(PANE.0));
    let cells = (from..from + plot).map(|x| &shown[(x, row)]);
    cells
        .filter(|cell| cell.fg == color || cell.bg == color)
        .count()
}

/// A look into the poll at `index` of what `model` recorded.
fn inspection(model: &ViewModel, index: usize) -> Option<PowerInspection> {
    Some(PowerInspection {
        trace: model.power.clone()?,
        index,
        event: None,
        back_page: 0,
    })
}

/// Every part and every rail has a row in its own color, with the last and
/// the highest, or of a voltage the lowest it was.
#[test]
fn the_last_seconds_have_a_row_for_each_part() {
    let theme = ThemePalette::dark();
    let (model, ui) = page();
    let shown = screen(&model, &ui, PANE);
    for (name, color, last, most) in [
        ("GPU 0 ", theme.gpu_color(0), "240 W", "240 W"),
        ("GPU 1 ", theme.gpu_color(1), "20 W", "20 W"),
        ("CPU ", theme.subject_color(Subject::Cpu), "95 W", "95 W"),
        (
            "+12 V ",
            theme.subject_color(Subject::Power),
            "12.096 V",
            "11.904 V",
        ),
    ] {
        let place = place_in_the_charts(&shown, name);
        assert_eq!(shown[place].fg, color, "{name}\n{}", shown.text());
        let row = shown.row(place.1);
        assert!(row.contains(last) && row.contains(most), "{row}");
    }
    let voltage = shown.row(shown.row_of("Voltage ").unwrap());
    assert!(
        voltage.contains(" last ") && voltage.contains(" min "),
        "{voltage}"
    );
    assert!(
        shown.row(1).trim_start().starts_with("last 30s"),
        "{}",
        shown.text()
    );
}

/// A bar leads to the poll that brought it, and a reading that only still
/// stands is not drawn as bright as one that was measured.
#[test]
fn a_reading_stands_until_the_next_one_but_not_for_ever() {
    let theme = ThemePalette::dark();
    let (model, ui) = page();
    let shown = screen(&model, &ui, PANE);
    let row = place_in_the_charts(&shown, "GPU 1 ").1;
    let hits = shown.scene.hits.iter();
    let polls = hits.filter_map(|(area, hit)| match hit {
        Hit::Power(poll) if area.y == row => Some(*poll),
        _ => None,
    });
    let polls: Vec<usize> = polls.collect();
    assert!(
        polls.iter().all(|poll| [50, 60, 70].contains(poll)),
        "{polls:?}"
    );
    let plot = usize::from(system_plot_columns(PANE.0));
    // The last of three seconds and the two that it stands for.
    let most = plot * 5 / 30 + 2;
    assert!(
        (3..=most).contains(&polls.len()),
        "{} of {plot}",
        polls.len()
    );
    let bright = columns_in(&shown, row, theme.gpu_color(1));
    assert!((1..=4).contains(&bright), "{bright}\n{}", shown.text());
    let latest = shown.scene.hits.iter().filter_map(|(_, hit)| match hit {
        Hit::Power(poll) => Some(*poll),
        _ => None,
    });
    assert!(latest.max() > Some(POLLS - 10), "{}", shown.text());
}

/// A full column is the limit of the part, and its color how near it came: one
/// that draws little looks like that, even if it was never more.
#[test]
fn watts_stand_against_the_limit_of_their_part() {
    let theme = ThemePalette::dark();
    let (model, ui) = page();
    let shown = screen(&model, &ui, PANE);
    let share_drawn = |name: &str, next: &str, share: f64| {
        let rows = place_in_the_charts(&shown, name).1..place_in_the_charts(&shown, next).1;
        let count = rows.len();
        let color = theme.level_color(share);
        let column = 30 + system_plot_columns(PANE.0) - 1;
        let cells = rows.map(|y| &shown[(column, y)]);
        let drawn = cells.filter(|cell| cell.fg == color || cell.bg == color);
        (drawn.count(), count)
    };
    for (name, next, share) in [
        ("GPU 0 ", "GPU 1 ", 240.0 / 300.0),
        ("CPU ", "GPU 0 ", 95.0 / 125.0),
    ] {
        let (drawn, rows) = share_drawn(name, next, share);
        assert!(
            drawn < rows && drawn * 2 > rows,
            "{name}: {drawn} of {rows}\n{}",
            shown.text()
        );
    }
}

/// A trace, a chart and a limit each have a name of their own for the only
/// package. On the page it is the `CPU`, as on all the others, and what all
/// parts draw together the `machine`'s.
#[test]
fn the_cpu_has_one_name() {
    for (name, expected) in [
        ("", "machine"),
        ("CPU package 0", "CPU"),
        ("CPU 0", "CPU"),
        ("CPU 0 PL1", "CPU PL1"),
        ("CPU package 1", "CPU package 1"),
        ("CPU 1 PL1", "CPU 1 PL1"),
        ("CPU 05", "CPU 05"),
        ("GPU 0 · RTX 5080", "GPU 0 · RTX 5080"),
    ] {
        assert_eq!(called(name), expected);
    }
    let (model, mut ui) = page();
    for power in [None, inspection(&model, 50)] {
        ui.power = power;
        let shown = screen(&model, &ui, PANE);
        assert!(shown.contains("CPU  "), "{}", shown.text());
        for other in ["CPU package 0", "CPU 0"] {
            assert!(!shown.contains(other), "{other}\n{}", shown.text());
        }
    }
}

#[test]
fn a_limit_tells_how_near_it_is_and_what_it_was() {
    let (model, ui) = page();
    let shown = screen(&model, &ui, PANE);
    for text in [
        "Power limits",
        "GPU 0 RTX 5080",
        "240 of 300 W",
        "95 of 125 W",
        "was 360 W until",
        "+180 W",
        "to 12.096",
        "300 polls",
    ] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    let row = shown.row(shown.row_of("was 360 W").unwrap());
    let before = format_local_short(utc_ns(EVENTS_MS - 3_600_000), 0);
    assert!(row.contains(&before), "{row}");
    assert!(
        shown
            .area_of(&Hit::Key(crossterm::event::KeyCode::Char('c')))
            .is_some()
    );
}

/// The recorded time is one choice beside the last seconds, with the same
/// parts; one that never told anything has no row there.
#[test]
fn the_recorded_power_goes_back_in_time() {
    let (mut model, mut ui) = page();
    ui.history.is_picked = true;
    let mut history = system_history();
    let mut nothing = history.charts[0].clone();
    nothing.kind = HistoryChartKind::BoardVoltage;
    nothing.subject = "+3.3 V".to_owned();
    nothing.means.fill(None);
    history.charts.push(nothing);
    model.modules.history = Some(Arc::new(history));
    let shown = screen(&model, &ui, PANE);
    for text in [
        "machine",
        "GPU 0 · GB10",
        "120 W",
        "150 W",
        "+12 V",
        "[ earlier",
    ] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    assert!(!shown.contains("+3.3 V"), "{}", shown.text());
    // The words are of the time that the charts show: 180 W over 3000 s, of
    // which the GPU drew 120, and its peak then.
    for text in [
        "Energy used · 150 Wh",
        "100 Wh",
        "other parts",
        "50.0 Wh",
        "150 of 360 W",
        "now 300 W since",
    ] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    for text in ["Peak and steepest rise", "Fast recorder", "240 of 300 W"] {
        assert!(!shown.contains(text), "{text}\n{}", shown.text());
    }
    let hits = shown.scene.hits.iter();
    let is_chart = |hit: &Hit| matches!(hit, Hit::Chart(_));
    assert!(hits.filter(|(_, hit)| is_chart(hit)).count() >= 3);
    // Without fast samples the page still has the recorded time, and what
    // changed the limits.
    model.power = None;
    let shown = screen(&model, &ui, PANE);
    assert!(shown.contains("360 W → 300 W"), "{}", shown.text());
}

/// A poll tells each value on its own clock, and says so where the driver
/// had nothing new.
#[test]
fn a_poll_tells_what_it_read() {
    let (model, mut ui) = page();
    ui.power = inspection(&model, 50);
    let shown = screen(&model, &ui, PANE);
    for text in [
        "Poll 51 of 300",
        "95.00 W over 100.00 ms",
        "20.000 W at",
        "12.096 V · within 11.424 – 12.576 ",
        "Enter back",
    ] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    assert!(shown.row_of("▼").is_some(), "{}", shown.text());
    ui.power = inspection(&model, 51);
    let shown = screen(&model, &ui, PANE);
    let row = shown
        .rows()
        .into_iter()
        .find(|row| row.contains("no new driver samples"));
    assert!(
        row.is_some_and(|row| row.contains("GPU 1")),
        "{}",
        shown.text()
    );
}

/// A poll that has nothing new of a part leads to the last reading there was
/// of it, and says how old that is.
#[test]
fn a_poll_says_what_the_others_read_before_it() {
    let (model, mut ui) = page();
    let trace = model.power.clone().unwrap();
    let mut told = |index| {
        ui.power = Some(PowerInspection {
            trace: trace.clone(),
            index,
            event: None,
            back_page: 0,
        });
        let shown = screen(&model, &ui, PANE);
        let from = shown.row_of("Last readings before it")?;
        let rows = (from + 1..PANE.1).map(|row| shown.row(row));
        let words = |row: String| {
            let right = row.split("│ │").nth(1).unwrap_or_default().to_owned();
            let words = right.split_whitespace().collect::<Vec<_>>();
            words.join(" ")
        };
        Some(rows.map(words).filter(|row| !row.is_empty()).collect())
    };
    let rows: Vec<String> = told(55).unwrap();
    assert_eq!(rows[0], "read before │");
    assert_eq!(rows[1], "GPU 1 20.0 W 500 ms │");
    let rows: Vec<String> = told(299).unwrap();
    assert_eq!(
        rows[1], "GPU 1 20.0 W 22.9 s │",
        "of the last one, not the first"
    );
    // The one before which nothing was read, and one that has them all.
    assert_eq!(told(0), None);
    assert_eq!(told(50), None);
}

/// The seconds that a stop kept are of no other time: the row over them says
/// whose they are, and offers none.
#[test]
fn what_a_stop_kept_says_whose_it_is() {
    let theme = ThemePalette::dark();
    let (mut model, mut ui) = page();
    model.events = Arc::new(EventsView::new(equal_stops(1), None, true));
    let trace = model.power.clone().unwrap();
    let number = model.events.events[0].number;
    ui.power = Some(PowerInspection {
        trace,
        index: 50,
        event: Some(number),
        back_page: 0,
    });
    let shown = screen(&model, &ui, PANE);
    let row = shown.row(shown.row_of("30 s before").unwrap());
    assert!(
        row.contains(&format!("30 s before sudden stop #{number}")),
        "{row}"
    );
    assert!(
        row.trim_end().ends_with("2025-10-09 08:52:50 – 08:53:20"),
        "{row}"
    );
    let place = shown.place_of("sudden stop").unwrap();
    assert_eq!(shown[place].fg, theme.danger, "{}", shown.text());
    let sizes = shown.scene.hits.iter();
    let sizes = sizes.filter(|(_, hit)| matches!(hit, Hit::Bar(_) | Hit::LastSeconds));
    assert_eq!(sizes.count(), 0, "{}", shown.text());
}

/// What a part drew is measured against the limit that it had then: neither
/// red for a limit that came later, nor silent about that one.
#[test]
fn the_recorded_power_stands_against_the_limit_of_its_time() {
    let theme = ThemePalette::dark();
    let (mut model, mut ui) = page();
    ui.history.is_picked = true;
    let history = system_history();
    let end_ms = history.axis.end_s() * 1_000;
    model.modules.history = Some(Arc::new(history));
    let changes = vec![lowered_limit(12, end_ms - 60_000)];
    model.events = Arc::new(EventsView::new(changes, None, true));
    let shown = screen(&model, &ui, PANE);
    for text in ["150 of 360 W", "now 300 W since"] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    let row = place_in_the_charts(&shown, "GPU 0 ").1;
    let shown_row = shown.row(row);
    let before = shown_row.split("150 W").next().unwrap();
    let most = u16::try_from(before.chars().count()).unwrap();
    assert_eq!(shown[(most, row)].fg, theme.level_color(150.0 / 360.0));
}

#[test]
fn a_machine_without_fast_samples_says_so() {
    let (mut model, ui) = page();
    for power in [None, Some(Arc::default())] {
        model.power = power;
        let shown = screen(&model, &ui, PANE);
        assert!(shown.contains("no fast samples yet"), "{}", shown.text());
    }
}

/// Every size draws all of it, on several pages where it is small.
#[test]
fn every_size_has_all_of_the_page() {
    let (model, ui) = page();
    for size in [(60, 20), (88, 28), PANE, (213, 41), (300, 90)] {
        let told = every_page(&model, &ui, size);
        for text in ["GPU 0", "240 of 300 W", "11.904 V", "300 polls"] {
            assert!(told.contains(text), "{text} at {size:?}\n{told}");
        }
    }
}
