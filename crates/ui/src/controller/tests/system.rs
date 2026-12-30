//! The keys and clicks of the System view.

use dgxtop_core::bars::{BarSize, Stretch};
use dgxtop_core::event::timeline::DAY_MS;
use dgxtop_core::event::{EventClass, EventsView};

use super::*;
use crate::state::{DayWidth, SystemPage};
use crate::test_fixtures::{
    EVENTS_MS, LIMITED, Recorder, equal_stops, lowered_limit, samples, system_history,
};

/// Gives the System view the charts, the samples and the recorder that it
/// has in the program.
fn equip(desk: &mut Desk) {
    desk.model.modules.history = Some(Arc::new(system_history()));
    desk.model.power = Some(Arc::new(samples(EVENTS_MS)));
    desk.controller.timeline = Some(Arc::new(Recorder));
}

fn desk() -> Desk {
    let mut desk = Desk::on(Tab::System);
    equip(&mut desk);
    desk
}

/// The same with three equal stops, after these `keys`, each on the screen
/// that the one before it left.
pub(super) fn prepare(desk: &mut Desk, keys: &str) {
    equip(desk);
    desk.model.events = Arc::new(EventsView::new(equal_stops(3), None, true));
    for key in keys.split(' ') {
        desk.keys(key);
        desk.wait(1);
    }
}

fn desk_with(events: Vec<dgxtop_core::event::Logged>) -> Desk {
    let mut desk = desk();
    desk.model.events = Arc::new(EventsView::new(events, None, true));
    desk
}

impl Desk {
    fn page(&self) -> SystemPage {
        self.ui().system.page
    }

    fn bar(&self) -> BarSize {
        self.ui().history.charts.bar
    }
}

/// `←`/`→` and a click on a name lead to every page and round again.
#[test]
fn the_pages_stand_beside_each_other() {
    let mut desk = desk();
    for page in SystemPage::ALL {
        assert_eq!(desk.page(), page);
        desk.keys("l");
    }
    assert_eq!(desk.page(), SystemPage::Load);
    desk.keys("Left");
    assert_eq!(desk.page(), SystemPage::Timeline);
    desk.click("Hardware & kernel");
    assert_eq!(desk.page(), SystemPage::Class(EventClass::Hardware));
}

/// The charts of the machine change their time with the keys of the GPU
/// History, and share it with that one and among their pages.
#[test]
fn the_machine_goes_through_the_time_as_the_history_does() {
    let mut desk = desk();
    assert_eq!(desk.bar(), BarSize::OneMinute);
    desk.keys("Z");
    let wider = desk.bar();
    assert!(wider > BarSize::OneMinute, "{wider:?}");
    desk.keys("z");
    assert_eq!(desk.bar(), BarSize::OneMinute);
    desk.click_on(&Hit::Bar(BarSize::OneHour));
    assert_eq!(desk.bar(), BarSize::OneHour);
    desk.keys("[");
    let earlier = desk.ui().history.charts;
    assert!(earlier.until_s.is_some());
    desk.keys("l");
    assert_eq!(desk.page(), SystemPage::Machine);
    assert_eq!(desk.ui().history.charts, earlier);
    desk.keys("Esc");
    assert_eq!(
        desk.ui().history.charts.until_s,
        None,
        "back at the present"
    );
    assert_eq!(desk.page(), SystemPage::Machine);
    desk.keys("4");
    assert_eq!(desk.bar(), BarSize::OneHour);
}

/// `Shift` with an arrow picks the time on every page that has one, and the
/// page stays; the arrow alone leads to the page beside it (D-190).
#[test]
fn shift_and_an_arrow_pick_the_time() {
    let mut desk = desk();
    let first = desk.bar();
    desk.keys("S-Right");
    assert_eq!(desk.bar(), first.step_of_the_machine(true));
    desk.keys("S-Left S-Left");
    assert_eq!(desk.bar(), first.step_of_the_machine(false));
    desk.keys("L");
    assert_eq!(desk.bar(), first, "`L` stands in for the arrow");
    assert_eq!(desk.page(), SystemPage::Load);
}

