use std::sync::Arc;

use dgxtop_core::event::clues::Clue;
use dgxtop_core::event::figures::Kept;
use dgxtop_core::event::timeline::DAY_MS;
use dgxtop_core::event::{Event, EventsView, Logged};

use super::before::even;
use super::*;
use crate::stage::Screen;
use crate::state::{DayWidth, UiState};
use crate::test_fixtures::{EVENTS_MS, drawn, equal_stops, every_page, on};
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

/// The page of `class` with `events` alone.
fn page_of(class: EventClass, events: Vec<Logged>) -> (ViewModel, UiState) {
    let (mut model, ui) = on_page(class);
    model.events = Arc::new(EventsView::new(events, None, true));
    (model, ui)
}

/// The rows of troubles that a click selects, from above.
fn rows_on(screen: &Screen) -> Vec<i64> {
    let list = screen.scene.hits.iter();
    let rows = list.filter_map(|(area, hit)| match hit {
        // A day of the panel below is one column wide.
        Hit::Event(number) if area.width > 2 => Some(*number),
        _ => None,
    });
    rows.collect()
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

/// Small or large, the suspect of a sudden stop is in sight, and all that is
/// known of it once it is opened.
#[test]
fn a_sudden_stop_names_its_suspect_at_every_size() {
    let (model, mut ui) = on_page(EventClass::Crashes);
    for size in SIZES {
        for is_open in [false, true] {
            ui.system.is_open = is_open;
            let text = screen(&model, &ui, size).text();
            for told in ["Suspects", "power supply", "sudden stop"] {
                assert!(text.contains(told), "{told} at {size:?}\n{text}");
            }
        }
        let told = every_page(&model, &ui, size);
        for text in [
            "GPU 0 power peak",
            "the 5 min before",
            "11.850 V",
            "+5 V  5.000 V",
            "python  4242",
        ] {
            assert!(told.contains(text), "{text} at {size:?}\n{told}");
        }
        assert!(!told.contains("value 7"), "for programs alone\n{told}");
    }
}

/// Whoever sees a standstill for the first time finds what to look for, and
/// none of the lines that only a program reads.
#[test]
fn a_standstill_of_the_driver_says_where_it_was_and_what_to_search_for() {
    let (model, mut ui) = on_page(EventClass::Crashes);
    ui.system.event = Some(98);
    ui.system.is_open = true;
    let text = every_page(&model, &ui, (136, 38));
    for told in [
        "standstill  nvidia #98",
        "blender is stuck in NVIDIA's driver (btreeUnlink)",
        "software",
        "called by   intermapDelDmaMapping",
        "blender 4242 · keeps CPU 15 busy",
        "waiting     chrome",
        "NVIDIA 620.85.02 (open) · kernel 6.12.122+deb13-amd64",
        "search for  btreeUnlink intermapDelDmaMapping nvidia",
        "github.com/NVIDIA/open-gpu-kernel-modules/issues",
        "2 of 3 lines, y copies all",
        "RIP: 0010:btreeUnlink",
    ] {
        assert!(text.contains(told), "{told}\n{text}");
    }
    assert!(!text.contains("Modules linked in"), "{text}");
}

/// A trouble of which little is known reaches from side to side when it is
/// opened, instead of standing beside an empty half.
#[test]
fn a_short_trouble_leaves_no_half_empty() {
    let event = Event::new(EVENTS_MS, "sda", "it went wrong");
    let short = Logged {
        number: 1,
        kind: EventKind::DriveError,
        event,
    };
    let (model, mut ui) = page_of(EventClass::Hardware, vec![short]);
    ui.system.is_open = true;
    let shown = screen(&model, &ui, (213, 41));
    for x in [0, 212] {
        assert_eq!(shown[(x, 12)].symbol(), "│", "{}", shown.text());
    }
}

/// However long the titles before them are, the names of the troubles are
/// read down one column.
#[test]
fn the_names_in_a_list_stand_under_each_other() {
    let logged = |number, kind, subject: &str| Logged {
        number,
        kind,
        event: Event::new(EVENTS_MS - number * 1_000, subject, "it went wrong"),
    };
    let events = vec![
        logged(1, EventKind::ServiceFailure, "backup.service"),
        logged(2, EventKind::ProgramCrash, "blender"),
    ];
    let (model, ui) = page_of(EventClass::Programs, events);
    let shown = screen(&model, &ui, (136, 38));
    for text in ["service failed  backup ", "program crash   blender "] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
}

/// In a long list a trouble has one row: what is said of it stands behind
/// the names, unless these leave no room.
#[test]
fn a_row_of_a_long_list_says_what_it_can() {
    // Lines that differ in a number alone are the same trouble again.
    let logged = |number: i64, kind, subject: &str| Logged {
        number,
        kind,
        event: Event::new(
            EVENTS_MS - number * DAY_MS,
            subject,
            format!(
                "{} went wrong",
                "o".repeat(usize::try_from(number).unwrap())
            ),
        ),
    };
    let kinds = [EventKind::DriverError, EventKind::GpuProgramError];
    let events = (1..=20).map(|number| logged(number, kinds[usize::from(number % 2 == 0)], "gpu"));
    let (model, ui) = page_of(EventClass::Gpu, events.collect());
    let shown = screen(&model, &ui, (160, 30));
    for text in [
        "driver error       gpu  o went wrong ",
        "GPU program error  gpu  oo went wrong ",
    ] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    let long = "a.service.with.a.name.as.long.as.they.come";
    let events = (1..=20).map(|number| logged(number, EventKind::ServiceFailure, long));
    let (model, ui) = page_of(EventClass::Programs, events.collect());
    let shown = screen(&model, &ui, (160, 30));
    let row = shown.row(shown.row_of("● service failed").unwrap());
    let list: String = row.chars().take(68).collect();
    assert!(list.contains("a.service.with.a.name"), "{list}");
    assert!(!list.contains("went"), "{list}");
}

/// What failed, the parts of the machine and the figures each have their
/// color in the list and in what is told beside it.
#[test]
fn the_words_that_tell_are_in_color() {
    let theme = ThemePalette::dark();
    let (model, ui) = on_page(EventClass::Crashes);
    let shown = screen(&model, &ui, (136, 38));
    let color_of = |words: &str| {
        let place = shown.place_of(words);
        let place = place.unwrap_or_else(|| panic!("{words}\n{}", shown.text()));
        shown[place].fg
    };
    assert_eq!(color_of("sudden stop"), theme.danger);
    assert_eq!(color_of("no shutdown"), theme.danger);
    assert_eq!(
        color_of("power supply"),
        theme.subject_color(Subject::Power)
    );
    assert_eq!(color_of("Suspects"), theme.warning);
    assert_eq!(color_of("×212"), theme.danger, "more than a hundred times");
    assert_eq!(
        color_of("NVIDIA's driver"),
        theme.subject_color(Subject::Driver)
    );
}

/// A trouble is on one page only, and no page tells of another one's.
#[test]
fn each_trouble_is_on_exactly_one_page() {
    let (model, mut ui) = on(Tab::System);
    let mut on_the_pages = Vec::new();
    for page in SystemPage::ALL {
        ui.system.page = page;
        let shown = screen(&model, &ui, (160, 44));
        let rows = rows_on(&shown);
        assert_eq!(rows.len(), listed(&model, page).len(), "{}", shown.text());
        on_the_pages.extend(rows);
    }
    let count = on_the_pages.len();
    on_the_pages.sort_unstable();
    on_the_pages.dedup();
    assert_eq!(on_the_pages.len(), count, "none is on two pages");
    assert_eq!(count, model.events.problems.len());
}

/// Stops that say the same are one row with how many they were, and each of
/// them can still be looked at.
#[test]
fn equal_stops_in_a_row_are_one_row() {
    let (model, mut ui) = page_of(EventClass::Crashes, equal_stops(3));
    let shown = screen(&model, &ui, (136, 38));
    assert_eq!(rows_on(&shown), [198], "the number of the first of them");
    for text in [
        "×3",
        "1 row · 3 times",
        "1 of 3",
        "[/] others",
        "since 10-07",
    ] {
        assert!(shown.contains(text), "{text}\n{}", shown.text());
    }
    assert!(shown.contains("back after 40 s"), "{}", shown.text());
    assert!(shown.area_of(&Hit::Occurrence(199)).is_some());
    ui.system.occurrence = Some(199);
    let earlier = screen(&model, &ui, (136, 38));
    assert!(earlier.contains("2 of 3"), "{}", earlier.text());
    assert!(earlier.contains("back after 41 s"), "{}", earlier.text());
}

/// `×N` and the time stay whole however narrow the list is.
#[test]
fn how_often_it_came_is_never_cut() {
    let (model, ui) = on_page(EventClass::Crashes);
    for width in (60..=220).step_by(8) {
        let shown = screen(&model, &ui, (width, 38));
        let row = shown.row(shown.row_of("standstill").unwrap());
        assert!(row.contains("×212  "), "{width}: {row}");
    }
}

/// The day of each trouble is a bar of its kind, and leads to its row.
#[test]
fn the_days_show_how_often_each_kind_came() {
    let (model, mut ui) = page_of(EventClass::Crashes, equal_stops(3));
    let shown = screen(&model, &ui, (136, 38));
    let panel = shown.row_of("Each day").unwrap();
    let theme = ThemePalette::dark();
    let strip = panel + 1;
    assert!(shown.row(strip).contains("sudden stop"), "{}", shown.text());
    let bars = |shown: &Screen| {
        let columns = shown.scene.hits.iter();
        let columns = columns
            .filter(|(area, hit)| area.y == strip && area.width == 1 && *hit == Hit::Event(198));
        columns.count()
    };
    assert_eq!(bars(&shown), 3, "a day each\n{}", shown.text());
    let drawn = (0..58).filter(|x| shown[(*x, strip)].fg == theme.danger);
    assert!(drawn.count() >= 3, "{}", shown.text());
    // Closer a day has two columns, farther half a one.
    ui.system.day_width = DayWidth::Wide;
    assert_eq!(bars(&screen(&model, &ui, (136, 38))), 6);
    // What came before the days shown is not drawn into the first of them.
    let mut old = equal_stops(1);
    let mut event = Event::new(EVENTS_MS - 400 * DAY_MS, "machine", "no shutdown");
    event.last_ms = event.at_ms;
    old.push(Logged {
        number: 1,
        event,
        ..old[0].clone()
    });
    let (model, ui) = page_of(EventClass::Crashes, old);
    let shown = screen(&model, &ui, (136, 38));
    let columns = shown.scene.hits.iter();
    let columns = columns.filter(|(area, hit)| area.width == 1 && matches!(hit, Hit::Event(_)));
    assert_eq!(columns.count(), 1, "{}", shown.text());
}

/// Where nothing went wrong a page tells what it looked for, each kind once
/// and in the color of what is well.
#[test]
fn an_empty_page_tells_what_it_looked_for() {
    let theme = ThemePalette::dark();
    for class in EventClass::ALL {
        let (model, ui) = page_of(class, Vec::new());
        for size in SIZES {
            let told = every_page(&model, &ui, size);
            let is_told = |kind: &&EventKind| told.contains(&format!("✓ {}", kind.title()));
            let kinds: Vec<_> = EventKind::ALL.iter().filter(is_told).collect();
            let expected = EventKind::ALL.iter();
            let expected = expected.filter(|kind| kind.class() == class);
            let expected = expected.filter(|kind| **kind != EventKind::Restart);
            assert_eq!(kinds, expected.collect::<Vec<_>>(), "{size:?}\n{told}");
        }
        let shown = screen(&model, &ui, (136, 38));
        let title = shown.place_of("Nothing found").unwrap();
        assert_eq!(shown[title].fg, theme.success);
        let text = shown.text();
        assert!(!text.contains("page 1 of"), "{text}");
    }
}

/// Where nothing seen blames a part there is no suspect to name.
#[test]
fn traces_that_blame_no_part_are_no_suspects() {
    let mut event = Event::new(EVENTS_MS, "nvidia", "Assertion failed");
    event.clues = vec![Clue {
        seen: "no memory was full: RAM 26.3 GiB free".to_owned(),
        weighs: Vec::new(),
    }];
    let failed = Logged {
        number: 1,
        kind: EventKind::DriverError,
        event,
    };
    let (model, ui) = page_of(EventClass::Gpu, vec![failed]);
    let text = screen(&model, &ui, (136, 38)).text();
    for told in ["Before it", "no memory was full"] {
        assert!(text.contains(told), "{told}\n{text}");
    }
    assert!(!text.contains("Suspects"), "{text}");
}

#[test]
fn an_empty_page_says_why() {
    let (model, ui) = page_of(EventClass::Hardware, Vec::new());
    let text = screen(&model, &ui, (136, 38)).text();
    assert!(text.contains("nothing of this kind went wrong"), "{text}");
    for (trouble, is_ready, why) in [
        (Some("no journal".to_owned()), true, "no journal"),
        (None, false, "reading the system's journal"),
    ] {
        let (mut model, ui) = on_page(EventClass::Hardware);
        model.events = Arc::new(EventsView::new(Vec::new(), trouble, is_ready));
        let text = screen(&model, &ui, (136, 38)).text();
        assert!(text.contains(why), "{text}");
    }
}
