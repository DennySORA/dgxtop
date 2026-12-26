use std::sync::Arc;
use std::time::Duration;

use dgxtop_core::commands::{Setting, ViewKind};
use dgxtop_core::view::ViewModel;

use super::*;
use crate::state::UiState;
use crate::test_fixtures;
use crate::theme::ThemePalette;

/// Where each panel stands in a body of `size`, by its name.
fn places(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Vec<(&'static str, Rect)> {
    let show = Show {
        model,
        ui,
        theme: ThemePalette::dark(),
    };
    let mut places = Vec::new();
    place(Rect::new(0, 0, size.0, size.1), &show, |panel, area| {
        places.push((panel.id.name(), area));
    });
    places
}

fn overview() -> ViewModel {
    test_fixtures::view_model(ViewKind::Overview, 1)
}

fn folded(panels: &[&'static str]) -> UiState {
    let mut ui = UiState::default();
    ui.settings
        .change(&Setting::Folded(panels.to_vec()), Duration::ZERO);
    ui
}

const fn of(places: &[(&'static str, Rect)], index: usize) -> Rect {
    places[index].1
}

fn names(places: &[(&'static str, Rect)]) -> Vec<&'static str> {
    places.iter().map(|(id, _)| *id).collect()
}

const ALL: [&str; 6] = ["cpu", "memory", "gpu", "disk", "network", "processes"];

/// The panels cover the whole body, without a gap and without one upon the
/// other, whatever its size.
#[test]
fn the_panels_fill_the_body() {
    let model = overview();
    for size in [
        (36, 8),
        (80, 22),
        (100, 28),
        (136, 38),
        (213, 39),
        (300, 90),
    ] {
        for ui in [
            UiState::default(),
            folded(&["disk"]),
            folded(&["disk", "network"]),
        ] {
            let places = places(&model, &ui, size);
            let covered: u32 = places.iter().map(|(_, area)| area.area()).sum();
            assert_eq!(covered, u32::from(size.0) * u32::from(size.1), "{places:?}");
            let body = Rect::new(0, 0, size.0, size.1);
            assert!(places.iter().all(|(_, area)| body.union(*area) == body));
        }
    }
}

/// The CPU beside the wider memory (D-40), then the GPUs, the disks beside
/// the network, and the processes down to the footer.
#[test]
fn the_panels_stand_in_their_rows() {
    let places = places(&overview(), &UiState::default(), (160, 48));
    assert_eq!(names(&places), ALL);
    let [cpu, memory, gpu, disk, network, processes] = [0, 1, 2, 3, 4, 5].map(|i| of(&places, i));
    assert_eq!((cpu.y, disk.y), (memory.y, network.y));
    assert!(cpu.width < memory.width && gpu.width == 160);
    assert!(cpu.y < gpu.y && gpu.y < disk.y && disk.y < processes.y);
    assert_eq!(processes.bottom(), 48);
}

/// Two GPUs, many processes and a banner or two (D-172): the disks and the
/// network keep their charts, and at least two processes stay beside them,
/// for `z` shows all of them.
#[test]
fn the_disks_and_the_network_keep_their_charts() {
    let mut model = overview();
    let rows = |model: &ViewModel, height| {
        let places = places(model, &UiState::default(), (136, height));
        assert_eq!(names(&places), ALL);
        [0, 2, 3, 5].map(|index| of(&places, index).height)
    };
    let usual = rows(&model, 36);
    for count in [2, 9, 40] {
        model.modules.processes = Some(Arc::new(test_fixtures::processes_view(count)));
        assert_eq!(rows(&model, 36), usual, "{count} processes move no panel");
        for height in [34, 35, 36, 38, 60] {
            let [_, gpu, disk, processes] = rows(&model, height);
            assert!(gpu >= 12 && disk >= CHARTED_RATE_ROWS, "{height}: {disk}");
            assert!(processes >= TWO_PROCESSES, "{height}: {processes}");
        }
    }
    let [.., disk, processes] = rows(&model, 60);
    assert!(processes > SIX_PROCESSES && disk > CHARTED_RATE_ROWS);
}

/// A screen too short for every row lets the network and the disks go
/// first, the GPUs last.
#[test]
fn a_short_screen_keeps_what_matters_most() {
    let model = overview();
    let shown = |rows| names(&places(&model, &UiState::default(), (60, rows)));
    assert_eq!(shown(24), ALL);
    assert_eq!(shown(23), ["cpu", "memory", "gpu", "disk", "processes"]);
    assert_eq!(shown(16), ["cpu", "memory", "gpu", "processes"]);
    assert_eq!(shown(11), ["cpu", "memory", "gpu"]);
    assert_eq!(shown(8), ["cpu", "gpu"]);
    assert_eq!(shown(4), ["gpu"]);
}

/// Folded panels keep one row, side by side above the open one of their
/// row, which takes its width; the processes take the rows (D-114).
#[test]
fn folded_panels_give_their_rows_away() {
    let model = overview();
    let size = (160, 48);
    let open = places(&model, &UiState::default(), size);
    let both = places(&model, &folded(&["disk", "network"]), size);
    let [disk, network, processes] = [3, 4, 5].map(|index| of(&both, index));
    assert_eq!((disk.height, network.height), (1, 1));
    assert_eq!(disk.y, network.y);
    assert!(processes.height > of(&open, 5).height);
    let one = places(&model, &folded(&["disk"]), size);
    let [disk, network] = [3, 4].map(|index| of(&one, index));
    assert_eq!((disk.height, disk.width), (1, 160));
    assert_eq!((network.y, network.width), (disk.bottom(), 160));
}

/// The open CPU panel gets its rows before any other (D-38).
#[test]
fn the_open_cpu_panel_comes_first() {
    let model = overview();
    let rows = |ui: &UiState| of(&places(&model, ui, (100, 30)), 0).height;
    let open = UiState {
        cpu_open: true,
        ..UiState::default()
    };
    assert!(rows(&open) > rows(&UiState::default()));
}

/// On a small screen the open CPU panel has a row to itself and as many as
/// its cores take; the memory and what ranks lower give way (D-170).
#[test]
fn the_open_cpu_panel_shows_its_cores_on_a_small_screen() {
    let mut model = overview();
    let cpu = Arc::make_mut(model.modules.cpu.as_mut().unwrap());
    cpu.cores = std::iter::repeat_n(cpu.cores[0].clone(), 32).collect();
    let mut ui = UiState::default();
    let beside = places(&model, &ui, (80, 22));
    assert_eq!(of(&beside, 0).y, of(&beside, 1).y);
    ui.cpu_open = true;
    let open = places(&model, &ui, (80, 22));
    assert_eq!((of(&open, 0).width, names(&open)[0]), (80, "cpu"));
    let needed = cpu::least_open_rows(
        &Show {
            model: &model,
            ui: &ui,
            theme: ThemePalette::dark(),
        },
        80,
    );
    assert!(of(&open, 0).height >= needed);
    assert!(names(&open).contains(&"gpu"), "{open:?}");
    let alone = places(&model, &ui, (60, 12));
    assert_eq!(alone, [("cpu", Rect::new(0, 0, 60, 12))]);
}

/// `z` leaves the whole body to the processes (D-121), and a panel hidden
/// in the settings leaves its room to the others.
#[test]
fn the_processes_alone_and_hidden_panels() {
    let model = overview();
    let mut ui = UiState {
        zoomed: true,
        ..UiState::default()
    };
    let alone = places(&model, &ui, (100, 30));
    assert_eq!(alone, [("processes", Rect::new(0, 0, 100, 30))]);
    for panel in OverviewPanel::ALL {
        let shown = matches!(panel, OverviewPanel::Cpu | OverviewPanel::Gpu);
        ui.settings
            .change(&Setting::Panel(panel, shown), Duration::ZERO);
    }
    assert_eq!(names(&places(&model, &ui, (100, 30))), ["cpu", "gpu"]);
    ui.zoomed = false;
    let two = places(&model, &ui, (100, 30));
    assert_eq!(names(&two), ["cpu", "gpu"]);
    assert_eq!(of(&two, 1).bottom(), 30);
}
