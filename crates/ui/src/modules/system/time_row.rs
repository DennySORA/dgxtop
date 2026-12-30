//! The row over the charts of the System page that says what time they show
//! (D-187): the sizes of a bar as on the history tabs, with the same keys,
//! then the time itself while it is over, or how much of it was recorded.
//! How to pick another time always stands at its right end, under the keys
//! of the pages (D-190).

use dgxtop_core::bars::BarSize;
use dgxtop_core::view::HistoryView;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

use crate::format::display_width;
use crate::modules::Show;
use crate::modules::history::axis::{earlier_time, with_time_keys};
use crate::modules::history::{TIME_KEYS, recorded_notes, size_choices};
use crate::num::saturate_u16;
use crate::scene::Canvas;
use crate::theme::ThemePalette;
use crate::widgets::{Choice, draw_choices, draw_keys, keys_width};

/// What stands before the sizes is the closest look there is: only longer
/// times are left to pick.
const LONGER_KEYS: [&str; 2] = ["Shift+→ time", "L time"];
/// How to come back to it from the present of what is recorded.
const BACK_KEYS: [&str; 1] = ["Esc last 30s · Shift+←/→ time"];

/// Blank columns between the choices and what stands at the right end.
const GAP: u16 = 2;

/// Draws the sizes of a bar, one of them lit unless `lead` is chosen, which
/// stands before them, and at the right end the time shown and its keys.
pub(super) fn draw(canvas: &mut Canvas<'_>, row: Rect, lead: Option<Choice>, show: &Show<'_>) {
    let theme = show.theme;
    let is_led = lead.as_ref().is_some_and(|lead| lead.chosen);
    let is_left = lead.is_some() && !is_led;
    let sizes = size_choices(&BarSize::ALL[1..], show.ui.history.charts.bar);
    let sizes = sizes.into_iter().map(|size| Choice {
        chosen: size.chosen && !is_led,
        ..size
    });
    let history = show.model.modules.history.as_deref();
    let history = history.filter(|_| !is_led);
    let axis = history.map(|history| &history.axis);
    let keys = with_time_keys(if is_led { &LONGER_KEYS } else { &TIME_KEYS }, axis);
    let times = lead.into_iter().chain(sizes).collect();
    let rest = draw_times(canvas, row, (times, &keys), theme);
    let is_present = axis.is_some_and(|axis| !axis.is_earlier());
    let back = (is_left && is_present).then(|| with_time_keys(&BACK_KEYS, axis));
    // The keys count more than why a part of the charts is blank, and that
    // more than their longer names.
    let notes = notes(history, theme);
    let with_note = |keys| notes.iter().map(move |note| (Some(note), keys));
    let back = back.iter().flatten();
    let back = back.flat_map(|keys| with_note(keys).chain([(None, keys)]));
    let alone = keys.iter().map(|keys| (None, keys));
    let mut fitting = back.chain(keys.iter().flat_map(with_note)).chain(alone);
    fitting.find(|(note, keys)| write_end(canvas, rest, (*note, keys), theme));
}

/// Draws the `times` to pick from at the left end of `row`, with room left
/// for the shortest of the `keys` that do it, which stand last; what is left
/// of the row.
pub(super) fn draw_times(
    canvas: &mut Canvas<'_>,
    row: Rect,
    (times, keys): (Vec<Choice>, &[String]),
    theme: &ThemePalette,
) -> Rect {
    let least = keys.last().map_or(0, |keys| keys_width(keys) + GAP);
    let places = Rect {
        width: row.width.saturating_sub(least),
        ..row
    };
    let rest = draw_choices(canvas, places, "bar", times, theme);
    Rect {
        width: row.right().saturating_sub(rest.x),
        ..rest
    }
}

/// `12-25 22:14 – 23:44` while that is not the present, else how much of the
/// time shown was recorded, the fullest first.
fn notes(history: Option<&HistoryView>, theme: &ThemePalette) -> Vec<(String, Color)> {
    let Some(history) = history else {
        return Vec::new();
    };
    let earlier = earlier_time(&history.axis);
    if !earlier.is_empty() {
        let time = earlier.trim_start_matches(" · ").to_owned();
        return vec![(time, theme.warning)];
    }
    let notes = recorded_notes(history).into_iter();
    notes.map(|note| (note, theme.text_muted)).collect()
}

/// The columns that [`write_end`] needs for `note` without any keys.
pub(super) fn end_width(note: &str) -> u16 {
    saturate_u16(display_width(note)) + 2 * GAP
}

