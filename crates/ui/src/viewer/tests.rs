//! Whole screens, drawn from readings and a state as the program draws them.

use std::sync::Arc;
use std::time::Duration;

use dgxtop_core::action::{Signal, Stopping};
use dgxtop_core::commands::{Setting, ViewKind};
use dgxtop_core::event::EventClass;
use dgxtop_core::metric::Unit;
use dgxtop_core::reading::AdapterId;
use dgxtop_core::view::{CellState, ModuleViews, ReaderState, ViewModel};
use ratatui::layout::Rect;

use super::*;
use crate::scene::Hit;
use crate::stage::{Screen, at_rest};
use crate::state::{Question, SystemPage};
use crate::test_fixtures::{self, on, process_key};

/// The owner's pane, and the window it can grow to.
const PANE: (u16, u16) = (136, 40);
const WIDE: (u16, u16) = (213, 41);

fn screen(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Screen {
    let input = Input {
        model: Some(model),
        ui,
        age_ms: 0,
    };
    at_rest(Rect::new(0, 0, size.0, size.1), |canvas| {
        draw(canvas, &input);
    })
}

fn overview() -> ViewModel {
    test_fixtures::view_model(ViewKind::Overview, 7)
}

/// Another state of a view.
type Change = fn(&mut UiState);

/// Every view is drawn at every size from the smallest on, says how to
/// leave, and fails nowhere.
#[test]
fn every_view_is_drawn_at_every_size() {
    let sizes = [
        (40, 10),
        (60, 20),
        (80, 24),
        (100, 30),
        PANE,
        WIDE,
        (300, 90),
    ];
    let states: [(Tab, Change); 16] = [
        (Tab::Overview, |_| {}),
        (Tab::Overview, |ui| ui.zoomed = true),
        (Tab::Overview, |ui| ui.cpu_open = true),
        (Tab::Overview, |ui| {
            (ui.asked.live, ui.shown.live) = (true, true);
        }),
        (Tab::Overview, |ui| ui.mode = Mode::Filter),
        (Tab::Gpu, |_| {}),
        (Tab::OverviewHistory, |_| {}),
        (Tab::GpuHistory, |_| {}),
        (Tab::System, |_| {}),
        (Tab::System, |ui| {
            ui.system.page = SystemPage::Class(EventClass::Crashes);
        }),
        (Tab::System, |ui| {
            ui.system.page = SystemPage::Class(EventClass::Crashes);
            ui.system.is_open = true;
        }),
        (Tab::System, |ui| ui.system.page = SystemPage::Power),
        (Tab::System, |ui| ui.system.page = SystemPage::Timeline),
        (Tab::ProcessHistory, |_| {}),
        (Tab::ProcessHistory, |ui| {
            ui.history.opened_from = Some(ui.shown);
        }),
        (Tab::Settings, |_| {}),
    ];
    for (index, (tab, change)) in states.into_iter().enumerate() {
        let (model, mut ui) = on(tab);
        change(&mut ui);
        for size in sizes {
            let screen = screen(&model, &ui, size);
            let text = screen.text();
            assert!(
                !text.contains("cannot be drawn"),
                "{index} {size:?}\n{text}"
            );
            assert!(text.contains("DGXTOP"), "{index} {size:?}\n{text}");
            let leaves = ["quit", "back", "clear"]
                .iter()
                .any(|way| text.contains(way));
            assert!(leaves, "{index} {size:?}\n{text}");
        }
    }
    for size in [(20, 5), (39, 40), (120, 9)] {
        let small = screen(&overview(), &UiState::default(), size).text();
        assert!(
            small.contains("too small") && small.contains("q quit"),
            "{small}"
        );
    }
}

/// However narrow the window is, every tab keeps its button, and the host
/// gives way to them.
#[test]
fn every_tab_keeps_its_button() {
    let (model, ui) = on(Tab::System);
    for width in (40..=220).step_by(4) {
        let screen = screen(&model, &ui, (width, 20));
        let tabs = screen.scene.hits.iter();
        let tabs = tabs.filter(|(area, hit)| area.y == 0 && matches!(hit, Hit::Tab(_)));
        assert_eq!(tabs.count(), Tab::ALL.len(), "{width}\n{}", screen.text());
    }
}

/// A low window keeps what matters most of the Overview: each GPU's load and
/// memory, the RAM and the CPU.
#[test]
fn a_low_overview_keeps_the_figures_that_matter() {
    for size in [(136, 20), (80, 16), (60, 20), (50, 30), (40, 40)] {
        let text = screen(&overview(), &UiState::default(), size).text();
        for figure in ["45.3%", "90.0%", "12.3 GiB / 64.0 GiB"] {
            assert!(text.contains(figure), "{figure} at {size:?}\n{text}");
        }
    }
}

/// No readings yet: the brand and what it waits for, and it can be left.
#[test]
fn the_screen_before_the_first_readings_can_be_left() {
    let ui = UiState::default();
    let input = Input {
        model: None,
        ui: &ui,
        age_ms: 0,
    };
    let screen = at_rest(Rect::new(0, 0, 136, 40), |canvas| {
        assert_eq!(draw(canvas, &input), None);
    });
    for text in ["DGXTOP", "reading the sensors…", "quit"] {
        assert!(screen.contains(text), "{}", screen.text());
    }
}

/// What the machine is doing is all on the Overview.
#[test]
fn the_overview_tells_the_whole_machine() {
    let screen = screen(&overview(), &UiState::default(), (160, 50));
    for text in [
        "DGXTOP   1 Overview   2 GPU   3 Overview History   4 GPU History",
        "spark-01  2x GPU  ",
        "CPU ▸ Grace ARM Neoverse-V2",
        "45.3%",
        // Parts that say different things are set apart (D-66).
        "68°C │ ⚡ 45.2 W │ 3.0/3.9 GHz",
        "Memory · shared with GPU",
        "RAM   12.3 GiB / 64.0 GiB │ ■ OS 2.3 GiB",
        "avail 51.7 GiB 80.8% │ cache 20.1 GiB │ buf 1.2 GiB",
        "swap  0 B / 8.0 GiB 0.0%",
        "GPUs  2x",
        "GPU 0 │ NVIDIA GB10 │",
        "GPU 1 │ NVIDIA GB10 │",
        "Disk I/O [nvme0n1]",
        "Network [enp1s0 · 1 Gb/s]",
        "GPU Processes",
        "python3",
        "interval 1 s",
    ] {
        assert!(screen.contains(text), "{text}\n{}", screen.text());
    }
    // A unified GPU has no framebuffer, and says nothing of one.
    for text in ["unsupported / unsupported", "no trend data", "· usable"] {
        assert!(!screen.contains(text), "{text}\n{}", screen.text());
    }
}

/// The build stands in the corner, and gives way where the keys need the row.
#[test]
fn the_build_is_named_in_the_corner() {
    let ui = UiState {
        build: "v.2026.12.26.3",
        ..UiState::default()
    };
    for (size, is_named) in [((160, 50), true), ((80, 24), true), ((70, 24), false)] {
        let text = screen(&overview(), &ui, size).text();
        let last = text.trim_end().lines().last().unwrap_or_default();
        assert_eq!(last.trim_end().ends_with(ui.build), is_named, "{text}");
    }
}

/// The keys of the process table are named where there is room, the first of
/// them everywhere.
#[test]
fn panels_name_their_keys() {
    let wide = screen(&overview(), &UiState::default(), WIDE);
    for keys in [" c/click cores ╮", " i fold ╮", " n fold ╮", " z zoom ╮"] {
        assert!(wide.contains(keys), "{keys}\n{}", wide.text());
    }
    let narrow = screen(&overview(), &UiState::default(), (100, 30));
    assert!(narrow.contains("z zoom ╮"), "{}", narrow.text());
}

/// The owner's terminals show every panel of the chart pages at once, each
/// chart on the page it belongs to (D-107, D-148).
#[test]
fn the_chart_pages_fit_the_owners_terminals() {
    const MACHINE: [&str; 6] = [
        "CPU utilization",
        "Memory used · 64.0 GiB",
        "Temperature",
        "Power · GPUs",
        "Disk · nvme0n1",
        "Network · enp1s0",
    ];
    const GPU: [&str; 4] = [
        "GPU utilization",
        "GPU memory",
        "GPU temperature",
        "GPU power",
    ];
    for size in [(136, 38), PANE, WIDE] {
        for (tab, here, elsewhere, gpus) in [
            (Tab::OverviewHistory, &MACHINE[..], &GPU[..], 0),
            (Tab::GpuHistory, &GPU[..], &MACHINE[..], 2),
        ] {
            let (model, ui) = on(tab);
            let screen = screen(&model, &ui, size);
            let text = screen.text();
            let shows = |title: &&str| text.contains(&format!("{title} ─"));
            assert!(here.iter().all(shows), "{size:?}\n{text}");
            assert!(!elsewhere.iter().any(shows), "{size:?}\n{text}");
            assert!(!text.contains("below") && !text.contains("above"), "{text}");
            let picks = |(_, hit): &&(Rect, Hit)| matches!(hit, Hit::Gpu(_));
            assert_eq!(screen.scene.hits.iter().filter(picks).count(), gpus);
        }
    }
}

/// A question stands over the view it was asked from: what it is about,
/// what `y` does and that `n` does nothing, at every size.
#[test]
fn a_question_is_whole_at_every_size() {
    let model = overview();
    let ui = UiState {
        mode: Mode::Asking(Question::Signal {
            target: process_key(4242, 90_100),
            name: "python3".into(),
            signal: Signal::Sigterm,
        }),
        ..UiState::default()
    };
    for size in [WIDE, (80, 24), (40, 10)] {
        let screen = screen(&model, &ui, size);
        for part in [
            "End this process?",
            "python3 · pid 4242",
            "SIGTERM",
            " y ",
            " n ",
        ] {
            assert!(screen.contains(part), "{size:?} {part}\n{}", screen.text());
        }
        assert!(screen.scene.covered);
    }
}

/// A recording is never taken for this host.
#[test]
fn a_recording_says_so() {
    let mut model = overview();
    model.header.is_replay = true;
    let screen = screen(&model, &UiState::default(), PANE);
    assert!(screen.row(0).contains("[REPLAY · recorded data]"));
}

/// A value that went missing leaves its last one with its age.
#[test]
fn a_stale_value_shows_the_last_one_and_its_age() {
    let mut model = overview();
    let mut cpu = test_fixtures::cpu_view();
    cpu.package_temperatures[0].cell = test_fixtures::stale(Unit::DegC, 72.0, 12_000);
    model.modules.cpu = Some(Arc::new(cpu));
    let ui = UiState {
        cpu_open: true,
        ..UiState::default()
    };
    let screen = screen(&model, &ui, (160, 50));
    let told = "stale · last 72°C 12s ago";
    assert!(screen.contains(told), "{}", screen.text());
}

/// The machine's power follows its name while it is read (D-106).
#[test]
fn the_header_shows_the_total_power_only_while_it_is_read() {
    let mut model = overview();
    let header = |model: &ViewModel| screen(model, &UiState::default(), (200, 50)).row(0);
    assert!(!header(&model).contains("total"));
    model.header.total_power = test_fixtures::ok(152.0, Unit::Watts);
    let text = header(&model);
    assert!(text.contains("spark-01  ⚡ 152 W total  2x GPU"), "{text}");
    for state in [
        CellState::Stale,
        CellState::Unavailable,
        CellState::ReadFailed,
    ] {
        model.header.total_power.state = state;
        assert!(!header(&model).contains("total"), "{state:?}");
    }
}

/// A digit alone tells nobody where it leads (D-179).
#[test]
fn every_tab_has_a_name_at_every_width() {
    let model = test_fixtures::view_model(ViewKind::Overview, 1);
    for width in 40..=220 {
        for tab in Tab::ALL {
            let mut ui = UiState::default();
            ui.shown.tab = tab;
            let row = screen(&model, &ui, (width, 24)).row(0);
            for named in Tab::ALL {
                let is_named = [named.title(), named.short(), named.letters()]
                    .iter()
                    .any(|name| row.contains(name));
                assert!(is_named, "{width}: {named:?} in {row}");
            }
        }
    }
}

/// What is not as usual stands in the header: a reader that does not answer
/// by what it reads, and readings that are old.
#[test]
fn the_header_says_what_is_not_as_usual() {
    let mut model = overview();
    model.held.any_user = true;
    let header = |model: &ViewModel, age_ms| {
        let ui = UiState::default();
        let input = Input {
            model: Some(model),
            ui: &ui,
            age_ms,
        };
        let area = Rect::new(0, 0, WIDE.0, WIDE.1);
        at_rest(area, |canvas| {
            draw(canvas, &input);
        })
        .row(0)
    };
    let usual = header(&model, 5_000);
    for text in ["ANY-USER", "spark-01", "drv:580.65", "up 1h 00m"] {
        assert!(usual.contains(text), "{text}: {usual}");
    }
    assert!(!usual.contains("reader") && !usual.contains("updated"));
    assert!(header(&model, 6_000).contains("updated 6s ago"));
    model.settings.interval_ms = 5_000;
    assert!(
        !header(&model, 6_000).contains("updated"),
        "as often as set"
    );
    model.header.unwell = vec![(AdapterId::Nvml, ReaderState::Stuck)];
    let one = header(&model, 0);
    assert!(one.contains("GPU reader hangs in the kernel  "), "{one}");
    model.header.unwell = vec![
        (AdapterId::Hwmon, ReaderState::Failing),
        (AdapterId::Nvml, ReaderState::Stuck),
    ];
    let two = header(&model, 0);
    assert!(
        two.contains("sensor reader not answering · 1 more reader  "),
        "{two}"
    );
    // No action is there to reach anyone.
    let mut ui = UiState::default();
    ui.settings
        .change(&Setting::Stopping(Stopping::Never), Duration::ZERO);
    let header = screen(&model, &ui, WIDE).row(0);
    assert!(header.contains("READ-ONLY") && !header.contains("ANY-USER"));
}

/// Nothing is made up for what was not read.
#[test]
fn a_view_without_readings_says_so() {
    let (mut model, ui) = on(Tab::Gpu);
    model.modules.gpu = None;
    let nothing = screen(&model, &ui, (100, 30));
    assert!(nothing.contains("no readings yet"), "{}", nothing.text());
    let mut gpu = test_fixtures::gpu_view();
    gpu.cards.clear();
    gpu.unavailable_reason = Some("NVML library not found".into());
    model.modules.gpu = Some(Arc::new(gpu));
    let unavailable = screen(&model, &ui, (100, 30));
    let told = "GPU unavailable: NVML library not found";
    assert!(unavailable.contains(told), "{}", unavailable.text());
    let mut empty = overview();
    empty.modules = ModuleViews::default();
    let empty = screen(&empty, &UiState::default(), (160, 50));
    assert!(!empty.contains("0.0%"), "{}", empty.text());
}

/// The driver block of the GPU view names the host's kernel (D-91).
#[test]
fn the_gpu_view_names_the_kernel() {
    let (mut model, ui) = on(Tab::Gpu);
    let kernel = |model: &ViewModel, size| {
        let screen = screen(model, &ui, size);
        screen.row_of("Linux kernel").map(|y| screen.row(y))
    };
    assert!(kernel(&model, (200, 60)).unwrap().contains("6.12.0"));
    assert!(kernel(&model, (80, 80)).unwrap().contains("6.12"));
    model.header.kernel = None;
    assert_eq!(kernel(&model, (200, 60)), None);
}

/// The key that folds the pressure strips of the memory is named beside the
/// panel's own, folded or not (D-144).
#[test]
fn the_pressure_strips_fold_apart_from_their_panel() {
    use dgxtop_core::view::HistoryChartKind;
    let (mut model, mut ui) = on(Tab::OverviewHistory);
    let view = Arc::make_mut(model.modules.history.as_mut().unwrap());
    let of = |kind| move |chart: &&dgxtop_core::view::HistoryChartView| chart.kind == kind;
    let used = view.charts.iter().find(of(HistoryChartKind::MemoryUsed));
    let mut pressure = used.unwrap().clone();
    pressure.unit = Unit::Percent;
    pressure.scale_max = None;
    for kind in [
        HistoryChartKind::MemoryPressureSome,
        HistoryChartKind::MemoryPressureFull,
    ] {
        pressure.kind = kind;
        view.charts.push(pressure.clone());
    }
    let title = |ui: &UiState, words: &str| {
        let screen = screen(&model, ui, WIDE);
        let y = screen.row_of(words);
        y.map_or_else(|| panic!("{}", screen.text()), |y| screen.row(y))
    };
    let fold = |ui: &mut UiState, panels: &[&'static str]| {
        let folded = Setting::Folded(panels.to_vec());
        ui.settings.change(&folded, Duration::ZERO);
    };
    fold(&mut ui, &[]);
    let shown = title(&ui, "Memory used and pressure");
    assert!(shown.contains(" m fold · s pressure "), "{shown}");
    fold(&mut ui, &["history.memory_pressure"]);
    let folded = title(&ui, "Memory used ·");
    assert!(folded.contains(" m fold · s pressure "), "{folded}");
    assert!(!folded.contains('▸'), "the panel stays open: {folded}");
}

/// The first view opens once the shares are read; a value the machine does
/// not have keeps nobody waiting.
#[test]
fn a_view_is_read_once_its_shares_are() {
    let mut model = overview();
    assert!(is_read(&model));
    let mut wait = |state| {
        let cpu = Arc::make_mut(model.modules.cpu.as_mut().unwrap());
        cpu.total = test_fixtures::missing(Unit::Percent, state);
        is_read(&model)
    };
    assert!(!wait(CellState::Warmup));
    assert!(wait(CellState::Unsupported));
}