/// So it is on the pages whose shortest time is one of their own.
#[test]
fn shift_and_an_arrow_pick_the_time_of_the_other_pages() {
    let mut desk = desk();
    desk.keys("p S-Left");
    assert!(!desk.ui().history.is_picked, "nothing is closer");
    desk.keys("S-Right");
    assert!(desk.ui().history.is_picked);
    assert_eq!(desk.bar(), BarSize::OneSecond);
    desk.keys("S-Right S-Left S-Left");
    assert!(!desk.ui().history.is_picked, "the last seconds again");
    assert_eq!(desk.page(), SystemPage::Power);

    desk.keys("t");
    let span = |desk: &Desk| {
        let window = desk.ui().replay.window();
        window.to_ms - window.from_ms
    };
    let day = span(&desk);
    desk.keys("S-Left");
    assert!(span(&desk) < day);
    desk.keys("S-Right");
    assert_eq!(span(&desk), day);
    assert_eq!(desk.page(), SystemPage::Timeline);

    let mut desk = desk_with(equal_stops(3));
    desk.keys("l l S-Right");
    assert_eq!(desk.ui().system.day_width, DayWidth::Half);
    desk.keys("S-Left S-Left");
    assert_eq!(desk.ui().system.day_width, DayWidth::Wide);
    assert_eq!(desk.page(), SystemPage::Class(EventClass::Crashes));
}

/// The charts now have `minutes` of the hour that they show.
fn record_only(desk: &mut Desk, minutes: usize, is_partial: bool) {
    let mut history = system_history();
    for chart in &mut history.charts {
        let before = chart.means.len() - minutes;
        chart.means[..before].fill(None);
    }
    history.is_partial = is_partial;
    desk.model.modules.history = Some(Arc::new(history));
}

/// Bars of a minute would leave the charts blank for an hour after a start:
/// they begin with those that what was recorded fills. The GPU History keeps
/// its own, and a size that was picked stays.
#[test]
fn the_charts_begin_with_bars_that_are_filled() {
    for (minutes, bar) in [
        (1, BarSize::OneSecond),
        (4, BarSize::FiveSeconds),
        (9, BarSize::FifteenSeconds),
        (40, BarSize::OneMinute),
    ] {
        let mut desk = Desk::on(Tab::GpuHistory);
        record_only(&mut desk, minutes, false);
        desk.keys("3");
        assert_eq!(desk.bar(), bar, "{minutes} min");
        desk.read();
        assert_eq!(desk.model.session.charts.bar, bar, "asked for");
        desk.keys("4");
        assert_eq!(desk.bar(), BarSize::OneMinute);
        desk.keys("3");
        assert_eq!(desk.bar(), bar);
        desk.keys("Z");
        let picked = desk.bar();
        assert!(picked > bar, "{picked:?}");
        desk.keys("4 3");
        assert_eq!(desk.bar(), picked);
    }
}

/// What is still being read from the file does not count as missing.
#[test]
fn the_first_bars_wait_for_all_that_is_recorded() {
    let mut desk = Desk::on(Tab::GpuHistory);
    record_only(&mut desk, 1, true);
    desk.keys("3");
    assert_eq!(desk.bar(), BarSize::OneMinute);
    record_only(&mut desk, 40, false);
    desk.read();
    assert_eq!(desk.bar(), BarSize::OneMinute);
    record_only(&mut desk, 1, false);
    desk.read();
    assert_eq!(desk.bar(), BarSize::OneMinute, "chosen once");
}