/// Writes `note` and then `keys` at the right end of `rest`, if there is
/// room for both; whether there was.
pub(super) fn write_end(
    canvas: &mut Canvas<'_>,
    rest: Rect,
    (note, keys): (Option<&(String, Color)>, &str),
    theme: &ThemePalette,
) -> bool {
    let note = note.filter(|(text, _)| !text.is_empty());
    let wide = note.map_or(0, |(text, _)| saturate_u16(display_width(text)));
    let between = if wide == 0 { 0 } else { GAP };
    if wide + between + keys_width(keys) + GAP > rest.width {
        return false;
    }
    let x = rest.right() - keys_width(keys);
    if let Some((text, color)) = note {
        let place = Rect::new((x + 1).saturating_sub(GAP + wide), rest.y, wide, 1);
        canvas.write(place, text, Style::new().fg(*color));
    }
    if !canvas.is_printed() {
        draw_keys(canvas, (x, rest.y), keys, theme);
    }
    true
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crossterm::event::KeyCode;

    use super::super::draw as draw_system;
    use crate::scene::Hit;
    use crate::state::SystemPage;
    use crate::test_fixtures::{EVENTS_MS, drawn, on, samples, system_history};
    use crate::views::Tab;

    /// Which part of a page shows is told beside the keys that lead to the
    /// other pages, not in their place (D-190).
    #[test]
    fn the_row_of_the_pages_keeps_the_keys_that_lead_to_them() {
        let (mut model, ui) = on(Tab::System);
        model.modules.history = Some(Arc::new(system_history()));
        for (width, place) in [(136, " 1/"), (213, "page 1 of ")] {
            let row = drawn(&model, &ui, (width, 16), draw_system).row(0);
            assert!(row.contains(place), "{row}");
            assert!(row.ends_with("←/→ tab "), "{row}");
        }
    }

    /// The Power page can open on a time that was picked elsewhere, so it says
    /// how to come from there to the last seconds (D-191).
    #[test]
    fn the_row_says_how_to_come_back_to_the_last_seconds() {
        let (mut model, mut ui) = on(Tab::System);
        let mut history = system_history();
        history.axis.recorded.0 -= 7_200;
        model.modules.history = Some(Arc::new(history));
        model.power = Some(Arc::new(samples(EVENTS_MS)));
        let row = |ui: &_| drawn(&model, ui, (136, 38), draw_system).row(1);
        let back = " [ earlier · Esc last 30s · Shift+←/→ time ";
        ui.history.is_picked = true;
        assert!(!row(&ui).contains("Esc"), "the Load page has none");
        ui.system.page = SystemPage::Power;
        assert!(row(&ui).ends_with(back), "{}", row(&ui));
        ui.history.is_picked = false;
        assert!(!row(&ui).contains("Esc"), "there it is already");
    }

    /// However narrow the window is and however much there is to say of the
    /// time, the row names the keys that pick it. After a start the words on
    /// how little was recorded had taken their place (D-190).
    #[test]
    fn the_row_always_says_how_to_pick_the_time() {
        let (mut model, mut ui) = on(Tab::System);
        let mut history = system_history();
        for chart in &mut history.charts {
            chart.held_s = 8.0;
        }
        history.axis.recorded.0 -= 7_200;
        model.modules.history = Some(Arc::new(history));
        model.power = Some(Arc::new(samples(EVENTS_MS)));
        for (page, is_recorded, longer, has_note) in [
            (SystemPage::Load, false, "Shift+←/→ time ", true),
            (SystemPage::Machine, false, "Shift+←/→ time ", true),
            // What leads back to the last seconds has its place.
            (SystemPage::Power, true, "Shift+←/→ time ", false),
            (SystemPage::Power, false, "Shift+→ time ", false),
        ] {
            ui.system.page = page;
            ui.history.is_picked = is_recorded;
            for width in 40..=220 {
                let shown = drawn(&model, &ui, (width, 38), draw_system);
                let row = shown.row(1);
                assert!(row.contains(" time "), "{page:?} at {width}: {row}");
                let hits = shown.scene.hits.iter();
                let picks = hits.filter(|(area, hit)| {
                    area.y == 1 && matches!(hit, Hit::Key(KeyCode::Char('H' | 'L')))
                });
                assert!(picks.count() > 0, "{page:?} at {width}: {row}");
            }
            let shown = drawn(&model, &ui, (136, 38), draw_system);
            let row = shown.row(1);
            assert!(row.ends_with(longer), "{row}");
            assert_eq!(row.contains("recorded 8s of 1h"), has_note, "{row}");
        }
    }
}
