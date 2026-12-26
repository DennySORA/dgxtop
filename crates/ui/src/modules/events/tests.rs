use dgxtop_core::event::EventClass;
use dgxtop_core::event::figures::Kept;
use dgxtop_core::view::ViewModel;

use super::details::even;
use super::*;
use crate::stage::Screen;
use crate::state::UiState;
use crate::test_fixtures::{drawn, on};
use crate::views::Tab;

/// The owner's panes and the smallest one.
const SIZES: [(u16, u16); 3] = [(68, 24), (136, 38), (213, 41)];

fn screen(model: &ViewModel, ui: &UiState, size: (u16, u16)) -> Screen {
    drawn(model, ui, size, crate::modules::system::draw)
}

fn on_page(class: EventClass) -> (ViewModel, UiState) {
    let (model, mut ui) = on(Tab::System);
    ui.system.page = SystemPage::Class(class);
    (model, ui)
}

#[test]
fn moments_of_any_length_become_even_steps() {
    let values = [(0, 1.0), (10, 5.0), (12, 9.0), (20, 2.0)];
    let bars = even(&values, 10, Kept::Highest);
    assert_eq!(bars.len(), 10);
    assert_eq!(bars[0], Some(5.0), "of the time before the moment");
    assert_eq!(bars[5], Some(9.0));
    assert_eq!(bars[9], Some(2.0));
    assert_eq!(even(&[(7, 3.0)], 4, Kept::Last), [Some(3.0); 4]);
    assert_eq!(even(&[], 4, Kept::Last), []);
}

/// Small or large, the suspect of a sudden stop is in sight, and all of it
/// once it is opened.
#[test]
fn a_sudden_stop_names_its_suspect_at_every_size() {
    let (model, mut ui) = on_page(EventClass::Crashes);
    for size in SIZES {
        for is_open in [false, true] {
            ui.system.is_open = is_open;
            let text = screen(&model, &ui, size).text();
            assert!(text.contains("suspect  power supply"), "{size:?}\n{text}");
            assert!(text.contains("sudden stop"), "{text}");
        }
    }
    let text = screen(&model, &ui, (213, 60)).text();
    for told in ["GPU 0 power peak", "+12 V lowest", "python 4242"] {
        assert!(text.contains(told), "{told}\n{text}");
    }
    assert!(!text.contains("value 7"), "for programs alone\n{text}");
}

/// Whoever sees a standstill for the first time finds what to look for, and
/// none of the lines that only a program reads.
#[test]
fn a_standstill_of_the_driver_says_where_it_was_and_what_to_search_for() {
    let (model, mut ui) = on_page(EventClass::Crashes);
    ui.system.event = Some(98);
    ui.system.is_open = true;
    let text = screen(&model, &ui, (136, 38)).text();
    for told in [
        "◆ standstill",
        "blender is stuck in NVIDIA's driver (btreeUnlink)",
        "suspect  software",
        "called by   intermapDelDmaMapping",
        "blender 4242 · keeps CPU 15 busy",
        "waiting     chrome",
        "NVIDIA 620.85.02 (open) · kernel 6.12.122+deb13-amd64",
        "search for  btreeUnlink intermapDelDmaMapping nvidia",
        "github.com/NVIDIA/open-gpu-kernel-modules/issues",
        "2 of 3 lines, y copies them all",
        "RIP: 0010:btreeUnlink",
    ] {
        assert!(text.contains(told), "{told}\n{text}");
    }
    assert!(!text.contains("Modules linked in"), "{text}");
}

/// Each trouble has one page, and the first one shows those of the last
/// days above the machine, the gravest first.
#[test]
fn each_trouble_is_on_its_page_and_what_is_new_on_the_first_too() {
    let (model, mut ui) = on(Tab::System);
    let mut on_the_pages = Vec::new();
    for page in SystemPage::ALL {
        ui.system.page = page;
        let screen = screen(&model, &ui, (160, 44));
        let hits = screen.scene.hits.iter();
        let rows = hits.filter_map(|(_, hit)| match hit {
            Hit::Event(number) => Some(*number),
            _ => None,
        });
        let rows: Vec<i64> = rows.collect();
        if page == SystemPage::Machine {
            assert_eq!(rows[..3], [99, 98, 1], "{}", screen.text());
            assert!(rows.len() <= usize::from(MOST_FINDINGS));
        } else {
            assert_eq!(rows.len(), listed(&model, page).len());
            on_the_pages.extend(rows);
        }
    }
    let count = on_the_pages.len();
    on_the_pages.sort_unstable();
    on_the_pages.dedup();
    assert_eq!(on_the_pages.len(), count, "none is on two pages");
    assert_eq!(count, model.events.problems.len());
}

#[test]
fn a_quiet_machine_says_so_in_one_row() {
    let (mut model, ui) = on(Tab::System);
    model.now_ms += 30 * 86_400_000;
    let text = screen(&model, &ui, (136, 38)).text();
    assert!(
        text.contains("✓ nothing suspicious in the last 7 days"),
        "{text}"
    );
    assert!(text.contains("RAM"), "{text}");
    let view = EventsView::new(Vec::new(), Some("no journal".to_owned()), true);
    model.events = std::sync::Arc::new(view);
    let text = screen(&model, &ui, (136, 38)).text();
    assert!(text.contains("! no journal"), "{text}");
}