/// On the Power page the last seconds are what is finer than the finest bar.
#[test]
fn the_last_seconds_are_the_closest_look_at_the_power() {
    let mut desk = desk();
    desk.keys("p");
    assert_eq!(desk.page(), SystemPage::Power);
    let is_recorded = |desk: &Desk| desk.ui().history.is_picked;
    assert!(!is_recorded(&desk));
    desk.keys("z ]");
    assert!(!is_recorded(&desk), "nothing is finer or later");
    desk.keys("Z");
    assert!(is_recorded(&desk));
    assert_eq!(desk.bar(), BarSize::ALL[1]);
    desk.keys("Z");
    assert_eq!(desk.bar(), BarSize::ALL[2]);
    desk.keys("z z");
    assert!(!is_recorded(&desk));
    desk.click_on(&Hit::Bar(BarSize::OneHour));
    assert!(is_recorded(&desk));
    desk.click("last 30s");
    assert!(!is_recorded(&desk));
}

/// What the Power page shows of the recorded time; `None` while it has the
/// last seconds.
fn on_power(desk: &Desk) -> Option<Stretch> {
    assert_eq!(desk.page(), SystemPage::Power);
    let ui = desk.ui();
    ui.history.is_picked.then_some(ui.history.charts)
}

/// Where a chart shows that something rose, the Power page tells which part
/// it was: it opens on that time, however it was picked, and keeps it on the
/// way there and back (D-191).
#[test]
fn the_power_page_opens_on_the_time_picked_elsewhere() {
    for (tab, pick) in [("4", "S-Right"), ("4", "["), ("4", "Z"), ("3", "[")] {
        let mut desk = desk();
        desk.keys(tab);
        desk.keys(pick);
        let picked = desk.ui().history.charts;
        desk.keys("3 p");
        assert_eq!(on_power(&desk), Some(picked), "{pick} on {tab}");
        desk.keys("Left Right");
        assert_eq!(on_power(&desk), Some(picked), "from the page beside it");
        desk.keys("t");
        desk.wait(1);
        desk.keys("t");
        assert_eq!(on_power(&desk), Some(picked), "back from the timeline");
        desk.keys("4 3");
        assert_eq!(on_power(&desk), Some(picked), "from another tab");
    }
    // A click into a chart picks a time as the keys do.
    let mut desk = desk();
    desk.keys("4");
    let plot = desk.screen().scene.hits.iter().find_map(|(area, hit)| {
        let is_chart = matches!(hit, Hit::Chart(_));
        is_chart.then(|| (area.right() - 10, area.y))
    });
    desk.mouse(MouseEventKind::Down(MouseButton::Left), plot.unwrap());
    let picked = desk.ui().history.charts;
    assert!(picked.until_s.is_some());
    desk.keys("3 p");
    assert_eq!(on_power(&desk), Some(picked));
}

/// Until a time is picked the page has the last seconds; and these are a
/// choice too, which holds until the next one and leads all pages to the
/// present.
#[test]
fn the_last_seconds_stay_until_another_time_is_picked() {
    let mut desk = desk();
    desk.keys("p");
    assert_eq!(on_power(&desk), None);
    desk.keys("4 ] 3");
    assert_eq!(on_power(&desk), None, "nothing is later than the present");
    desk.keys("4 Z [ 3");
    let picked = on_power(&desk).unwrap();
    desk.click("last 30s");
    assert_eq!(on_power(&desk), None);
    let charts = desk.ui().history.charts;
    assert_eq!((charts.bar, charts.until_s), (picked.bar, None));
    desk.keys("Left Right 4 3");
    assert_eq!(on_power(&desk), None, "it was the last choice");
    desk.keys("4 [ 3");
    assert!(on_power(&desk).unwrap().until_s.is_some());
}

/// Going back and on again leads to the same charts. `Esc` leads from a time
/// of the past to the present, and from there to the last seconds, but not
/// from another page.
#[test]
fn the_power_page_stays_with_the_recorded_time() {
    let mut from_machine = desk();
    from_machine.keys("[ Esc Esc p");
    assert!(on_power(&from_machine).is_some());
    let mut desk = desk();
    desk.keys("[ p");
    let bar = on_power(&desk).unwrap().bar;
    let now = Some(Stretch { bar, until_s: None });
    desk.keys("[ ] ]");
    assert_eq!(on_power(&desk), now);
    desk.keys("[ Esc");
    assert_eq!(on_power(&desk), now);
    desk.keys("Esc");
    assert_eq!(on_power(&desk), None);
    desk.keys("Esc 4 Z Esc 3");
    assert!(on_power(&desk).is_some());
}

/// A time picked while a poll of the last seconds is looked into leads away
/// from it, as one picked on the page itself does.
#[test]
fn a_time_picked_elsewhere_leaves_a_poll_of_the_last_seconds() {
    let mut desk = desk();
    desk.keys("p p");
    assert!(desk.ui().power.is_some());
    desk.keys("4 3");
    assert!(desk.ui().power.is_some(), "nothing was picked");
    desk.keys("4 Z 3");
    assert!(desk.ui().power.is_none());
    assert!(on_power(&desk).is_some());
}

/// Several stops in one row: `[` goes to the one before, `]` to the one
/// after, a click to any, and what is opened stays when a new one comes.
#[test]
fn equal_stops_are_gone_through_one_by_one() {
    let mut desk = desk_with(equal_stops(3));
    desk.keys("l l");
    assert!(desk.screen().contains("1 of 3"), "{}", desk.screen().text());
    desk.keys("[");
    assert!(desk.screen().contains("2 of 3"));
    desk.keys("[ [ [");
    assert!(
        desk.screen().contains("3 of 3"),
        "the first is the last one"
    );
    desk.keys("]");
    assert!(desk.screen().contains("2 of 3"));
    desk.click_on(&Hit::Occurrence(200));
    assert!(desk.screen().contains("1 of 3"));
    desk.keys("[ Enter");
    assert!(desk.ui().system.is_open);
    let mut events = equal_stops(3);
    let mut new = events[0].clone();
    new.number = 201;
    new.event.at_ms += DAY_MS / 24;
    new.event.last_ms = new.event.at_ms + 40_000;
    events.insert(0, new);
    desk.model.events = Arc::new(EventsView::new(events, None, true));
    desk.read();
    let shown = desk.screen();
    assert!(
        shown.contains("3 of 4") && shown.contains("#199"),
        "{}",
        shown.text()
    );
    desk.keys("Esc");
    assert!(!desk.ui().system.is_open);
}

/// The first click puts the cursor on a trouble, the second opens it; the
/// wheel beside the list turns what is told of it.
#[test]
fn the_mouse_picks_opens_and_turns() {
    let mut desk = desk();
    desk.keys("l l");
    desk.click_on(&Hit::Event(98));
    assert_eq!(desk.ui().system.event, Some(98));
    assert!(!desk.ui().system.is_open);
    let details = desk.screen().area_of(&Hit::Details).unwrap();
    let place = (details.x + 1, details.y + 1);
    desk.mouse(MouseEventKind::ScrollDown, place);
    assert_eq!(desk.ui().system.event, Some(98), "the list stays");
    desk.click_on(&Hit::Event(98));
    assert!(desk.ui().system.is_open);
}

#[test]
fn the_days_get_wider_and_narrower() {
    let mut desk = desk();
    desk.keys("l l z");
    assert_eq!(desk.ui().system.day_width, DayWidth::Wide);
    desk.keys("z Z Z Z");
    assert_eq!(desk.ui().system.day_width, DayWidth::Half);
}

/// The timeline opens at the trouble under the cursor, goes through its time
/// and comes back to it.
#[test]
fn the_timeline_opens_at_a_trouble_and_comes_back_to_it() {
    let mut desk = desk();
    desk.keys("l l j t");
    desk.wait(1);
    assert_eq!(desk.page(), SystemPage::Timeline);
    let shown = desk.screen();
    assert!(shown.contains("#98 standstill"), "{}", shown.text());
    let span = |desk: &Desk| {
        let window = desk.ui().replay.window();
        window.to_ms - window.from_ms
    };
    desk.click_on(&Hit::Span(3_600_000));
    desk.wait(1);
    assert_eq!(span(&desk), 3_600_000);
    desk.keys("z");
    assert_eq!(span(&desk), 600_000);
    desk.wait(1);
    let before = desk.ui().replay.window().from_ms;
    desk.keys("[");
    assert_eq!(desk.ui().replay.window().from_ms, before - 300_000);
    desk.wait(1);
    desk.keys("Esc");
    assert_eq!(desk.page(), SystemPage::Class(EventClass::Crashes));
    assert_eq!(desk.ui().system.event, Some(98));
}

/// A click on what went wrong puts the cursor there without moving the time.
#[test]
fn a_trouble_of_the_time_shown_leads_the_cursor_to_it() {
    let mut desk = desk();
    desk.keys("t");
    desk.wait(1);
    let window = desk.ui().replay.window();
    desk.click_on(&Hit::Moment(EVENTS_MS));
    assert_eq!(desk.ui().replay.cursor(), EVENTS_MS);
    assert_eq!(desk.ui().replay.window(), window);
}

/// From the limits the way leads to who changed them.
#[test]
fn a_limit_leads_to_its_last_change() {
    let mut events = equal_stops(1);
    events.push(lowered_limit(12, EVENTS_MS - DAY_MS));
    let mut desk = desk_with(events);
    desk.keys("p c");
    assert_eq!(desk.page(), SystemPage::Class(EventClass::Hardware));
    assert_eq!(desk.ui().system.event, Some(12));
    let shown = desk.screen();
    assert!(shown.contains("power limit changed"), "{}", shown.text());
    let place = LIMITED.split_once(" · ").unwrap().1;
    assert!(shown.contains(place), "{}", shown.text());
}

/// A poll of the last seconds stays while others come, and the keys go along
/// them.
#[test]
fn a_poll_is_looked_into_and_left_again() {
    let mut desk = desk();
    desk.keys("p p");
    let index = |desk: &Desk| desk.ui().power.as_ref().map(|power| power.index);
    assert_eq!(index(&desk), Some(299));
    desk.model.power = Some(Arc::new(samples(EVENTS_MS + 5_000)));
    desk.read();
    assert!(desk.screen().contains("Poll 300 of 300"));
    desk.keys(", [");
    assert_eq!(index(&desk), Some(288));
    desk.keys("Home");
    assert_eq!(index(&desk), Some(0));
    desk.keys("y");
    assert!(desk.controller.clipboard.is_some());
    desk.keys("Esc");
    assert_eq!(index(&desk), None);
    assert_eq!(desk.page(), SystemPage::Power);
    // Another time than that of the polls leads away from them.
    desk.keys("p Z");
    assert_eq!(index(&desk), None);
    assert!(desk.ui().history.is_picked);
    desk.click("last 30s");
    desk.keys("p");
    assert!(index(&desk).is_some());
    desk.click("last 30s");
    assert_eq!(index(&desk), None);
    assert!(!desk.ui().history.is_picked);
    // A trouble without samples has none to look into.
    let mut desk = desk_with(equal_stops(1));
    desk.keys("l l p");
    assert_eq!(index(&desk), None);
}

/// Without a recorder the timeline says so and can be left.
#[test]
fn the_timeline_without_a_recorder_can_be_left() {
    let mut desk = desk();
    desk.controller.timeline = None;
    desk.keys("t");
    desk.wait(1);
    assert!(desk.screen().contains("needs an active recorder"));
    desk.keys("Enter z , Esc Esc");
    assert_eq!(desk.page(), SystemPage::Load);
}
